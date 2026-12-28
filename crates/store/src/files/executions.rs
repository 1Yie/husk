//! Session-owned, bounded execution audit and immutable byte artifacts.

use super::{atomic_json, SessionStore};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fs::{self, File, Metadata, OpenOptions};
use std::io::{self, BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

#[cfg(test)]
mod tests;

const TERMINAL_RESERVE: u64 = 4096;
const START_RESERVE: u64 = 2048;
const METADATA_LIMIT: u64 = 4096;
const FRAME_HEADER: u64 = 16;
const MIB: u64 = 1024 * 1024;
const MAX_ID_BYTES: usize = 96;

/// Trusted host identity. The host supplies all three fields, outside guest arguments.
#[derive(Debug, Clone, Copy)]
pub struct ExecutionScope<'a> {
    pub session_id: i64,
    pub agent_id: &'a str,
    pub execution_id: &'a str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExecutionStatus {
    Running,
    Completed,
    Failed,
    Cancelled,
    Interrupted,
}

/// Limits are frozen after the first execution, apart from a one-time upgrade
/// of known default count budgets.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExecutionLimits {
    pub execution_audit_bytes: u64,
    pub session_audit_bytes: u64,
    pub execution_event_count: u64,
    pub session_event_count: u64,
    pub execution_artifact_bytes: u64,
    pub session_artifact_bytes: u64,
    pub execution_artifact_count: u64,
    pub session_artifact_count: u64,
    pub page_bytes: u64,
    pub execution_count: u64,
}

impl Default for ExecutionLimits {
    fn default() -> Self {
        Self {
            execution_audit_bytes: 8 * MIB,
            session_audit_bytes: 64 * MIB,
            execution_event_count: 4096,
            session_event_count: 32768,
            execution_artifact_bytes: 32 * MIB,
            session_artifact_bytes: 128 * MIB,
            execution_artifact_count: 130,
            session_artifact_count: 2048,
            page_bytes: 256 * 1024,
            execution_count: 256,
        }
    }
}

impl ExecutionLimits {
    fn legacy_default(&self) -> bool {
        [(32, 128), (130, 512)].into_iter().any(
            |(execution_artifact_count, session_artifact_count)| {
                *self
                    == Self {
                        execution_count: 64,
                        execution_artifact_count,
                        session_artifact_count,
                        ..Self::default()
                    }
            },
        )
    }

    pub fn validate(&self) -> Result<(), ExecutionError> {
        for (name, value, ceiling) in [
            (
                "execution_audit_bytes",
                self.execution_audit_bytes,
                64 * MIB,
            ),
            ("session_audit_bytes", self.session_audit_bytes, 512 * MIB),
            ("execution_event_count", self.execution_event_count, 16384),
            ("session_event_count", self.session_event_count, 65536),
            (
                "execution_artifact_bytes",
                self.execution_artifact_bytes,
                128 * MIB,
            ),
            (
                "session_artifact_bytes",
                self.session_artifact_bytes,
                1024 * MIB,
            ),
            (
                "execution_artifact_count",
                self.execution_artifact_count,
                130,
            ),
            ("session_artifact_count", self.session_artifact_count, 2048),
            ("page_bytes", self.page_bytes, MIB),
            ("execution_count", self.execution_count, 256),
        ] {
            if value == 0 || value > ceiling {
                return Err(ExecutionError::Invalid(format!(
                    "{name} must be in 1..={ceiling}"
                )));
            }
        }
        if self.execution_audit_bytes < START_RESERVE + TERMINAL_RESERVE
            || self.session_audit_bytes < self.execution_audit_bytes
            || self.execution_event_count < 2
            || self.session_event_count < self.execution_event_count
            || self.session_artifact_bytes < self.execution_artifact_bytes
            || self.session_artifact_count < self.execution_artifact_count
            || self.page_bytes < TERMINAL_RESERVE
            || self.page_bytes > self.execution_audit_bytes - TERMINAL_RESERVE
        {
            return Err(ExecutionError::Invalid(
                "limits must fit a start, a reserved terminal record, and one bounded page".into(),
            ));
        }
        Ok(())
    }
}

#[derive(Debug)]
pub enum ExecutionError {
    Invalid(String),
    NotFound,
    OwnerMismatch,
    AlreadyExists,
    Terminal(ExecutionStatus),
    LimitsMismatch,
    Limit {
        resource: &'static str,
        actual: u64,
        allowed: u64,
    },
    /// Evidence stays on disk. The host must resolve damage before resuming effects.
    Corrupt(String),
    Io(io::Error),
}

impl std::fmt::Display for ExecutionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Invalid(message) => write!(f, "invalid execution request: {message}"),
            Self::NotFound => f.write_str("session or execution not found"),
            Self::OwnerMismatch => f.write_str("execution owner does not match trusted scope"),
            Self::AlreadyExists => f.write_str("execution already exists"),
            Self::Terminal(status) => write!(f, "execution is already {status:?}"),
            Self::LimitsMismatch => f.write_str("session execution limits are immutable"),
            Self::Limit {
                resource,
                actual,
                allowed,
            } => {
                write!(
                    f,
                    "{resource} limit exceeded: actual {actual}, allowed {allowed}"
                )
            }
            Self::Corrupt(message) => write!(f, "corrupt execution storage: {message}"),
            Self::Io(error) => write!(f, "execution storage: {error}"),
        }
    }
}

impl std::error::Error for ExecutionError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            _ => None,
        }
    }
}

impl From<io::Error> for ExecutionError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ExecutionEventKind {
    Started {
        session_id: i64,
        agent_id: String,
        execution_id: String,
    },
    Event {
        event: Value,
    },
    Finished {
        status: ExecutionStatus,
        event: Option<Value>,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExecutionEvent {
    pub sequence: u64,
    pub record: ExecutionEventKind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExecutionInfo {
    pub status: ExecutionStatus,
    pub event_count: u64,
    pub audit_bytes: u64,
    pub artifact_count: u64,
    pub artifact_bytes: u64,
    pub next_sequence: u64,
}

#[derive(Debug, Clone)]
pub struct ExecutionEventPage {
    pub execution: ExecutionInfo,
    pub events: Vec<ExecutionEvent>,
    /// Encoded frame bytes, including the length/checksum headers.
    pub bytes: u64,
    pub next_sequence: u64,
    pub complete: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExecutionOutput {
    pub output_id: String,
    pub total_bytes: u64,
    pub media_type: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExecutionOutputChunk {
    pub output: ExecutionOutput,
    pub offset: u64,
    pub bytes: Vec<u8>,
    pub next_offset: u64,
    pub complete: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SessionConfig {
    version: u32,
    limits: ExecutionLimits,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct OutputMetadata {
    output: ExecutionOutput,
    checksum: u64,
}

struct StoredExecution {
    path: PathBuf,
    agent_id: String,
    execution_id: String,
    info: ExecutionInfo,
}

#[derive(Default)]
struct Usage {
    audit_bytes: u64,
    events: u64,
    artifact_bytes: u64,
    artifacts: u64,
}

struct SessionAudit {
    limits: ExecutionLimits,
    executions: Vec<StoredExecution>,
    usage: Usage,
}

#[derive(Debug, Serialize)]
pub struct ExecutionCapacity {
    pub executions: u64,
    pub artifacts: u64,
    pub events: u64,
    pub audit_bytes: u64,
    pub artifact_bytes: u64,
    pub near_limit: bool,
}

impl SessionStore {
    /// Remaining session budget including the terminal reserves of running programs.
    pub fn execution_capacity(
        &self,
        session_id: i64,
        defaults: &ExecutionLimits,
    ) -> Result<ExecutionCapacity, ExecutionError> {
        let scope = ExecutionScope {
            session_id,
            agent_id: "host",
            execution_id: "capacity",
        };
        self.execution_transaction(scope, false, || {
            let root = self.execution_root(session_id);
            let audit = if exists(&root)? {
                load_session(&root, session_id)?
            } else {
                SessionAudit {
                    limits: defaults.clone(),
                    executions: Vec::new(),
                    usage: Usage::default(),
                }
            };
            let limits = if audit.limits.legacy_default() && *defaults == ExecutionLimits::default()
            {
                defaults
            } else {
                &audit.limits
            };
            let mut near_limit = false;
            let mut remaining = |limit: u64, used: u64| {
                let left = limit.saturating_sub(used);
                near_limit |= left <= limit / 10;
                left
            };
            Ok(ExecutionCapacity {
                executions: remaining(limits.execution_count, audit.executions.len() as u64),
                artifacts: remaining(limits.session_artifact_count, audit.usage.artifacts),
                events: remaining(limits.session_event_count, audit.usage.events),
                audit_bytes: remaining(limits.session_audit_bytes, audit.usage.audit_bytes),
                artifact_bytes: remaining(
                    limits.session_artifact_bytes,
                    audit.usage.artifact_bytes,
                ),
                near_limit,
            })
        })
    }

    /// Durably creates an execution; a duplicate ID never replaces existing evidence.
    pub fn begin_execution(
        &self,
        scope: ExecutionScope<'_>,
        limits: &ExecutionLimits,
    ) -> Result<ExecutionInfo, ExecutionError> {
        limits.validate()?;
        self.execution_transaction(scope, true, || {
            let root = self.execution_root(scope.session_id);
            if !exists(&root)? {
                let state = root.parent().unwrap();
                private_directory(state)?;
                private_directory(&root)?;
                atomic_json(
                    &root.join("config.json"),
                    &SessionConfig {
                        version: 1,
                        limits: limits.clone(),
                    },
                )?;
            }
            let mut audit = load_session(&root, scope.session_id)?;
            if audit.limits != *limits {
                if audit.limits.legacy_default() && *limits == ExecutionLimits::default() {
                    atomic_json(
                        &root.join("config.json"),
                        &SessionConfig {
                            version: 1,
                            limits: limits.clone(),
                        },
                    )?;
                    audit.limits = limits.clone();
                } else {
                    return Err(ExecutionError::LimitsMismatch);
                }
            }
            if let Some(existing) = audit.find(scope.execution_id) {
                check_owner(existing, scope)?;
                return Err(ExecutionError::AlreadyExists);
            }
            limit(
                "execution_count",
                audit.executions.len() as u64 + 1,
                limits.execution_count,
            )?;
            let record = ExecutionEvent {
                sequence: 0,
                record: ExecutionEventKind::Started {
                    session_id: scope.session_id,
                    agent_id: scope.agent_id.into(),
                    execution_id: scope.execution_id.into(),
                },
            };
            let frame = encode_frame(&record, START_RESERVE)?;
            check_budget(&audit, None, frame.len() as u64 + TERMINAL_RESERVE, 2, 0, 0)?;
            let staging = tempfile::Builder::new()
                .prefix(".pending-")
                .tempdir_in(&root)?;
            private_directory(&staging.path().join("outputs"))?;
            let path = staging.path().join("audit.bin");
            create_bytes(&path, &frame)?;
            sync_directory(staging.path())?;
            let destination = root.join(hex(scope.execution_id));
            publish_directory(staging, &destination)?;
            Ok(ExecutionInfo {
                status: ExecutionStatus::Running,
                event_count: 1,
                audit_bytes: frame.len() as u64,
                artifact_count: 0,
                artifact_bytes: 0,
                next_sequence: 1,
            })
        })
    }

    /// Commits one opaque JSON event and returns its durable, monotonically increasing sequence.
    pub fn append_execution_event(
        &self,
        scope: ExecutionScope<'_>,
        event: &Value,
    ) -> Result<u64, ExecutionError> {
        self.execution_transaction(scope, true, || {
            let audit = load_session(&self.execution_root(scope.session_id), scope.session_id)?;
            let execution = audit.owned(scope)?;
            running(execution)?;
            let sequence = execution.info.next_sequence;
            let frame = encode_frame(
                &ExecutionEvent {
                    sequence,
                    record: ExecutionEventKind::Event {
                        event: event.clone(),
                    },
                },
                audit.limits.page_bytes,
            )?;
            check_budget(&audit, Some(execution), frame.len() as u64, 1, 0, 0)?;
            append_frame(&execution.path, &frame)?;
            Ok(sequence)
        })
    }

    /// Commits a terminal record using the space reserved at begin time.
    /// Repeating the identical finish is idempotent; a different finish is rejected.
    pub fn finish_execution(
        &self,
        scope: ExecutionScope<'_>,
        status: ExecutionStatus,
        event: Option<&Value>,
    ) -> Result<ExecutionInfo, ExecutionError> {
        if status == ExecutionStatus::Running {
            return Err(ExecutionError::Invalid(
                "finish requires a terminal status".into(),
            ));
        }
        self.execution_transaction(scope, true, || {
            let audit = load_session(&self.execution_root(scope.session_id), scope.session_id)?;
            let execution = audit.owned(scope)?;
            if execution.info.status != ExecutionStatus::Running {
                let mut identical = false;
                replay(
                    &execution.path,
                    scope.session_id,
                    &audit.limits,
                    |record, _| {
                        if let ExecutionEventKind::Finished {
                            status: saved,
                            event: saved_event,
                        } = &record.record
                        {
                            identical = *saved == status && saved_event.as_ref() == event;
                        }
                        Ok(())
                    },
                )?;
                return if identical {
                    Ok(execution.info.clone())
                } else {
                    Err(ExecutionError::Terminal(execution.info.status))
                };
            }
            let frame = encode_frame(
                &ExecutionEvent {
                    sequence: execution.info.next_sequence,
                    record: ExecutionEventKind::Finished {
                        status,
                        event: event.cloned(),
                    },
                },
                TERMINAL_RESERVE,
            )?;
            append_frame(&execution.path, &frame)?;
            let mut info = execution.info.clone();
            info.status = status;
            info.audit_bytes += frame.len() as u64;
            info.event_count += 1;
            info.next_sequence += 1;
            Ok(info)
        })
    }

    /// The host calls this only after confirming the execution's process has ended.
    pub fn mark_execution_interrupted(
        &self,
        scope: ExecutionScope<'_>,
        event: Option<&Value>,
    ) -> Result<ExecutionInfo, ExecutionError> {
        self.finish_execution(scope, ExecutionStatus::Interrupted, event)
    }

    pub fn execution_info(
        &self,
        scope: ExecutionScope<'_>,
    ) -> Result<ExecutionInfo, ExecutionError> {
        self.execution_transaction(scope, false, || {
            let audit = load_session(&self.execution_root(scope.session_id), scope.session_id)?;
            Ok(audit.owned(scope)?.info.clone())
        })
    }

    /// Reads a bounded page beginning at an inclusive sequence.
    pub fn execution_events(
        &self,
        scope: ExecutionScope<'_>,
        from_sequence: u64,
        max_events: u64,
        max_bytes: u64,
    ) -> Result<ExecutionEventPage, ExecutionError> {
        self.execution_transaction(scope, false, || {
            let audit = load_session(&self.execution_root(scope.session_id), scope.session_id)?;
            let execution = audit.owned(scope)?;
            page_limits(
                max_events,
                audit.limits.execution_event_count,
                "page_events",
            )?;
            page_limits(max_bytes, audit.limits.page_bytes, "page_bytes")?;
            if from_sequence > execution.info.next_sequence {
                return Err(ExecutionError::Invalid(
                    "sequence is beyond the execution".into(),
                ));
            }
            let mut events = Vec::new();
            let mut bytes = 0;
            let mut next_sequence = from_sequence;
            replay(
                &execution.path,
                scope.session_id,
                &audit.limits,
                |record, size| {
                    if record.sequence < from_sequence || events.len() as u64 >= max_events {
                        return Ok(());
                    }
                    if bytes + size > max_bytes {
                        if events.is_empty() {
                            return Err(ExecutionError::Limit {
                                resource: "page_bytes",
                                actual: size,
                                allowed: max_bytes,
                            });
                        }
                        return Ok(());
                    }
                    // A page always describes a contiguous prefix, even if later records are smaller.
                    if record.sequence == next_sequence {
                        next_sequence += 1;
                        bytes += size;
                        events.push(record.clone());
                    }
                    Ok(())
                },
            )?;
            Ok(ExecutionEventPage {
                execution: execution.info.clone(),
                events,
                bytes,
                next_sequence,
                complete: next_sequence == execution.info.next_sequence,
            })
        })
    }

    /// Retains every input byte, or returns a limit/error without publishing an artifact.
    pub fn retain_execution_output(
        &self,
        scope: ExecutionScope<'_>,
        media_type: &str,
        bytes: &[u8],
    ) -> Result<ExecutionOutput, ExecutionError> {
        if media_type.is_empty()
            || media_type.len() > 128
            || !media_type
                .bytes()
                .all(|b| b.is_ascii_graphic() || b == b' ')
        {
            return Err(ExecutionError::Invalid("invalid media type".into()));
        }
        self.execution_transaction(scope, true, || {
            let audit = load_session(&self.execution_root(scope.session_id), scope.session_id)?;
            let execution = audit.owned(scope)?;
            running(execution)?;
            check_budget(&audit, Some(execution), 0, 0, bytes.len() as u64, 1)?;
            let outputs = execution.path.join("outputs");
            let staging = tempfile::Builder::new()
                .prefix(".pending-")
                .rand_bytes(20)
                .tempdir_in(&outputs)?;
            let name = staging.path().file_name().unwrap().to_str().unwrap();
            let output_id = format!("o{}", name.strip_prefix(".pending-").unwrap());
            let output = ExecutionOutput {
                output_id: output_id.clone(),
                total_bytes: bytes.len() as u64,
                media_type: media_type.into(),
            };
            create_bytes(&staging.path().join("data"), bytes)?;
            atomic_json(
                &staging.path().join("metadata.json"),
                &OutputMetadata {
                    output: output.clone(),
                    checksum: xxhash_rust::xxh3::xxh3_64(bytes),
                },
            )?;
            sync_directory(staging.path())?;
            publish_directory(staging, &outputs.join(output_id))?;
            Ok(output)
        })
    }

    /// Reads exact bytes. UTF-8 code points may cross chunk boundaries.
    pub fn execution_output(
        &self,
        scope: ExecutionScope<'_>,
        output_id: &str,
        offset: u64,
        max_bytes: u64,
    ) -> Result<ExecutionOutputChunk, ExecutionError> {
        validate_output_id(output_id)?;
        self.execution_transaction(scope, false, || {
            let audit = load_session(&self.execution_root(scope.session_id), scope.session_id)?;
            let execution = audit.owned(scope)?;
            page_limits(max_bytes, audit.limits.page_bytes, "page_bytes")?;
            let directory = execution.path.join("outputs").join(output_id);
            if !exists(&directory)? {
                return Err(ExecutionError::NotFound);
            }
            let metadata = read_output(&directory, &audit.limits)?;
            if offset > metadata.output.total_bytes {
                return Err(ExecutionError::Invalid(
                    "offset is beyond the output".into(),
                ));
            }
            let mut file = open_regular(&directory.join("data"))?;
            let mut hasher = xxhash_rust::xxh3::Xxh3::new();
            let mut buffer = [0; 16 * 1024];
            let mut total = 0;
            let mut bounded = Read::by_ref(&mut file).take(metadata.output.total_bytes + 1);
            loop {
                let count = bounded.read(&mut buffer)?;
                if count == 0 {
                    break;
                }
                hasher.update(&buffer[..count]);
                total += count as u64;
            }
            if total != metadata.output.total_bytes || hasher.digest() != metadata.checksum {
                return Err(corrupt("output checksum mismatch"));
            }
            file.seek(SeekFrom::Start(offset))?;
            let count = max_bytes.min(metadata.output.total_bytes - offset);
            let mut bytes = vec![0; count as usize];
            file.read_exact(&mut bytes)?;
            let next_offset = offset + count;
            Ok(ExecutionOutputChunk {
                complete: next_offset == metadata.output.total_bytes,
                output: metadata.output,
                offset,
                bytes,
                next_offset,
            })
        })
    }

    fn execution_root(&self, id: i64) -> PathBuf {
        self.directory()
            .join(format!("{id}.state"))
            .join("executions-v1")
    }

    pub(super) fn execution_transaction<T>(
        &self,
        scope: ExecutionScope<'_>,
        _writing: bool,
        f: impl FnOnce() -> Result<T, ExecutionError>,
    ) -> Result<T, ExecutionError> {
        validate_scope(scope)?;
        check_directory(&self.db.root)?;
        check_directory(&self.directory())?;
        for path in [
            self.lock(scope.session_id),
            self.index(scope.session_id),
            self.journal(scope.session_id),
        ] {
            if exists(&path)? {
                check_regular(&path)?;
            }
        }
        let result = self.transaction(scope.session_id, |index| {
            Ok((|| {
                if index.meta.is_none() && !index.has_history {
                    return Err(ExecutionError::NotFound);
                }
                let state = self.directory().join(format!("{}.state", scope.session_id));
                if exists(&state)? {
                    check_directory(&state)?;
                }
                #[cfg(windows)]
                if _writing {
                    let root = self.execution_root(scope.session_id);
                    let storage = if exists(&root)? {
                        check_directory(&root)?;
                        root
                    } else if exists(&state)? {
                        state
                    } else {
                        self.directory()
                    };
                    windows_storage::preflight(&storage)?;
                }
                f()
            })())
        });
        match result {
            Ok(result) => result,
            Err(error) if error.kind() == io::ErrorKind::NotFound => Err(ExecutionError::NotFound),
            Err(error) => Err(ExecutionError::Io(error)),
        }
    }
}

impl SessionAudit {
    fn find(&self, execution_id: &str) -> Option<&StoredExecution> {
        self.executions
            .iter()
            .find(|e| e.execution_id == execution_id)
    }

    fn owned(&self, scope: ExecutionScope<'_>) -> Result<&StoredExecution, ExecutionError> {
        let execution = self
            .find(scope.execution_id)
            .ok_or(ExecutionError::NotFound)?;
        check_owner(execution, scope)?;
        Ok(execution)
    }
}

fn check_owner(
    execution: &StoredExecution,
    scope: ExecutionScope<'_>,
) -> Result<(), ExecutionError> {
    if execution.agent_id != scope.agent_id {
        return Err(ExecutionError::OwnerMismatch);
    }
    Ok(())
}

fn running(execution: &StoredExecution) -> Result<(), ExecutionError> {
    if execution.info.status != ExecutionStatus::Running {
        return Err(ExecutionError::Terminal(execution.info.status));
    }
    Ok(())
}

fn validate_identifier(value: &str) -> Result<(), ExecutionError> {
    if value.is_empty()
        || value.len() > MAX_ID_BYTES
        || value == "."
        || value == ".."
        || !value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._:-".contains(&b))
    {
        return Err(ExecutionError::Invalid(format!(
            "identity must contain 1..={MAX_ID_BYTES} ASCII letters, digits, '.', '_', ':', or '-'"
        )));
    }
    Ok(())
}

fn validate_scope(scope: ExecutionScope<'_>) -> Result<(), ExecutionError> {
    if scope.session_id <= 0 {
        return Err(ExecutionError::Invalid(
            "session ID must be positive".into(),
        ));
    }
    validate_identifier(scope.agent_id)?;
    validate_identifier(scope.execution_id)
}

fn validate_output_id(id: &str) -> Result<(), ExecutionError> {
    if id.len() != 21 || !id.starts_with('o') || !id.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return Err(ExecutionError::Invalid("invalid opaque output ID".into()));
    }
    Ok(())
}

fn hex(value: &str) -> String {
    value
        .as_bytes()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn corrupt(message: impl Into<String>) -> ExecutionError {
    ExecutionError::Corrupt(message.into())
}

fn limit(resource: &'static str, actual: u64, allowed: u64) -> Result<(), ExecutionError> {
    if actual > allowed {
        return Err(ExecutionError::Limit {
            resource,
            actual,
            allowed,
        });
    }
    Ok(())
}

fn page_limits(actual: u64, allowed: u64, resource: &'static str) -> Result<(), ExecutionError> {
    if actual == 0 {
        return Err(ExecutionError::Invalid(format!(
            "{resource} must be positive"
        )));
    }
    limit(resource, actual, allowed)
}

fn charged(info: &ExecutionInfo) -> (u64, u64) {
    let reserve = u64::from(info.status == ExecutionStatus::Running);
    (
        info.audit_bytes + reserve * TERMINAL_RESERVE,
        info.event_count + reserve,
    )
}

fn check_budget(
    audit: &SessionAudit,
    execution: Option<&StoredExecution>,
    audit_bytes: u64,
    events: u64,
    artifact_bytes: u64,
    artifacts: u64,
) -> Result<(), ExecutionError> {
    let (current_bytes, current_events) = execution.map(|e| charged(&e.info)).unwrap_or_default();
    let current_artifact_bytes = execution.map(|e| e.info.artifact_bytes).unwrap_or(0);
    let current_artifacts = execution.map(|e| e.info.artifact_count).unwrap_or(0);
    for (name, actual, allowed) in [
        (
            "execution_audit_bytes",
            current_bytes + audit_bytes,
            audit.limits.execution_audit_bytes,
        ),
        (
            "session_audit_bytes",
            audit.usage.audit_bytes + audit_bytes,
            audit.limits.session_audit_bytes,
        ),
        (
            "execution_event_count",
            current_events + events,
            audit.limits.execution_event_count,
        ),
        (
            "session_event_count",
            audit.usage.events + events,
            audit.limits.session_event_count,
        ),
        (
            "execution_artifact_bytes",
            current_artifact_bytes + artifact_bytes,
            audit.limits.execution_artifact_bytes,
        ),
        (
            "session_artifact_bytes",
            audit.usage.artifact_bytes + artifact_bytes,
            audit.limits.session_artifact_bytes,
        ),
        (
            "execution_artifact_count",
            current_artifacts + artifacts,
            audit.limits.execution_artifact_count,
        ),
        (
            "session_artifact_count",
            audit.usage.artifacts + artifacts,
            audit.limits.session_artifact_count,
        ),
    ] {
        limit(name, actual, allowed)?;
    }
    Ok(())
}

fn load_session(root: &Path, session_id: i64) -> Result<SessionAudit, ExecutionError> {
    if !exists(root)? {
        return Err(ExecutionError::NotFound);
    }
    check_directory(root)?;
    let config: SessionConfig = read_metadata(&root.join("config.json"))?;
    if config.version != 1 {
        return Err(corrupt("unsupported execution storage version"));
    }
    config
        .limits
        .validate()
        .map_err(|e| corrupt(e.to_string()))?;
    let mut audit = SessionAudit {
        limits: config.limits,
        executions: Vec::new(),
        usage: Usage::default(),
    };
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        let name = entry.file_name();
        let name = name
            .to_str()
            .ok_or_else(|| corrupt("non-UTF8 execution entry"))?;
        if name == "config.json" {
            continue;
        }
        if name.is_empty()
            || name.len() > 256
            || name.len() % 2 != 0
            || !name
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return Err(corrupt(
                "unexpected execution entry; incomplete evidence retained",
            ));
        }
        if audit.executions.len() as u64 >= audit.limits.execution_count {
            return Err(corrupt("stored execution count exceeds limits"));
        }
        let path = entry.path();
        check_directory(&path)?;
        exact_entries(&path, &["audit.bin", "outputs"])?;
        let mut execution = replay(&path, session_id, &audit.limits, |_, _| Ok(()))?;
        if name != hex(&execution.execution_id) {
            return Err(corrupt("execution directory identity mismatch"));
        }
        let outputs = path.join("outputs");
        check_directory(&outputs)?;
        for entry in fs::read_dir(&outputs)? {
            let entry = entry?;
            if execution.info.artifact_count >= audit.limits.execution_artifact_count {
                return Err(corrupt("stored artifact count exceeds limits"));
            }
            let metadata = read_output(&entry.path(), &audit.limits)?;
            execution.info.artifact_count += 1;
            execution.info.artifact_bytes += metadata.output.total_bytes;
            if execution.info.artifact_bytes > audit.limits.execution_artifact_bytes {
                return Err(corrupt("stored artifact bytes exceed limits"));
            }
        }
        let (bytes, events) = charged(&execution.info);
        audit.usage.audit_bytes += bytes;
        audit.usage.events += events;
        audit.usage.artifact_bytes += execution.info.artifact_bytes;
        audit.usage.artifacts += execution.info.artifact_count;
        check_budget(&audit, Some(&execution), 0, 0, 0, 0).map_err(|e| corrupt(e.to_string()))?;
        audit.executions.push(execution);
    }
    Ok(audit)
}

fn replay(
    directory: &Path,
    session_id: i64,
    limits: &ExecutionLimits,
    mut visit: impl FnMut(&ExecutionEvent, u64) -> Result<(), ExecutionError>,
) -> Result<StoredExecution, ExecutionError> {
    let file = open_regular(&directory.join("audit.bin"))?;
    let total = file.metadata()?.len();
    if total == 0 || total > limits.execution_audit_bytes {
        return Err(corrupt("invalid audit file size"));
    }
    let mut reader = BufReader::new(file);
    let mut position = 0;
    let mut next_sequence = 0;
    let mut owner = None;
    let mut status = ExecutionStatus::Running;
    while position < total {
        if total - position < FRAME_HEADER {
            return Err(corrupt(format!(
                "incomplete audit header at byte {position}"
            )));
        }
        let mut header = [0; FRAME_HEADER as usize];
        read_evidence(&mut reader, &mut header, position)?;
        let length = u64::from_le_bytes(header[..8].try_into().unwrap());
        let checksum = u64::from_le_bytes(header[8..].try_into().unwrap());
        if length == 0 || length > limits.page_bytes - FRAME_HEADER {
            return Err(corrupt(format!(
                "invalid audit frame length at byte {position}"
            )));
        }
        if length > total - position - FRAME_HEADER {
            return Err(corrupt(format!(
                "incomplete audit frame at byte {position}"
            )));
        }
        let mut bytes = vec![0; length as usize];
        read_evidence(&mut reader, &mut bytes, position)?;
        if xxhash_rust::xxh3::xxh3_64(&bytes) != checksum {
            return Err(corrupt(format!(
                "audit checksum mismatch at byte {position}"
            )));
        }
        let record: ExecutionEvent = serde_json::from_slice(&bytes)
            .map_err(|e| corrupt(format!("audit JSON at byte {position}: {e}")))?;
        if record.sequence != next_sequence
            || status != ExecutionStatus::Running
            || next_sequence >= limits.execution_event_count
        {
            return Err(corrupt(format!(
                "invalid audit sequence at byte {position}"
            )));
        }
        match &record.record {
            ExecutionEventKind::Started {
                session_id: saved_session,
                agent_id,
                execution_id,
            } => {
                if next_sequence != 0
                    || *saved_session != session_id
                    || length + FRAME_HEADER > START_RESERVE
                {
                    return Err(corrupt("invalid execution start"));
                }
                validate_identifier(agent_id).map_err(|e| corrupt(e.to_string()))?;
                validate_identifier(execution_id).map_err(|e| corrupt(e.to_string()))?;
                owner = Some((agent_id.clone(), execution_id.clone()));
            }
            ExecutionEventKind::Event { .. } => {
                if owner.is_none() {
                    return Err(corrupt("audit lacks an execution start"));
                }
            }
            ExecutionEventKind::Finished {
                status: terminal, ..
            } => {
                if owner.is_none()
                    || *terminal == ExecutionStatus::Running
                    || length + FRAME_HEADER > TERMINAL_RESERVE
                {
                    return Err(corrupt("invalid execution finish"));
                }
                status = *terminal;
            }
        }
        visit(&record, length + FRAME_HEADER)?;
        next_sequence += 1;
        position += length + FRAME_HEADER;
    }
    let (agent_id, execution_id) = owner.ok_or_else(|| corrupt("missing execution identity"))?;
    Ok(StoredExecution {
        path: directory.to_path_buf(),
        agent_id,
        execution_id,
        info: ExecutionInfo {
            status,
            event_count: next_sequence,
            next_sequence,
            audit_bytes: total,
            artifact_count: 0,
            artifact_bytes: 0,
        },
    })
}

fn read_evidence(
    reader: &mut impl Read,
    bytes: &mut [u8],
    position: u64,
) -> Result<(), ExecutionError> {
    match reader.read_exact(bytes) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => {
            Err(corrupt(format!("incomplete evidence at byte {position}")))
        }
        Err(error) => Err(error.into()),
    }
}

fn encode_frame(record: &ExecutionEvent, allowed: u64) -> Result<Vec<u8>, ExecutionError> {
    // Serialization is capped while writing; an arbitrarily large caller value
    // never creates an arbitrarily large intermediate JSON allocation.
    struct Bounded {
        bytes: Vec<u8>,
        allowed: u64,
        actual: u64,
    }
    impl Write for Bounded {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.actual = self.actual.saturating_add(bytes.len() as u64);
            if self.actual <= self.allowed {
                self.bytes.extend_from_slice(bytes);
            }
            Ok(bytes.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let mut writer = Bounded {
        bytes: Vec::new(),
        allowed: allowed - FRAME_HEADER,
        actual: 0,
    };
    serde_json::to_writer(&mut writer, record)
        .map_err(|e| ExecutionError::Invalid(e.to_string()))?;
    limit("event_frame_bytes", writer.actual + FRAME_HEADER, allowed)?;
    serde_json::from_slice::<ExecutionEvent>(&writer.bytes)
        .map_err(|e| ExecutionError::Invalid(format!("event exceeds JSON parsing limits: {e}")))?;
    let mut frame = Vec::with_capacity((writer.actual + FRAME_HEADER) as usize);
    frame.extend_from_slice(&writer.actual.to_le_bytes());
    frame.extend_from_slice(&xxhash_rust::xxh3::xxh3_64(&writer.bytes).to_le_bytes());
    frame.extend_from_slice(&writer.bytes);
    Ok(frame)
}

fn append_frame(directory: &Path, frame: &[u8]) -> Result<(), ExecutionError> {
    let path = directory.join("audit.bin");
    let before = check_regular(&path)?;
    let mut file = OpenOptions::new().append(true).open(&path)?;
    same_file(&before, &file.metadata()?)?;
    write_and_sync(&mut file, frame)?;
    Ok(())
}

fn write_and_sync(file: &mut File, bytes: &[u8]) -> io::Result<()> {
    file.write_all(bytes)?;
    file.sync_all()
}

fn read_output(
    directory: &Path,
    limits: &ExecutionLimits,
) -> Result<OutputMetadata, ExecutionError> {
    check_directory(directory)?;
    let id = directory
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or_else(|| corrupt("invalid output directory"))?;
    validate_output_id(id).map_err(|e| corrupt(e.to_string()))?;
    exact_entries(directory, &["metadata.json", "data"])?;
    let metadata: OutputMetadata = read_metadata(&directory.join("metadata.json"))?;
    if metadata.output.output_id != id
        || metadata.output.total_bytes > limits.execution_artifact_bytes
        || metadata.output.media_type.is_empty()
        || metadata.output.media_type.len() > 128
        || !metadata
            .output
            .media_type
            .bytes()
            .all(|b| b.is_ascii_graphic() || b == b' ')
    {
        return Err(corrupt("invalid output metadata"));
    }
    let data = check_regular(&directory.join("data"))?;
    if data.len() != metadata.output.total_bytes {
        return Err(corrupt("output length mismatch"));
    }
    Ok(metadata)
}

fn exact_entries(directory: &Path, allowed: &[&str]) -> Result<(), ExecutionError> {
    let mut count = 0;
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        count += 1;
        if count > allowed.len() || !allowed.iter().any(|name| entry.file_name() == *name) {
            return Err(corrupt("unexpected entry; incomplete evidence retained"));
        }
    }
    if count != allowed.len() {
        return Err(corrupt("missing storage entry"));
    }
    Ok(())
}

fn read_metadata<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T, ExecutionError> {
    let mut file = open_regular(path)?;
    let length = file.metadata()?.len();
    if length == 0 || length > METADATA_LIMIT {
        return Err(corrupt("invalid metadata size"));
    }
    let mut bytes = Vec::with_capacity(length as usize);
    Read::by_ref(&mut file)
        .take(METADATA_LIMIT + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 != length {
        return Err(corrupt("metadata changed while reading"));
    }
    serde_json::from_slice(&bytes).map_err(|e| corrupt(format!("invalid metadata: {e}")))
}

fn exists(path: &Path) -> Result<bool, ExecutionError> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error.into()),
    }
}

fn no_link(metadata: &Metadata) -> Result<(), ExecutionError> {
    if metadata.file_type().is_symlink() {
        return Err(corrupt("symlink in execution storage"));
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if metadata.file_attributes() & 0x400 != 0 {
            return Err(corrupt("reparse point in execution storage"));
        }
    }
    Ok(())
}

pub(super) fn check_directory(path: &Path) -> Result<(), ExecutionError> {
    let metadata = fs::symlink_metadata(path)?;
    no_link(&metadata)?;
    if !metadata.is_dir() {
        return Err(corrupt("expected a storage directory"));
    }
    Ok(())
}

fn check_regular(path: &Path) -> Result<Metadata, ExecutionError> {
    let metadata = fs::symlink_metadata(path)?;
    no_link(&metadata)?;
    if !metadata.is_file() {
        return Err(corrupt("expected a regular storage file"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if metadata.nlink() != 1 {
            return Err(corrupt("hard link in execution storage"));
        }
    }
    Ok(metadata)
}

fn same_file(before: &Metadata, after: &Metadata) -> Result<(), ExecutionError> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if before.dev() != after.dev() || before.ino() != after.ino() || after.nlink() != 1 {
            return Err(corrupt("storage file changed while opening"));
        }
    }
    if before.len() != after.len() || !after.is_file() {
        return Err(corrupt("storage file changed while opening"));
    }
    Ok(())
}

pub(super) fn open_regular(path: &Path) -> Result<File, ExecutionError> {
    let before = check_regular(path)?;
    let file = File::open(path)?;
    same_file(&before, &file.metadata()?)?;
    Ok(file)
}

pub(super) fn private_directory(path: &Path) -> Result<(), ExecutionError> {
    if exists(path)? {
        return check_directory(path);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        fs::DirBuilder::new().mode(0o700).create(path)?;
    }
    #[cfg(not(unix))]
    fs::create_dir(path)?;
    sync_directory(
        path.parent()
            .ok_or_else(|| corrupt("missing directory parent"))?,
    )?;
    Ok(())
}

fn create_bytes(path: &Path, bytes: &[u8]) -> Result<(), ExecutionError> {
    let parent = path
        .parent()
        .ok_or_else(|| corrupt("missing file parent"))?;
    let mut temporary = tempfile::NamedTempFile::new_in(parent)?;
    temporary.write_all(bytes)?;
    temporary.as_file().sync_all()?;
    temporary
        .persist_noclobber(path)
        .map_err(|e| ExecutionError::Io(e.error))?;
    sync_directory(parent)
}

fn publish_directory(staging: tempfile::TempDir, destination: &Path) -> Result<(), ExecutionError> {
    if exists(destination)? {
        return Err(ExecutionError::AlreadyExists);
    }
    fs::rename(staging.path(), destination)?;
    // The session lock serializes destination allocation; unpublished staging
    // directories after a crash remain evidence and cause a fail-closed read.
    sync_directory(
        destination
            .parent()
            .ok_or_else(|| corrupt("missing publish parent"))?,
    )
}

fn sync_directory(path: &Path) -> Result<(), ExecutionError> {
    #[cfg(unix)]
    File::open(path)?.sync_all()?;
    #[cfg(windows)]
    windows_storage::open_directory(path)?.sync_all()?;
    Ok(())
}

#[cfg(any(windows, test))]
mod windows_storage {
    use std::io;
    #[cfg(windows)]
    use std::{ffi::c_void, fs::File, os::windows::io::AsRawHandle, path::Path};

    fn unsupported() -> io::Error {
        io::Error::new(
            io::ErrorKind::Unsupported,
            "Windows execution storage requires a verified local NTFS volume",
        )
    }

    pub(super) fn volume_root(path: &[u16]) -> io::Result<Vec<u16>> {
        let prefix: Vec<u16> = r"\\?\Volume{".encode_utf16().collect();
        let end = prefix.len() + 36;
        if !path.starts_with(&prefix)
            || path.get(end..end + 2) != Some(&[b'}' as u16, b'\\' as u16])
            || !path[prefix.len()..end]
                .iter()
                .enumerate()
                .all(|(index, unit)| {
                    if matches!(index, 8 | 13 | 18 | 23) {
                        *unit == b'-' as u16
                    } else {
                        u8::try_from(*unit).is_ok_and(|byte| byte.is_ascii_hexdigit())
                    }
                })
        {
            return Err(unsupported());
        }
        let mut root = path[..end + 2].to_vec();
        root.push(0);
        Ok(root)
    }

    pub(super) fn validate_volume(drive_type: u32, filesystem: &[u16]) -> io::Result<()> {
        let end = filesystem
            .iter()
            .position(|unit| *unit == 0)
            .ok_or_else(unsupported)?;
        let name = String::from_utf16(&filesystem[..end]).map_err(|_| unsupported())?;
        // Fixed and removable disks are local; unknown, remote and volatile media are rejected.
        if !matches!(drive_type, 2 | 3) || !name.eq_ignore_ascii_case("NTFS") {
            return Err(unsupported());
        }
        Ok(())
    }

    #[cfg(windows)]
    #[link(name = "kernel32")]
    extern "system" {
        #[link_name = "GetFinalPathNameByHandleW"]
        fn final_path(handle: *mut c_void, path: *mut u16, size: u32, flags: u32) -> u32;
        #[link_name = "GetDriveTypeW"]
        fn drive_type(root: *const u16) -> u32;
        #[link_name = "GetVolumeInformationByHandleW"]
        fn volume_information(
            handle: *mut c_void,
            name: *mut u16,
            name_size: u32,
            serial: *mut u32,
            component_length: *mut u32,
            flags: *mut u32,
            filesystem: *mut u16,
            filesystem_size: u32,
        ) -> i32;
    }

    #[cfg(windows)]
    pub(super) fn check_handle(handle: *mut c_void) -> io::Result<()> {
        let mut path = vec![0; 32768];
        // The live directory handle resolves mount points. Network shares have no volume GUID path.
        // SAFETY: the output buffer has the stated capacity; Windows validates the handle.
        let length = unsafe { final_path(handle, path.as_mut_ptr(), path.len() as u32, 1) };
        if length == 0 {
            return Err(io::Error::last_os_error());
        }
        if length as usize >= path.len() {
            return Err(unsupported());
        }
        let root = volume_root(&path[..length as usize])?;
        // SAFETY: volume_root returns a NUL-terminated volume GUID root.
        let kind = unsafe { drive_type(root.as_ptr()) };
        let mut filesystem = [0; 261];
        // SAFETY: optional outputs are null; the filesystem buffer has the stated capacity.
        let success = unsafe {
            volume_information(
                handle,
                std::ptr::null_mut(),
                0,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                filesystem.as_mut_ptr(),
                filesystem.len() as u32,
            )
        };
        if success == 0 {
            return Err(io::Error::last_os_error());
        }
        validate_volume(kind, &filesystem)
    }

    #[cfg(windows)]
    pub(super) fn open_directory(path: &Path) -> io::Result<File> {
        use std::os::windows::fs::OpenOptionsExt;
        // FlushFileBuffers requires GENERIC_WRITE; BACKUP_SEMANTICS permits directory handles.
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(0x02000000)
            .open(path)?;
        let metadata = file.metadata()?;
        if !metadata.is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "expected a directory",
            ));
        }
        super::no_link(&metadata).map_err(io::Error::other)?;
        Ok(file)
    }

    #[cfg(windows)]
    pub(super) fn preflight(path: &Path) -> io::Result<()> {
        let directory = open_directory(path)?;
        check_handle(directory.as_raw_handle())?;
        directory.sync_all()
    }
}
