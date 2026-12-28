//! Durable session view decisions. Snapshot bytes and validation belong to the sandbox.

use super::executions::{
    check_directory, open_regular, private_directory, ExecutionError, ExecutionScope,
};
use super::{atomic_json, SessionStore};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    fs,
    io::{self, Read, Write},
    path::PathBuf,
};

const CONTROL_LIMIT: u64 = 16 * 1024;
const MANIFEST_LIMIT: usize = 16 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExecutionViewPhase {
    Prepared,
    InFlight,
    AwaitingDecision,
    Publishing,
    RecoveryRequired,
    Closed,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExecutionViewControl {
    pub view_id: String,
    pub revision: u64,
    pub phase: ExecutionViewPhase,
    pub needs_user_decision: bool,
    pub manifest: Option<String>,
    pub in_flight_execution: Option<String>,
    pub recovery_refs: Vec<String>,
}

/// An explicit trusted Host action, never decoded from a guest request.
#[derive(Clone, Copy)]
pub enum ExecutionViewAuthority {
    Execution,
    UserDecision,
}

/// Native paths retain every byte/code unit when encoded in a JSON manifest.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NativePath {
    Unix(Vec<u8>),
    Windows(Vec<u16>),
}

impl NativePath {
    pub fn from_path(path: &std::path::Path) -> Self {
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStrExt;
            Self::Unix(path.as_os_str().as_bytes().to_vec())
        }
        #[cfg(windows)]
        {
            use std::os::windows::ffi::OsStrExt;
            Self::Windows(path.as_os_str().encode_wide().collect())
        }
    }
    pub fn to_path(&self) -> Result<PathBuf, ExecutionError> {
        #[cfg(unix)]
        if let Self::Unix(bytes) = self {
            use std::os::unix::ffi::OsStringExt;
            return Ok(std::ffi::OsString::from_vec(bytes.clone()).into());
        }
        #[cfg(windows)]
        if let Self::Windows(units) = self {
            use std::os::windows::ffi::OsStringExt;
            return Ok(std::ffi::OsString::from_wide(units).into());
        }
        Err(ExecutionError::Invalid(
            "manifest path belongs to another platform".into(),
        ))
    }
}

impl SessionStore {
    fn view_directory(&self, id: i64) -> PathBuf {
        self.directory()
            .join(format!("{id}.state"))
            .join("code-mode-views-v1")
    }

    fn read_view_control_locked(
        &self,
        id: i64,
    ) -> Result<Option<ExecutionViewControl>, ExecutionError> {
        let state = self.directory().join(format!("{id}.state"));
        for directory in [&state, &self.view_directory(id)] {
            match fs::symlink_metadata(directory) {
                Ok(_) => check_directory(directory)?,
                Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
                Err(e) => return Err(e.into()),
            }
        }
        let path = self.view_directory(id).join("control.json");
        let file = match open_regular(&path) {
            Ok(file) => file,
            Err(ExecutionError::Io(e)) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        };
        let mut bytes = Vec::new();
        file.take(CONTROL_LIMIT + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > CONTROL_LIMIT {
            return Err(ExecutionError::Corrupt(
                "view control exceeds its budget".into(),
            ));
        }
        let control: ExecutionViewControl = serde_json::from_slice(&bytes)
            .map_err(|e| ExecutionError::Corrupt(format!("invalid view control: {e}")))?;
        validate_control(&control)?;
        Ok(Some(control))
    }

    pub fn execution_view_control(
        &self,
        session_id: i64,
    ) -> Result<Option<ExecutionViewControl>, ExecutionError> {
        self.execution_transaction(control_scope(session_id), false, || {
            self.read_view_control_locked(session_id)
        })
    }

    pub fn compare_exchange_execution_view(
        &self,
        session_id: i64,
        expected_revision: u64,
        next: &ExecutionViewControl,
        authority: ExecutionViewAuthority,
    ) -> Result<(), ExecutionError> {
        if !self.is_durable() {
            return Err(ExecutionError::Invalid(
                "Code Mode requires a durable session database".into(),
            ));
        }
        validate_control(next)?;
        self.execution_transaction(control_scope(session_id), true, || {
            let current = self.read_view_control_locked(session_id)?;
            let revision = current.as_ref().map_or(0, |c| c.revision);
            if revision != expected_revision
                || next.revision
                    != revision
                        .checked_add(1)
                        .ok_or_else(|| ExecutionError::Invalid("view revision overflow".into()))?
            {
                return Err(ExecutionError::Invalid(
                    "private view revision changed".into(),
                ));
            }
            if let Some(current) = &current {
                if current.phase != ExecutionViewPhase::Closed && current.view_id != next.view_id {
                    return Err(ExecutionError::Invalid(
                        "another private view still owns the session".into(),
                    ));
                }
                if current.needs_user_decision
                    && !next.needs_user_decision
                    && !matches!(authority, ExecutionViewAuthority::UserDecision)
                {
                    return Err(ExecutionError::Invalid(
                        "only a Host user decision can release the private view".into(),
                    ));
                }
            }
            let state = self.directory().join(format!("{session_id}.state"));
            private_directory(&state)?;
            private_directory(&self.view_directory(session_id))?;
            atomic_json(&self.view_directory(session_id).join("control.json"), next)?;
            Ok(())
        })
    }

    pub fn retain_execution_view_manifest(
        &self,
        session_id: i64,
        view_id: &str,
        manifest: &Value,
    ) -> Result<String, ExecutionError> {
        validate_id(view_id)?;
        if !self.is_durable() {
            return Err(ExecutionError::Invalid(
                "view manifests require durable storage".into(),
            ));
        }
        let bytes =
            serde_json::to_vec(manifest).map_err(|e| ExecutionError::Invalid(e.to_string()))?;
        if bytes.len() > MANIFEST_LIMIT {
            return Err(ExecutionError::Invalid(
                "view manifest exceeds its budget".into(),
            ));
        }
        let name = format!("{view_id}-{:016x}.json", xxhash_rust::xxh3::xxh3_64(&bytes));
        self.execution_transaction(control_scope(session_id), true, || {
            let state = self.directory().join(format!("{session_id}.state"));
            private_directory(&state)?;
            private_directory(&self.view_directory(session_id))?;
            let path = self.view_directory(session_id).join(&name);
            if let Ok(mut file) = open_regular(&path) {
                let mut existing = Vec::new();
                Read::by_ref(&mut file)
                    .take(MANIFEST_LIMIT as u64 + 1)
                    .read_to_end(&mut existing)?;
                if existing == bytes {
                    return Ok(name.clone());
                }
                return Err(ExecutionError::Corrupt(
                    "immutable view manifest changed".into(),
                ));
            }
            let mut file = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(path)?;
            file.write_all(&bytes)?;
            file.sync_all()?;
            #[cfg(unix)]
            fs::File::open(self.view_directory(session_id))?.sync_all()?;
            Ok(name.clone())
        })
    }

    pub fn execution_view_manifest(
        &self,
        session_id: i64,
        name: &str,
    ) -> Result<Value, ExecutionError> {
        if name.is_empty()
            || name.len() > 160
            || name.contains(['/', '\\'])
            || !name
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b'.'))
        {
            return Err(ExecutionError::Invalid(
                "invalid private view manifest name".into(),
            ));
        }
        self.execution_transaction(control_scope(session_id), false, || {
            let path = self.view_directory(session_id).join(name);
            let file = open_regular(&path)?;
            let mut bytes = Vec::new();
            file.take(MANIFEST_LIMIT as u64 + 1)
                .read_to_end(&mut bytes)?;
            if bytes.len() > MANIFEST_LIMIT {
                return Err(ExecutionError::Corrupt(
                    "view manifest exceeds its budget".into(),
                ));
            }
            serde_json::from_slice(&bytes)
                .map_err(|e| ExecutionError::Corrupt(format!("invalid view manifest: {e}")))
        })
    }

    pub(super) fn check_execution_view_deletion(&self, id: i64) -> io::Result<()> {
        match self.read_view_control_locked(id) {
            Ok(Some(control)) if control.phase != ExecutionViewPhase::Closed => Err(io::Error::other(
                "resolve or explicitly discard the Code Mode private view before deleting its session",
            )),
            Ok(_) => Ok(()),
            Err(error) => Err(io::Error::other(error)),
        }
    }
}

fn control_scope(session_id: i64) -> ExecutionScope<'static> {
    ExecutionScope {
        session_id,
        agent_id: "main",
        execution_id: "view-control",
    }
}

fn validate_id(id: &str) -> Result<(), ExecutionError> {
    if id.is_empty()
        || id.len() > 128
        || !id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
    {
        return Err(ExecutionError::Invalid(
            "invalid private view identity".into(),
        ));
    }
    Ok(())
}

fn validate_control(control: &ExecutionViewControl) -> Result<(), ExecutionError> {
    validate_id(&control.view_id)?;
    if control.recovery_refs.len() > 32
        || control
            .in_flight_execution
            .as_ref()
            .is_some_and(|id| id.len() > 128)
    {
        return Err(ExecutionError::Invalid(
            "view recovery references exceed their budget".into(),
        ));
    }
    if control.phase == ExecutionViewPhase::Closed && control.needs_user_decision {
        return Err(ExecutionError::Invalid(
            "an undecided private view cannot be closed".into(),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retained_manifest_round_trips_above_one_mebibyte() {
        let directory = tempfile::tempdir().unwrap();
        let store =
            SessionStore::open_at(directory.path(), &directory.path().join("conversations"))
                .unwrap();
        store
            .upsert_meta(crate::SessionMeta {
                id: 1,
                ..Default::default()
            })
            .unwrap();
        let manifest = serde_json::json!({
            "original": "x".repeat(1024 * 1024 + 64 * 1024),
        });
        assert!(serde_json::to_vec(&manifest).unwrap().len() > 1024 * 1024);

        let name = store
            .retain_execution_view_manifest(1, "view-1", &manifest)
            .unwrap();
        assert_eq!(store.execution_view_manifest(1, &name).unwrap(), manifest);
    }
}
