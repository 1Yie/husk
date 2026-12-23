//! Independent JSONL journals. Locks are held only for one file transaction,
//! never for an application's lifetime; unrelated sessions never share a lock.

use super::*;
use fs2::FileExt;
use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, Seek, SeekFrom, Write};

pub mod execution_views;
pub mod executions;
pub mod script_replay;

pub struct SessionDatabase {
    pub(super) root: PathBuf,
    _temporary: Option<tempfile::TempDir>,
}

impl SessionDatabase {
    pub fn open(path: &Path) -> std::io::Result<Arc<Self>> {
        std::fs::create_dir_all(path)?;
        Ok(Arc::new(Self {
            root: path.to_path_buf(),
            _temporary: None,
        }))
    }
    pub(super) fn memory() -> std::io::Result<Arc<Self>> {
        let dir = tempfile::tempdir()?;
        Ok(Arc::new(Self {
            root: dir.path().to_path_buf(),
            _temporary: Some(dir),
        }))
    }
}

pub(super) fn atomic_json(path: &Path, value: &impl Serialize) -> std::io::Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| io_err("missing parent directory"))?;
    std::fs::create_dir_all(parent)?;
    let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
    serde_json::to_writer(tmp.as_file_mut(), value)?;
    tmp.as_file().sync_all()?;
    tmp.persist(path).map_err(|e| e.error)?;
    #[cfg(unix)]
    File::open(parent)?.sync_all()?;
    Ok(())
}

/// Atomic replace without `fsync`. Only the live-turn recovery snapshot uses
/// this: losing the newest draft on a power cut is acceptable, while a process
/// crash already leaves the written pages in the kernel cache. Canonical
/// journal/index writes still go through `atomic_json`.
fn atomic_json_checkpoint(path: &Path, value: &impl Serialize) -> std::io::Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| io_err("missing parent directory"))?;
    std::fs::create_dir_all(parent)?;
    let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
    serde_json::to_writer(tmp.as_file_mut(), value)?;
    tmp.as_file_mut().flush()?;
    tmp.persist(path).map_err(|e| e.error)?;
    Ok(())
}

pub(super) fn locked<T>(path: &Path, f: impl FnOnce() -> std::io::Result<T>) -> std::io::Result<T> {
    std::fs::create_dir_all(path.parent().ok_or_else(|| io_err("missing lock parent"))?)?;
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(path)?;
    // Busy writers block briefly, with an explicit upper bound so a wedged
    // writer cannot indefinitely freeze an IPC operation.
    let start = std::time::Instant::now();
    loop {
        match file.try_lock_exclusive() {
            Ok(()) => break,
            Err(e)
                if e.kind() == std::io::ErrorKind::WouldBlock
                    && start.elapsed() < std::time::Duration::from_secs(5) =>
            {
                std::thread::sleep(std::time::Duration::from_millis(5))
            }
            Err(e) => return Err(e),
        }
    }
    let result = f();
    FileExt::unlock(&file)?;
    result
}

fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> std::io::Result<Option<T>> {
    match File::open(path) {
        Ok(file) => serde_json::from_reader(file).map(Some).map_err(io_err),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

fn remove_file_if_exists(path: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

#[derive(Clone, Serialize, Deserialize)]
struct Location {
    offset: u64,
    hash: u64,
    turn: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    summary: bool,
    /// `(call id, tool name)` for every call an assistant row issued.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    calls: Vec<(String, String)>,
    /// A tool row's tool name and the index of the assistant row that issued
    /// it — what lets a reader pick one tool's results out of a session
    /// without reading the transcript around them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    tool: Option<(String, u32)>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    subagent_notice: bool,
}

/// Index entry for `message` at `offset`, linked to the rows before it. The
/// issuing call sits in the same turn, so the backward search is short.
fn locate(message: &ChatMessage, offset: u64, before: &[Location]) -> std::io::Result<Location> {
    let calls = message
        .tool_calls
        .iter()
        .flatten()
        .map(|c| (c.id.clone(), c.name.clone()))
        .collect();
    let tool = message.tool_call_id.as_deref().and_then(|id| {
        before.iter().enumerate().rev().find_map(|(at, l)| {
            l.calls
                .iter()
                .find(|(call, _)| call == id)
                .map(|(_, name)| (name.clone(), at as u32))
        })
    });
    Ok(Location {
        offset,
        hash: message_hash(message)?,
        turn: is_turn(message),
        summary: is_summary(message),
        subagent_notice: is_subagent_notice(message),
        calls,
        tool,
    })
}
#[derive(Clone, Default, Serialize, Deserialize)]
struct JournalIndex {
    bytes: u64,
    messages: Vec<Location>,
    meta: Option<SessionMeta>,
    has_history: bool,
    deleted: bool,
    /// Which turn rule produced [`Location::turn`]. Bumped whenever that rule
    /// changes: the cached flags are the only copy of the answer, so an index
    /// built under a different rule is re-read from the journal, not trusted.
    #[serde(default)]
    turn_rule: u32,
    /// Monotonic count of committed *history* writes. Metadata-only commits do
    /// not bump it, so a live checkpoint survives a pin/queue edit. It is
    /// replayed from the journal's `Commit` records, so it survives losing the
    /// index cache, and it never decreases — which is what makes recovery
    /// snapshots ABA-safe: a snapshot can never become valid again after a
    /// later commit merely because canonical history reverted to an old value.
    #[serde(default)]
    history_generation: u64,
}

/// Rebuild caches missing the child notice flag from the journal.
const TURN_RULE: u32 = 5;

/// A running turn's newest history, stored outside the journal so frequent
/// checkpoints replace one small file instead of appending full drafts.
/// `base_generation` + `base_revision` identify the exact canonical journal
/// state it was checkpointed against; once a commit advances either, the
/// snapshot no longer matches and must be ignored.
#[derive(Clone, Serialize, Deserialize)]
struct RecoverySnapshot {
    base_revision: u64,
    #[serde(default)]
    base_generation: u64,
    history: Vec<ChatMessage>,
    /// Indices into `history` that exist only for crash recovery: the
    /// "interrupted" notice and the unknown-outcome placeholders for calls
    /// that never produced a result. `load_history` keeps them (the resumed
    /// engine needs the paired results), while `history_page` hides them so a
    /// live turn's trace does not claim it was interrupted. Sorted ascending.
    #[serde(default)]
    recovery_rows: Vec<usize>,
    meta: SessionMeta,
}

/// The cheap half of a recovery snapshot: its identity plus the meta. Listing
/// sessions needs only this, while the snapshot's `history` can be hundreds of
/// kilobytes of message bodies that no list row ever shows.
///
/// Written beside the snapshot at every checkpoint, so a missing sidecar
/// (an install that predates it, or a lost file) is rebuilt from the snapshot
/// the first time it is needed — no data surgery, ever.
#[derive(Serialize, Deserialize)]
struct RecoveryMeta {
    base_revision: u64,
    #[serde(default)]
    base_generation: u64,
    meta: SessionMeta,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Record {
    History {
        from: usize,
    },
    Message {
        message: ChatMessage,
    },
    /// Replace one already-committed message in place. The system prompt at
    /// index 0 is re-rendered every turn (memory/skills/mode), so rewriting
    /// the whole journal just because it changed made the file grow
    /// O(turns × history). The superseded record stays in the file; the index
    /// points at this one.
    Replace {
        index: usize,
        message: ChatMessage,
    },
    Metadata {
        meta: SessionMeta,
    },
    Deleted,
    Commit {
        has_history: bool,
        #[serde(default)]
        history_generation: u64,
    },
}

fn is_summary(message: &ChatMessage) -> bool {
    message.notice == Some(agent_llm_core::types::NoticeKind::CompactedMemory)
}

fn is_turn(message: &ChatMessage) -> bool {
    crate::counts_as_turn(message)
}

/// One tool result a session's visible history carries: the call's tool and
/// arguments beside the result body, plus where the result row sits in the
/// history a page is sliced from — the same coordinate `history_page` uses, so
/// a reader can point at the row it came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolRow {
    pub tool: String,
    pub args: String,
    pub content: String,
    pub is_error: bool,
    pub index: usize,
}

// Synthetic feed rows are opt-in. Ordinary tool feeds never expose notices.
const SUBAGENT_NOTICE: &str = "subagent_notice";

fn is_subagent_notice(m: &ChatMessage) -> bool {
    m.notice == Some(agent_llm_core::types::NoticeKind::Host)
        && m.content
            .as_deref()
            .is_some_and(|s| s.starts_with("[subagent ") && s.contains(" (child_id "))
}

fn notice_row(m: &ChatMessage, index: usize) -> ToolRow {
    ToolRow {
        tool: SUBAGENT_NOTICE.into(),
        args: String::new(),
        content: m.content.clone().unwrap_or_default(),
        is_error: false,
        index,
    }
}

/// [`SessionStore::tool_rows`] over a history already in memory. `visible`
/// yields the rows a page shows, in page order, and its enumeration *is* the
/// page index — a recovery snapshot hides its synthetic rows, so counting the
/// visible sequence is what keeps `index` in the caller's coordinate system.
/// Calls are collected from the whole history, since an issuer row is never
/// filtered out by anything but the page window.
fn tool_rows_in<'a>(
    history: &'a [ChatMessage],
    visible: impl Iterator<Item = &'a ChatMessage>,
    tools: &[&str],
) -> Vec<ToolRow> {
    let mut calls: HashMap<&str, (&str, &str)> = HashMap::new();
    for m in history {
        for c in m.tool_calls.iter().flatten() {
            calls.insert(c.id.as_str(), (c.name.as_str(), c.arguments.as_str()));
        }
    }
    visible
        .enumerate()
        .filter_map(|(index, m)| {
            if tools.contains(&SUBAGENT_NOTICE) && is_subagent_notice(m) {
                return Some(notice_row(m, index));
            }
            let &(name, args) = m.tool_call_id.as_deref().and_then(|id| calls.get(id))?;
            tools.contains(&name).then(|| ToolRow {
                tool: name.to_string(),
                args: args.to_string(),
                content: m.content.clone().unwrap_or_default(),
                is_error: m.is_error == Some(true),
                index,
            })
        })
        .collect()
}

/// Content hash for the journal index — the same construction as
/// `SessionStore::history_revision_of`, one message at a time.
fn message_hash(message: &ChatMessage) -> std::io::Result<u64> {
    Ok(xxhash_rust::xxh3::xxh3_64(&serde_json::to_vec(message)?))
}

/// Revision of a message sequence from its per-message hashes — the one
/// construction behind the canonical index, a draft's prefix and an anchor.
/// Zero for an empty sequence.
fn revision_of_hashes(hashes: impl IntoIterator<Item = u64>) -> u64 {
    let bytes: Vec<u8> = hashes.into_iter().flat_map(u64::to_le_bytes).collect();
    if bytes.is_empty() {
        return 0;
    }
    xxhash_rust::xxh3::xxh3_64(&bytes)
}

/// Refuses a page whose expected prefix no longer matches the history it
/// would be sliced from: the prefix must still fit and hash to `revision`.
fn check_anchor(
    expected: Option<(usize, &str)>,
    total: usize,
    prefix: impl Fn(usize) -> u64,
) -> std::io::Result<()> {
    let Some((len, revision)) = expected else {
        return Ok(());
    };
    if len > total || format!("{:016x}", prefix(len)) != revision {
        return Err(std::io::Error::other(StaleHistoryPage));
    }
    Ok(())
}
fn journal_index(journal: &Path, index: &Path) -> std::io::Result<JournalIndex> {
    journal_index_rebuilt(journal, index).map(|(index, _)| index)
}

/// [`journal_index`], plus whether committed records had to be replayed past
/// the cached index — `true` means the cache on disk is behind and worth
/// rewriting.
fn journal_index_rebuilt(journal: &Path, index: &Path) -> std::io::Result<(JournalIndex, bool)> {
    let file = match File::open(journal) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Ok((JournalIndex::default(), false))
        }
        Err(e) => return Err(e),
    };
    let length = file.metadata()?.len();
    let cached: Option<JournalIndex> = read_json(index).unwrap_or(None);
    // An index from another turn rule caches flags this rule would not set;
    // drop it and re-read the journal.
    let mut committed = cached
        .filter(|c| c.bytes <= length && c.turn_rule == TURN_RULE)
        .unwrap_or_default();
    committed.turn_rule = TURN_RULE;
    let cached_bytes = committed.bytes;
    let mut pending = committed.clone();
    let mut reader = BufReader::new(file);
    reader.seek(SeekFrom::Start(committed.bytes))?;
    let mut offset = committed.bytes;
    let mut line = Vec::new();
    loop {
        line.clear();
        let len = reader.read_until(b'\n', &mut line)?;
        if len == 0 || !line.ends_with(b"\n") {
            break;
        }
        let record: Record = serde_json::from_slice(&line)
            .map_err(|e| io_err(format!("{} at byte {offset}: {e}", journal.display())))?;
        match record {
            Record::History { from } => {
                if from > pending.messages.len() {
                    return Err(io_err("history journal has invalid sequence"));
                }
                pending.messages.truncate(from);
            }
            Record::Message { message } => {
                let location = locate(&message, offset, &pending.messages)?;
                pending.messages.push(location);
            }
            Record::Replace { index, message } => {
                if index >= pending.messages.len() {
                    return Err(io_err("replace journal has an invalid index"));
                }
                pending.messages[index] = locate(&message, offset, &pending.messages[..index])?;
            }
            Record::Metadata { meta } => pending.meta = Some(meta),
            Record::Deleted => {
                pending.deleted = true;
                pending.messages.clear();
                pending.meta = None;
            }
            Record::Commit {
                has_history,
                history_generation,
            } => {
                pending.bytes = offset + len as u64;
                pending.has_history = has_history;
                pending.history_generation = history_generation;
                committed = pending.clone();
            }
        }
        offset += len as u64;
    }
    let rebuilt = committed.bytes > cached_bytes;
    Ok((committed, rebuilt))
}

struct JournalWriter {
    file: File,
    index: JournalIndex,
    index_path: PathBuf,
    recovery_path: PathBuf,
    /// The snapshot's meta sidecar — dropped with it, so a list never reads a
    /// draft whose snapshot is gone.
    recovery_meta_path: PathBuf,
    clear_recovery: bool,
}
impl JournalWriter {
    fn record(&mut self, record: Record) -> std::io::Result<()> {
        let offset = self.file.stream_position()?;
        if let Record::Message { message } = &record {
            let location = locate(message, offset, &self.index.messages)?;
            self.index.messages.push(location);
        }
        serde_json::to_writer(&mut self.file, &record)?;
        self.file.write_all(b"\n")?;
        Ok(())
    }
    /// Point an existing index entry at a new `Replace` record.
    fn replace(&mut self, index: usize, message: &ChatMessage) -> std::io::Result<()> {
        if index >= self.index.messages.len() {
            return Err(io_err("replace index out of range"));
        }
        let offset = self.file.stream_position()?;
        self.record(Record::Replace {
            index,
            message: message.clone(),
        })?;
        self.index.messages[index] = locate(message, offset, &self.index.messages[..index])?;
        Ok(())
    }
    fn history(&mut self, history: &[ChatMessage]) -> std::io::Result<()> {
        let mut first = 0;
        while first < history.len() && first < self.index.messages.len() {
            if message_hash(&history[first])? != self.index.messages[first].hash {
                break;
            }
            first += 1;
        }
        // The leading system prompt is rebuilt every turn (memory, skills,
        // mode). Replacing that one entry and appending the turn's new tail
        // keeps the journal linear in new turns instead of appending the whole
        // history each time.
        if first == 0 && !history.is_empty() && !self.index.messages.is_empty() {
            let old_len = self.index.messages.len();
            let common = history.len().min(old_len);
            let mut tail_matches = true;
            for index in 1..common {
                if message_hash(&history[index])? != self.index.messages[index].hash {
                    tail_matches = false;
                    break;
                }
            }
            if tail_matches && history.len() >= old_len {
                self.replace(0, &history[0])?;
                for message in &history[old_len..] {
                    self.record(Record::Message {
                        message: message.clone(),
                    })?;
                }
                self.index.has_history = true;
                // Every history write advances the epoch so an earlier
                // recovery snapshot can never match again. Metadata-only
                // writes don't reach here and keep the epoch.
                self.index.history_generation = self.index.history_generation.saturating_add(1);
                return Ok(());
            }
        }
        if first != history.len() || first != self.index.messages.len() {
            self.record(Record::History { from: first })?;
            self.index.messages.truncate(first);
            for message in &history[first..] {
                self.record(Record::Message {
                    message: message.clone(),
                })?;
            }
        }
        self.index.has_history = true;
        // Any history write — even a no-op rewrite of identical content —
        // advances the epoch so an earlier recovery snapshot can never match
        // again. Metadata-only writes don't reach here and keep the epoch.
        self.index.history_generation = self.index.history_generation.saturating_add(1);
        Ok(())
    }
    fn meta(&mut self, mut meta: SessionMeta) -> std::io::Result<()> {
        // Distillation spend is the store's own bookkeeping: `add_distill_usage`
        // merges it under this same write lock from a background task, so a
        // turn-boundary upsert (which carries no value) must not erase what
        // that task just recorded.
        if meta.distill.is_none() {
            meta.distill = self.index.meta.as_ref().and_then(|m| m.distill);
        }
        self.record(Record::Metadata { meta: meta.clone() })?;
        self.index.meta = Some(meta);
        Ok(())
    }
    fn commit(mut self) -> std::io::Result<()> {
        self.record(Record::Commit {
            has_history: self.index.has_history,
            history_generation: self.index.history_generation,
        })?;
        self.file.sync_all()?;
        self.index.bytes = self.file.stream_position()?;
        atomic_json(&self.index_path, &self.index)?;
        // Recovery lives outside the journal. Once an authoritative history
        // write lands it must not outlive it; the index is written first, so a
        // crash (or a failed unlink) before this removal leaves a snapshot
        // whose base generation no longer matches canonical — reads ignore it.
        // The caller holds the session lock, so this never races another
        // writer.
        if self.clear_recovery {
            if self.index.deleted {
                remove_file_if_exists(&self.recovery_path)?;
                return remove_file_if_exists(&self.recovery_meta_path);
            }
            // The authoritative commit already succeeded. Its new generation
            // invalidates any leftover snapshot, so cleanup is best effort;
            // reporting failure here would leave the caller's CAS revision
            // behind the history that was actually committed.
            let _ = remove_file_if_exists(&self.recovery_path);
            let _ = remove_file_if_exists(&self.recovery_meta_path);
        }
        Ok(())
    }
}

impl SessionStore {
    pub fn is_durable(&self) -> bool {
        self.db._temporary.is_none()
    }
    fn directory(&self) -> PathBuf {
        self.db.root.join(&self.ws)
    }
    fn journal(&self, id: i64) -> PathBuf {
        self.directory().join(format!("{id}.jsonl"))
    }
    fn index(&self, id: i64) -> PathBuf {
        self.directory().join(format!("{id}.index.json"))
    }
    fn recovery_path(&self, id: i64) -> PathBuf {
        self.directory().join(format!("{id}.recovery.json"))
    }
    fn recovery_meta_path(&self, id: i64) -> PathBuf {
        self.directory().join(format!("{id}.recovery.meta.json"))
    }
    fn lock(&self, id: i64) -> PathBuf {
        self.directory().join(format!("{id}.lock"))
    }
    /// The sidebar's background-job record — beside the journal, so a session
    /// carries its jobs with it.
    fn bg_jobs(&self, id: i64) -> PathBuf {
        self.directory().join(format!("{id}.bg.json"))
    }
    /// The session's own linked workspaces ("本会话"), beside the journal so a
    /// restart reopens the session with the grants it had.
    fn session_links(&self, id: i64) -> PathBuf {
        self.directory().join(format!("{id}.links.json"))
    }
    /// A corrupt or torn snapshot degrades to the journal: the snapshot is a
    /// cache, the journal is the source of truth.
    fn read_recovery(&self, id: i64) -> std::io::Result<Option<RecoverySnapshot>> {
        match File::open(self.recovery_path(id)) {
            Ok(file) => match serde_json::from_reader(file) {
                Ok(snapshot) => Ok(Some(snapshot)),
                Err(_) => Ok(None),
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }
    /// The snapshot's identity and meta, without its history. `None` when the
    /// sidecar is absent or torn — the caller then reads the snapshot itself
    /// and rewrites this one.
    fn read_recovery_meta(&self, id: i64) -> Option<RecoveryMeta> {
        read_json(&self.recovery_meta_path(id)).ok().flatten()
    }
    /// Cache the meta half of a snapshot whose sidecar was missing.
    fn store_recovery_meta(&self, id: i64, snapshot: &RecoverySnapshot) {
        let _ = atomic_json_checkpoint(
            &self.recovery_meta_path(id),
            &RecoveryMeta {
                base_revision: snapshot.base_revision,
                base_generation: snapshot.base_generation,
                meta: snapshot.meta.clone(),
            },
        );
    }
    fn clear_recovery_meta(&self, id: i64) {
        let _ = remove_file_if_exists(&self.recovery_meta_path(id));
    }
    /// Revision of a canonical journal from its cached per-message hashes —
    /// the same construction as `history_revision_of`, without loading any
    /// message bodies. This is what keeps paging O(page), not O(history).
    fn index_revision(index: &JournalIndex) -> u64 {
        revision_of_hashes(index.messages.iter().map(|m| m.hash))
    }
    /// The recovery snapshot is valid only when it still describes the exact
    /// canonical journal state it was checkpointed against. Both the monotonic
    /// epoch and the content revision must match: the revision rejects an
    /// unrelated commit, the epoch rejects an ABA revert to an old canonical
    /// history.
    fn recovery_matches(snapshot: &RecoverySnapshot, index: &JournalIndex) -> bool {
        snapshot.base_generation == index.history_generation
            && snapshot.base_revision == Self::index_revision(index)
    }
    /// The effective revision: a valid draft's history, else canonical.
    fn effective_revision(snapshot: Option<&RecoverySnapshot>, index: &JournalIndex) -> u64 {
        match snapshot {
            Some(snapshot) if Self::recovery_matches(snapshot, index) => {
                Self::history_revision_of(&snapshot.history)
            }
            _ => Self::index_revision(index),
        }
    }
    /// Recovery snapshot and journal index for a lock-free read. Order is
    /// deliberate: the snapshot is read *before* the index, so a commit that
    /// lands between the two reads produces a newer index generation and the
    /// older snapshot is rejected. Reading index-then-snapshot could instead
    /// cache a snapshot that a concurrent commit already superseded.
    fn recovery_and_index(
        &self,
        id: i64,
    ) -> std::io::Result<(Option<RecoverySnapshot>, JournalIndex)> {
        let snapshot = self.read_recovery(id)?;
        let index = self.read_index(id)?;
        let snapshot = snapshot.filter(|s| Self::recovery_matches(s, &index));
        Ok((snapshot, index))
    }
    fn clear_recovery(&self, id: i64) -> std::io::Result<()> {
        let path = self.recovery_path(id);
        self.clear_recovery_meta(id);
        locked(&self.lock(id), || remove_file_if_exists(&path))
    }
    /// The index for a caller already holding the session lock — a writer,
    /// whose own commit rewrites the cache anyway.
    fn read_index_locked(&self, id: i64) -> std::io::Result<JournalIndex> {
        journal_index(&self.journal(id), &self.index(id))
    }
    fn read_index(&self, id: i64) -> std::io::Result<JournalIndex> {
        let (index, rebuilt) = journal_index_rebuilt(&self.journal(id), &self.index(id))?;
        if rebuilt {
            self.store_index(id, &index);
        }
        Ok(index)
    }
    /// Cache an index a read rebuilt from the journal. Without this an index
    /// the current rule rejects (one written before `turn_rule` existed, or a
    /// lost cache) is re-derived from the whole journal on every read — and
    /// `list()` reads every session, so the sidebar and each session open paid
    /// for every journal on disk, tens of megabytes, every time.
    ///
    /// Best effort and lock-guarded: the index is re-read under the session
    /// lock and written only if no writer committed meanwhile, so a cache
    /// write never races a journal append.
    fn store_index(&self, id: i64, rebuilt: &JournalIndex) {
        let _ = locked(&self.lock(id), || {
            let (current, still_stale) = journal_index_rebuilt(&self.journal(id), &self.index(id))?;
            if still_stale && current.bytes == rebuilt.bytes {
                atomic_json(&self.index(id), &current)?;
            }
            Ok(())
        });
    }
    /// Metadata-only transactions keep any live recovery draft; history
    /// transactions clear it after their commit (see `JournalWriter::commit`).
    fn write<T>(
        &self,
        id: i64,
        f: impl FnOnce(&mut JournalWriter) -> std::io::Result<T>,
    ) -> std::io::Result<T> {
        self.write_with(id, false, f)
    }
    fn write_with<T>(
        &self,
        id: i64,
        clear_recovery: bool,
        f: impl FnOnce(&mut JournalWriter) -> std::io::Result<T>,
    ) -> std::io::Result<T> {
        self.transaction(id, |index| {
            let mut file = OpenOptions::new()
                .create(true)
                .truncate(false)
                .read(true)
                .write(true)
                .open(self.journal(id))?;
            file.set_len(index.bytes)?;
            file.seek(SeekFrom::Start(index.bytes))?;
            let mut writer = JournalWriter {
                file,
                index,
                index_path: self.index(id),
                recovery_path: self.recovery_path(id),
                recovery_meta_path: self.recovery_meta_path(id),
                clear_recovery,
            };
            let result = f(&mut writer)?;
            writer.commit()?;
            Ok(result)
        })
    }
    fn transaction<T>(
        &self,
        id: i64,
        f: impl FnOnce(JournalIndex) -> std::io::Result<T>,
    ) -> std::io::Result<T> {
        locked(&self.lock(id), || {
            let index = self.read_index_locked(id)?;
            if index.deleted {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::NotFound,
                    "session was deleted",
                ));
            }
            f(index)
        })
    }
    pub fn open(root: &Path) -> std::io::Result<Self> {
        Self::open_with(root, try_global_db()?)
    }
    pub fn open_or_transient(root: &Path) -> std::io::Result<Self> {
        let db = {
            let mut shared = shared_db().lock().map_err(io_err)?;
            if shared.db.is_none() {
                match open_persistent_db() {
                    Ok(db) => shared.db = Some(db),
                    Err(error) => {
                        let warning = format!(
                            "会话文件暂不可用: {error}；当前会话只保存到临时目录，退出后不会保留。"
                        );
                        eprintln!("[session storage] {warning}");
                        shared.warning = Some(warning);
                        shared.db = Some(SessionDatabase::memory()?);
                    }
                }
            }
            shared.db.as_ref().unwrap().clone()
        };
        Self::open_with(root, db)
    }
    pub fn open_with(root: &Path, db: Arc<SessionDatabase>) -> std::io::Result<Self> {
        let store = Self {
            ws: workspace_key(root),
            db,
        };
        locked(&store.directory().join("workspace.lock"), || {
            let path = store.directory().join("workspace.json");
            let mut row: WorkspaceRow = read_json(&path)?.unwrap_or_default();
            if row.root.is_none() {
                row.root = Some(root.to_string_lossy().into());
                atomic_json(&path, &row)?;
            }
            Ok(())
        })?;
        Ok(store)
    }
    pub fn open_at(root: &Path, path: &Path) -> std::io::Result<Self> {
        Self::open_with(root, open_db(path)?)
    }
    pub fn open_existing(root: &Path) -> Option<Self> {
        let store = Self {
            ws: workspace_key(root),
            db: global_db()?,
        };
        store.workspace_row().ok()??;
        Some(store)
    }
    pub fn all_workspaces() -> Vec<Self> {
        global_db().map(Self::all_on).unwrap_or_default()
    }
    pub fn all_workspaces_at(path: &Path) -> Vec<Self> {
        open_db(path).map(Self::all_on).unwrap_or_default()
    }
    fn all_on(db: Arc<SessionDatabase>) -> Vec<Self> {
        std::fs::read_dir(&db.root)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| e.path().join("workspace.json").is_file())
            .map(|e| Self {
                ws: e.file_name().to_string_lossy().into(),
                db: db.clone(),
            })
            .collect()
    }
    pub fn dir_name(&self) -> Option<String> {
        Some(self.ws.clone())
    }
    pub(super) fn workspace_row(&self) -> std::io::Result<Option<WorkspaceRow>> {
        read_json(&self.directory().join("workspace.json"))
    }
    pub fn recorded_root(&self) -> Option<PathBuf> {
        self.workspace_row()
            .ok()
            .flatten()
            .and_then(|r| r.root)
            .map(PathBuf::from)
    }
    pub fn record_root(&self, root: &Path) {
        let _ = self.workspace_update(|row| {
            if row.root.is_none() {
                row.root = Some(root.to_string_lossy().into_owned());
            }
        });
    }
    pub fn recover_root_from_history(&self) -> Option<PathBuf> {
        for meta in self.list().iter().take(4) {
            for msg in self.load_history_page(meta.id, Some(2), 2).ok()?.0 {
                if let Some(rest) = msg
                    .content
                    .as_deref()
                    .and_then(|c| c.split("Workspace root: ").nth(1))
                {
                    let p = rest.split(['"', '\n']).next()?.trim();
                    if !p.is_empty() {
                        return Some(p.into());
                    }
                }
            }
        }
        None
    }
    fn state_path(&self, id: i64, name: &str) -> PathBuf {
        let name = name
            .as_bytes()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>();
        self.directory().join(format!("{id}.state")).join(name)
    }
    pub fn read_state(&self, id: i64, name: &str) -> std::io::Result<Option<Vec<u8>>> {
        if self.is_deleted(id) {
            return Ok(None);
        }
        read_json(&self.state_path(id, name))
    }
    pub fn write_state(&self, id: i64, name: &str, bytes: &[u8]) -> std::io::Result<()> {
        self.write(id, |_| atomic_json(&self.state_path(id, name), &bytes))
    }
    /// Every id with persistent state on disk — journal or recovery snapshot.
    /// A turn that has only checkpointed has no `.jsonl`, so id discovery and
    /// allocation must consult both (and dedup an id present in each).
    fn session_ids(&self) -> std::io::Result<Vec<i64>> {
        let mut ids = Vec::new();
        for entry in std::fs::read_dir(self.directory())? {
            let name = entry?.file_name();
            let Some(name) = name.to_str() else { continue };
            if let Some(id) = name
                .strip_suffix(".jsonl")
                .or_else(|| name.strip_suffix(".recovery.json"))
                .and_then(|s| s.parse::<i64>().ok())
            {
                ids.push(id);
            }
        }
        Ok(ids)
    }
    pub fn list(&self) -> Vec<SessionMeta> {
        let mut seen = std::collections::HashSet::new();
        let mut metas: Vec<_> = self
            .session_ids()
            .unwrap_or_default()
            .into_iter()
            .filter(|id| seen.insert(*id))
            .filter_map(|id| self.meta(id))
            .collect();
        // `id` breaks ties: stamps are whole seconds, and two sessions that
        // started in the same second must not trade places between reads
        // (`read_dir` order is not stable).
        metas.sort_by(|a, b| {
            b.pinned
                .cmp(&a.pinned)
                .then(b.updated_at.cmp(&a.updated_at))
                .then(b.id.cmp(&a.id))
        });
        metas
    }
    /// One session's meta, resolved exactly like its `list()` row — without
    /// scanning every session in the workspace.
    pub fn meta(&self, id: i64) -> Option<SessionMeta> {
        self.meta_checked(id).ok().flatten()
    }
    pub fn meta_checked(&self, id: i64) -> std::io::Result<Option<SessionMeta>> {
        let index = self.read_index(id)?;
        if index.deleted {
            return Ok(None);
        }
        // A live turn's draft carries the freshest meta. Read the sidecar
        // rather than the snapshot: the snapshot holds the turn's whole
        // history, and parsing it per session made every `list()` (the
        // sidebar, and each session open) cost hundreds of milliseconds.
        let Some(draft) = self.recovery_meta_for(id, &index) else {
            return Ok(index.meta);
        };
        let mut meta = draft.meta;
        if let Some(old) = &index.meta {
            preserve_canonical(&mut meta, old);
        }
        Ok(Some(meta))
    }

    /// The recovery snapshot's identity + meta, if it still describes this
    /// index. Falls back to the full snapshot when the sidecar is missing and
    /// writes it back, so an install that predates the sidecar heals itself on
    /// the first read instead of paying the parse forever.
    fn recovery_meta_for(&self, id: i64, index: &JournalIndex) -> Option<RecoveryMeta> {
        let matches = |revision: u64, generation: u64| {
            generation == index.history_generation && revision == Self::index_revision(index)
        };
        // A sidecar that still describes this index is all a list row needs.
        if let Some(meta) = self.read_recovery_meta(id) {
            if matches(meta.base_revision, meta.base_generation) {
                return Some(meta);
            }
        }
        // Missing, torn, or written against an older snapshot (a crash between
        // the two writes): read the snapshot itself and rewrite the sidecar, so
        // an install that predates it heals on the first read.
        let snapshot = self.read_recovery(id).ok().flatten()?;
        if !Self::recovery_matches(&snapshot, index) {
            return None;
        }
        self.store_recovery_meta(id, &snapshot);
        Some(RecoveryMeta {
            base_revision: snapshot.base_revision,
            base_generation: snapshot.base_generation,
            meta: snapshot.meta,
        })
    }
    pub fn set_pinned(&self, id: i64, pinned: bool) -> std::io::Result<bool> {
        self.edit_meta(id, |m| {
            // Archived sessions stay unpinned; pinning an archived row is a no-op
            // so restoring it later cannot unexpectedly promote it.
            m.pinned = pinned && !m.archived;
        })
    }
    pub fn set_pinned_global(&self, id: i64, pinned: bool) -> std::io::Result<bool> {
        self.edit_meta(id, |m| {
            m.pinned_global = pinned && !m.archived;
        })
    }
    /// Archiving also drops both pins — a pin on a hidden row means nothing,
    /// and restoring shouldn't resurrect it at the top of a list.
    pub fn set_archived(&self, id: i64, archived: bool) -> std::io::Result<bool> {
        self.edit_meta(id, |m| {
            m.archived = archived;
            if archived {
                m.pinned = false;
                m.pinned_global = false;
            }
        })
    }
    /// A blank rename permits automatic titles on subsequent turns.
    pub fn rename(&self, id: i64, title: &str) -> std::io::Result<bool> {
        let title = title.trim().to_string();
        self.edit_meta(id, |m| {
            m.renamed = !title.is_empty();
            if !title.is_empty() {
                m.title = title;
            }
        })
    }
    /// Read-modify-write one session's meta; `false` when it has none yet.
    fn edit_meta(&self, id: i64, f: impl FnOnce(&mut SessionMeta)) -> std::io::Result<bool> {
        self.write(id, |w| {
            // A live turn that has only checkpointed (no journal metadata yet)
            // still needs user edits to land: seed from its recovery meta.
            let mut meta = match w.index.meta.clone() {
                Some(meta) => meta,
                None => match self.read_recovery(id)? {
                    Some(snapshot) => snapshot.meta,
                    None => return Ok(false),
                },
            };
            f(&mut meta);
            w.meta(meta)?;
            Ok(true)
        })
    }
    pub fn last_active(&self) -> Option<i64> {
        self.workspace_row()
            .ok()
            .flatten()
            .and_then(|r| r.last_active)
    }
    fn workspace_update<T>(&self, f: impl FnOnce(&mut WorkspaceRow) -> T) -> std::io::Result<T> {
        locked(&self.directory().join("workspace.lock"), || {
            let mut row = self.workspace_row()?.unwrap_or_default();
            let value = f(&mut row);
            atomic_json(&self.directory().join("workspace.json"), &row)?;
            Ok(value)
        })
    }
    pub fn set_last_active(&self, id: i64) -> std::io::Result<()> {
        self.workspace_update(|r| r.last_active = Some(id))
    }
    pub fn clear_last_active(&self, id: i64) -> std::io::Result<()> {
        self.workspace_update(|r| {
            if r.last_active == Some(id) {
                r.last_active = None;
            }
        })
    }
    pub fn ever_used(&self) -> bool {
        self.workspace_row()
            .ok()
            .flatten()
            .is_some_and(|r| r.next_id > 0)
    }
    pub fn load_history(&self, id: i64) -> Option<Vec<ChatMessage>> {
        self.load_history_checked(id).ok().flatten()
    }

    pub fn current_revision(&self, id: i64) -> std::io::Result<u64> {
        let (snapshot, index) = self.recovery_and_index(id)?;
        Ok(Self::effective_revision(snapshot.as_ref(), &index))
    }

    pub fn load_history_checked(&self, id: i64) -> std::io::Result<Option<Vec<ChatMessage>>> {
        let (snapshot, index) = self.recovery_and_index(id)?;
        if index.deleted {
            return Ok(None);
        }
        // A valid recovery draft is the live turn's newest history; the
        // journal is only authoritative once a commit clears the snapshot.
        if let Some(snapshot) = snapshot {
            return Ok(Some(snapshot.history));
        }
        if !index.has_history {
            return Ok(None);
        }
        self.messages(id, &index.messages).map(Some)
    }

    pub fn has_history(&self, id: i64) -> std::io::Result<bool> {
        let (snapshot, index) = self.recovery_and_index(id)?;
        if index.deleted {
            return Ok(false);
        }
        if snapshot.is_some() {
            return Ok(true);
        }
        Ok(index.has_history)
    }
    fn messages(&self, id: i64, locations: &[Location]) -> std::io::Result<Vec<ChatMessage>> {
        let mut reader = BufReader::new(File::open(self.journal(id))?);
        let mut messages = Vec::with_capacity(locations.len());
        let mut line = Vec::new();
        for location in locations {
            reader.seek(SeekFrom::Start(location.offset))?;
            line.clear();
            reader.read_until(b'\n', &mut line)?;
            match serde_json::from_slice::<Record>(&line)? {
                Record::Message { message } | Record::Replace { message, .. } => {
                    messages.push(message)
                }
                _ => return Err(io_err("invalid message offset")),
            }
        }
        Ok(messages)
    }
    /// Slice the *effective* history (valid recovery draft, else the journal)
    /// and report the revision of the snapshot the slice came from, plus the
    /// prefix anchor paging continues against. Canonical reads use the cached
    /// index offsets and hashes, so the full history is never loaded just to
    /// derive a revision.
    ///
    /// `expected_anchor` is checked against the same snapshot the page is
    /// sliced from, so a caller paging a stale view gets a refresh error
    /// instead of a silently inconsistent splice.
    fn history_page(
        &self,
        id: i64,
        before: Option<usize>,
        count: usize,
        expected_anchor: Option<(usize, &str)>,
        include_summaries: bool,
        keep_calls: bool,
    ) -> std::io::Result<HistoryPageSnapshot> {
        let (snapshot, mut index) = self.recovery_and_index(id)?;
        if index.deleted {
            check_anchor(expected_anchor, 0, |_| 0)?;
            return Ok(HistoryPageSnapshot {
                revision: format!("{:016x}", 0u64),
                anchor: format!("{:016x}", 0u64),
                ..HistoryPageSnapshot::default()
            });
        }
        if let Some(snapshot) = snapshot {
            // The recovery draft carries synthetic rows (the interrupted
            // notice and unknown-outcome tool results) that only the resumed
            // engine should see. A live trace must not claim the running turn
            // was interrupted, so slice the *visible* history instead. The
            // revision still describes the full draft, matching the checkpoint
            // revision the writer validates against.
            let revision = Self::history_revision_of(&snapshot.history);
            let visible: Vec<_> = snapshot
                .history
                .iter()
                .enumerate()
                .filter(|(at, message)| {
                    snapshot.recovery_rows.binary_search(at).is_err()
                        && (include_summaries || !is_summary(message))
                })
                .map(|(_, message)| message)
                .collect();
            let total = visible.len();
            let hashes = visible
                .iter()
                .map(|message| message_hash(message))
                .collect::<std::io::Result<Vec<u64>>>()?;
            let prefix = |len: usize| revision_of_hashes(hashes[..len].iter().copied());
            check_anchor(expected_anchor, total, prefix)?;
            let end = before.unwrap_or(total).min(total);
            let mut start = end.saturating_sub(count);
            if keep_calls {
                if let Some(id) = visible[start..end]
                    .iter()
                    .take_while(|m| !is_turn(m) && m.tool_calls.is_none())
                    .find_map(|m| m.tool_call_id.as_ref())
                {
                    if let Some(issuer) = (0..start)
                        .rev()
                        .take_while(|&i| !is_turn(visible[i]))
                        .find(|&i| {
                            visible[i]
                                .tool_calls
                                .iter()
                                .flatten()
                                .any(|call| &call.id == id)
                        })
                    {
                        start = issuer;
                    }
                }
            }
            let turns = visible.iter().filter(|m| is_turn(m)).count();
            let turn_offset = visible[..start].iter().filter(|m| is_turn(m)).count();
            return Ok(HistoryPageSnapshot {
                history: visible[start..end]
                    .iter()
                    .map(|message| (*message).clone())
                    .collect(),
                total,
                turns,
                turn_offset,
                revision: format!("{revision:016x}"),
                anchor_len: end.saturating_sub(1),
                anchor: format!("{:016x}", prefix(end.saturating_sub(1))),
            });
        }
        // Inserting a summary before a mounted chat page must not shift its
        // cursor. Raw trace anchors still address the complete transcript.
        let revision = Self::index_revision(&index);
        // Tool links refer to the original index, including summaries.
        // Resolve the issuer before hiding summaries so its offset stays valid.
        let issuer_offset = if keep_calls {
            let visible: Vec<_> = index.messages.iter().filter(|m| !m.summary).collect();
            let end = before.unwrap_or(visible.len()).min(visible.len());
            visible[end.saturating_sub(count)..end]
                .iter()
                .filter_map(|m| m.tool.as_ref())
                .filter_map(|(_, at)| index.messages.get(*at as usize))
                .map(|m| m.offset)
                .min()
        } else {
            None
        };
        if !include_summaries {
            index.messages.retain(|location| !location.summary);
        }
        let total = index.messages.len();
        let prefix = |len: usize| revision_of_hashes(index.messages[..len].iter().map(|m| m.hash));
        check_anchor(expected_anchor, total, prefix)?;
        let end = before.unwrap_or(total).min(total);
        let mut start = end.saturating_sub(count);
        if let Some(offset) = issuer_offset {
            if let Some(at) = index.messages[..start]
                .iter()
                .rposition(|m| m.offset == offset)
            {
                if !index.messages[at..start].iter().any(|m| m.turn) {
                    start = at;
                }
            }
        }
        let turns = index.messages.iter().filter(|m| m.turn).count();
        let turn_offset = index.messages[..start].iter().filter(|m| m.turn).count();
        let page = if start == end {
            vec![]
        } else {
            self.messages(id, &index.messages[start..end])?
        };
        Ok(HistoryPageSnapshot {
            history: page,
            total,
            turns,
            turn_offset,
            revision: format!("{revision:016x}"),
            anchor_len: end.saturating_sub(1),
            anchor: format!("{:016x}", prefix(end.saturating_sub(1))),
        })
    }
    /// Chat pages may extend backwards to include the issuer of a tool
    /// result. Raw/history inspection keeps its exact row limit.
    pub fn display_snapshot(
        &self,
        id: i64,
        before: Option<usize>,
        count: usize,
    ) -> std::io::Result<HistoryPageSnapshot> {
        self.history_page(id, before, count, None, false, true)
    }
    pub fn display_page(
        &self,
        id: i64,
        before: Option<usize>,
        count: usize,
    ) -> std::io::Result<(Vec<ChatMessage>, usize, usize, usize)> {
        let page = self.history_page(id, before, count, None, false, true)?;
        Ok((page.history, page.total, page.turns, page.turn_offset))
    }
    pub fn load_history_page(
        &self,
        id: i64,
        before: Option<usize>,
        count: usize,
    ) -> std::io::Result<(Vec<ChatMessage>, usize, usize, usize)> {
        let page = self.history_page(id, before, count, None, false, false)?;
        Ok((page.history, page.total, page.turns, page.turn_offset))
    }

    /// Every result of a tool named in `tools`, oldest first, with the
    /// arguments of the call that produced it and its position in the visible
    /// history — failures included, flagged by `is_error`.
    ///
    /// A canonical journal answers from the index — only the matching tool rows
    /// and the assistant rows that issued them are read, so the cost follows
    /// the number of results, not the length of the session. A live turn's
    /// recovery draft is already in memory and is filtered directly.
    pub fn tool_rows(&self, id: i64, tools: &[&str]) -> std::io::Result<Vec<ToolRow>> {
        self.collect_tool_rows(id, tools, false)
    }

    fn collect_tool_rows(
        &self,
        id: i64,
        tools: &[&str],
        include_scripts: bool,
    ) -> std::io::Result<Vec<ToolRow>> {
        let (snapshot, index) = self.recovery_and_index(id)?;
        if index.deleted {
            return Ok(Vec::new());
        }
        if let Some(snapshot) = snapshot {
            // A live draft hides its recovery rows from `history_page`, so a
            // reader must not see them either — and must not count them.
            let hidden = &snapshot.recovery_rows;
            let visible = snapshot
                .history
                .iter()
                .enumerate()
                .filter(|(at, message)| hidden.binary_search(at).is_err() && !is_summary(message))
                .map(|(_, message)| message);
            let mut rows = tool_rows_in(&snapshot.history, visible.clone(), tools);
            if include_scripts {
                for (index, message) in visible.enumerate() {
                    if let Ok(Some(replay)) = self.script_replay(id, message) {
                        replay.append_rows(&mut rows, index, tools);
                    }
                }
                rows.sort_by_key(|row| row.index);
            }
            return Ok(rows);
        }
        // Issuers and results use physical offsets. The feed exposes the
        // same visible coordinate as the chat page.
        let mut nested = Vec::new();
        let wanted: Vec<_> = index
            .messages
            .iter()
            .enumerate()
            .filter(|(_, location)| !location.summary)
            .enumerate()
            .filter_map(|(visible, (at, l))| {
                if l.subagent_notice && tools.contains(&SUBAGENT_NOTICE) {
                    return Some((at, SUBAGENT_NOTICE, at, visible));
                }
                let (name, issuer) = l.tool.as_ref()?;
                if include_scripts && name == "codemode" {
                    if let Ok(Some(replay)) = self.script_replay_by_hash(id, l.hash) {
                        replay.append_rows(&mut nested, visible, tools);
                    }
                }
                tools.contains(&name.as_str()).then_some((
                    at,
                    name.as_str(),
                    *issuer as usize,
                    visible,
                ))
            })
            .collect();
        if wanted.is_empty() {
            return Ok(nested);
        }
        let mut rows: Vec<usize> = wanted
            .iter()
            .flat_map(|(at, _, by, _)| [*by, *at])
            .collect();
        rows.sort_unstable();
        rows.dedup();
        // `issuer` comes from the on-disk journal index, a cache written before
        // the journal it describes: a stale or torn one can name a row this
        // snapshot no longer has. Skip what is not there instead of panicking —
        // the row simply drops out of the feed, as it already does below when
        // its result cannot be read.
        let mut present = Vec::with_capacity(rows.len());
        let mut locations = Vec::with_capacity(rows.len());
        for i in rows {
            if let Some(location) = index.messages.get(i) {
                present.push(i);
                locations.push(location.clone());
            }
        }
        let read: HashMap<usize, ChatMessage> = present
            .into_iter()
            .zip(self.messages(id, &locations)?)
            .collect();
        let mut rows: Vec<_> = wanted
            .into_iter()
            .filter_map(|(at, name, by, visible)| {
                let result = read.get(&at)?;
                if name == SUBAGENT_NOTICE && is_subagent_notice(result) {
                    return Some(notice_row(result, visible));
                }
                let call_id = result.tool_call_id.as_deref()?;
                let args = read
                    .get(&by)?
                    .tool_calls
                    .iter()
                    .flatten()
                    .find(|c| c.id == call_id)
                    .map(|c| c.arguments.clone())
                    .unwrap_or_default();
                Some(ToolRow {
                    tool: name.to_string(),
                    args,
                    content: result.content.clone().unwrap_or_default(),
                    is_error: result.is_error == Some(true),
                    index: visible,
                })
            })
            .collect();
        if !nested.is_empty() {
            rows.extend(nested);
            rows.sort_by_key(|row| row.index);
        }
        Ok(rows)
    }
    /// Every successful result of a tool named in `tools`, oldest first:
    /// `(tool, args, content)` — the changes panel's view of [`Self::tool_rows`].
    pub fn tool_results(
        &self,
        id: i64,
        tools: &[&str],
    ) -> std::io::Result<Vec<(String, String, String)>> {
        Ok(self
            .collect_tool_rows(id, tools, true)?
            .into_iter()
            .filter(|row| !row.is_error)
            .map(|row| (row.tool, row.args, row.content))
            .collect())
    }
    /// Checked paging: `expected_anchor` is `(len, revision)` of a prefix the
    /// caller already holds. Appends leave it valid, so paging older stays
    /// possible while a turn runs; a rewrite of that prefix is refused.
    pub fn load_history_page_checked(
        &self,
        id: i64,
        before: Option<usize>,
        count: usize,
        expected_anchor: Option<(usize, &str)>,
    ) -> std::io::Result<HistoryPageSnapshot> {
        self.history_page(id, before, count, expected_anchor, true, false)
    }
    pub fn snapshot(&self, id: i64, history: &[ChatMessage]) -> std::io::Result<()> {
        self.write_with(id, true, |w| w.history(history))
    }
    pub fn upsert_meta(&self, meta: SessionMeta) -> std::io::Result<()> {
        self.write(meta.id, |w| w.meta(meta))
    }

    /// Add one distillation call's tokens to the session's side channel.
    ///
    /// Merged inside the session's write lock, so it cannot lose a concurrent
    /// turn-boundary write and cannot be lost by one.
    pub fn add_distill_usage(&self, id: i64, prompt: u32, completion: u32) -> std::io::Result<()> {
        self.write(id, |w| {
            let mut meta = w.index.meta.clone().unwrap_or_else(|| empty_meta(id));
            let usage = meta.distill.get_or_insert_with(DistillUsage::default);
            usage.calls = usage.calls.saturating_add(1);
            usage.prompt = usage.prompt.saturating_add(prompt);
            usage.completion = usage.completion.saturating_add(completion);
            w.meta(meta)
        })
    }

    /// Keep the session's background-job list for the sidebar. The jobs
    /// themselves die with the process that started them — what survives is
    /// the record of what ran and how it ended, which the 后台 view shows
    /// again after a restart. The payload is opaque here: the host owns its
    /// shape, the store only keeps it next to the journal.
    pub fn save_bg_jobs(&self, id: i64, jobs: &serde_json::Value) -> std::io::Result<()> {
        atomic_json(&self.bg_jobs(id), jobs)
    }

    /// The last saved list, or `None` when the session never ran a job.
    pub fn load_bg_jobs(&self, id: i64) -> Option<serde_json::Value> {
        let bytes = std::fs::read(self.bg_jobs(id)).ok()?;
        serde_json::from_slice(&bytes).ok()
    }

    /// Replace the session-scoped linked roots. An empty list removes the file.
    pub fn save_session_links(
        &self,
        id: i64,
        links: &[crate::LinkedRootPref],
    ) -> std::io::Result<()> {
        if links.is_empty() {
            return remove_file_if_exists(&self.session_links(id));
        }
        atomic_json(&self.session_links(id), &links)
    }

    /// Read-modify-write the session-scoped linked roots under the session
    /// lock. A bare `load` + `save` pair loses a concurrent grant: the IPC
    /// layer and a running actor's approval card both write this file, and the
    /// second writer would start from the list the first one replaced.
    pub fn update_session_links<T>(
        &self,
        id: i64,
        f: impl FnOnce(&mut Vec<crate::LinkedRootPref>) -> T,
    ) -> std::io::Result<T> {
        locked(&self.lock(id), || {
            let mut links: Vec<LinkedRootPref> =
                read_json(&self.session_links(id))?.unwrap_or_default();
            let out = f(&mut links);
            self.save_session_links(id, &links)?;
            Ok(out)
        })
    }

    /// Read both files strictly so a failed read cannot erase a stored grant.
    pub fn read_link_layers(
        &self,
        id: i64,
    ) -> std::io::Result<(Vec<LinkedRootPref>, Vec<LinkedRootPref>)> {
        let prefs: WorkspacePrefs =
            read_json(&self.directory().join("prefs.json"))?.unwrap_or_default();
        let session = read_json(&self.session_links(id))?.unwrap_or_default();
        Ok((prefs.linked_roots, session))
    }

    /// Hold the workspace lock before the session lock through both writes and recovery.
    pub fn update_link_layers<T>(
        &self,
        id: i64,
        edit: impl FnOnce(&mut Vec<LinkedRootPref>, &mut Vec<LinkedRootPref>) -> T,
    ) -> std::io::Result<T> {
        locked(&self.directory().join("prefs.lock"), || {
            locked(&self.lock(id), || {
                let path = self.directory().join("prefs.json");
                let mut prefs: WorkspacePrefs = read_json(&path)?.unwrap_or_default();
                let mut session: Vec<LinkedRootPref> =
                    read_json(&self.session_links(id))?.unwrap_or_default();
                let workspace_before = prefs.linked_roots.clone();
                let session_before = session.clone();
                let out = edit(&mut prefs.linked_roots, &mut session);
                let workspace_changed = prefs.linked_roots != workspace_before;
                if workspace_changed {
                    atomic_json(&path, &prefs)?;
                }
                if session != session_before {
                    if let Err(error) = self.save_session_links(id, &session) {
                        if workspace_changed {
                            prefs.linked_roots = workspace_before;
                            atomic_json(&path, &prefs).map_err(|rollback| {
                                io_err(format!(
                                    "session links: {error}, restoring workspace links: {rollback}"
                                ))
                            })?;
                        }
                        return Err(error);
                    }
                }
                Ok(out)
            })
        })
    }

    /// The session-scoped linked roots; a missing or unreadable file is none.
    pub fn load_session_links(&self, id: i64) -> Vec<crate::LinkedRootPref> {
        std::fs::read(self.session_links(id))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    pub fn commit_turn(
        &self,
        history: &[ChatMessage],
        mut meta: SessionMeta,
    ) -> std::io::Result<()> {
        let id = meta.id;
        self.write_with(id, true, |w| {
            if let Some(old) = &w.index.meta {
                preserve_canonical(&mut meta, old);
            }
            w.history(history)?;
            w.meta(meta)
        })
    }

    pub fn history_revision_of(history: &[ChatMessage]) -> u64 {
        if history.is_empty() {
            return 0;
        }
        let hashes: Vec<u8> = history
            .iter()
            .flat_map(|m| {
                xxhash_rust::xxh3::xxh3_64(&serde_json::to_vec(m).unwrap_or_default()).to_le_bytes()
            })
            .collect();
        xxhash_rust::xxh3::xxh3_64(&hashes)
    }

    pub fn commit_turn_checked(
        &self,
        history: &[ChatMessage],
        meta: SessionMeta,
        expected: u64,
    ) -> std::io::Result<u64> {
        self.commit_turn_checked_with_title(history, meta, expected)
            .map(|(revision, _)| revision)
    }

    /// Capture the title and history generation in the same transaction as the turn.
    pub fn commit_turn_checked_with_title(
        &self,
        history: &[ChatMessage],
        mut meta: SessionMeta,
        expected: u64,
    ) -> std::io::Result<(u64, Option<TitleSource>)> {
        let id = meta.id;
        self.write_with(id, true, |w| {
            // Lock held: read the draft and validate it against the index we
            // are about to write from. A checkpoint may have advanced the
            // effective history past the last canonical commit; validate
            // against whichever is current.
            let snapshot = self.read_recovery(id)?;
            let effective = Self::effective_revision(snapshot.as_ref(), &w.index);
            if effective != expected {
                return Err(std::io::Error::other(StaleRevision));
            }
            if let Some(old) = &w.index.meta {
                preserve_canonical(&mut meta, old);
            }
            w.history(history)?;
            let source = (!meta.renamed).then(|| TitleSource {
                id,
                title: meta.title.clone(),
                generation: w.index.history_generation,
            });
            w.meta(meta)?;
            Ok((Self::history_revision_of(history), source))
        })
    }

    /// Apply an automatic title only to the completed history it describes.
    pub fn set_generated_title(&self, source: &TitleSource, title: &str) -> std::io::Result<bool> {
        self.write(source.id, |w| {
            let Some(mut meta) = w.index.meta.clone() else {
                return Ok(false);
            };
            if meta.renamed
                || meta.title != source.title
                || meta.title == title
                || title.trim().is_empty()
                || w.index.history_generation != source.generation
                || self
                    .read_recovery(source.id)?
                    .is_some_and(|draft| Self::recovery_matches(&draft, &w.index))
            {
                return Ok(false);
            }
            meta.title = title.into();
            w.meta(meta)?;
            Ok(true)
        })
    }

    /// Persist a running turn's newest recovery point without touching the
    /// journal. The snapshot replaces the previous one atomically, so a turn
    /// that checkpoints once a second keeps the journal O(commits), not
    /// O(checkpoints). `expected` is validated against the *effective*
    /// revision — the live snapshot when it is still valid, the canonical
    /// journal otherwise — and the returned hash is the new effective one.
    pub fn checkpoint_turn_checked(
        &self,
        history: &[ChatMessage],
        meta: SessionMeta,
        expected: u64,
    ) -> std::io::Result<u64> {
        self.checkpoint_turn_checked_with_rows(history, meta, expected, &[])
    }

    /// `recovery_rows` are indices of synthetic rows that exist only for
    /// crash recovery (interrupted notice / unknown tool results). They stay
    /// in `load_history` but are hidden from `history_page`.
    pub fn checkpoint_turn_checked_with_rows(
        &self,
        history: &[ChatMessage],
        mut meta: SessionMeta,
        expected: u64,
        recovery_rows: &[usize],
    ) -> std::io::Result<u64> {
        let id = meta.id;
        let revision = Self::history_revision_of(history);
        locked(&self.lock(id), || {
            let index = self.read_index_locked(id)?;
            if index.deleted {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::NotFound,
                    "session was deleted",
                ));
            }
            let snapshot = self.read_recovery(id)?;
            let effective = Self::effective_revision(snapshot.as_ref(), &index);
            if effective != expected {
                return Err(std::io::Error::other(StaleRevision));
            }
            if let Some(old) = &index.meta {
                preserve_canonical(&mut meta, old);
            }
            // Draft writes intentionally skip fsync: a process crash keeps
            // the page cache, and a power loss only costs this recovery point
            // (the canonical journal is still synced on commit).
            let snapshot = RecoverySnapshot {
                base_revision: Self::index_revision(&index),
                base_generation: index.history_generation,
                history: history.to_vec(),
                recovery_rows: recovery_rows.to_vec(),
                meta,
            };
            atomic_json_checkpoint(&self.recovery_path(id), &snapshot)?;
            // The sidecar is what `list()` reads; write it with the snapshot so
            // the two never disagree about which snapshot is live.
            atomic_json_checkpoint(
                &self.recovery_meta_path(id),
                &RecoveryMeta {
                    base_revision: snapshot.base_revision,
                    base_generation: snapshot.base_generation,
                    meta: snapshot.meta.clone(),
                },
            )?;
            Ok(revision)
        })
    }
    pub fn update_settings(&self, meta: SessionMeta) -> std::io::Result<()> {
        self.write(meta.id, |w| {
            let mut current = w.index.meta.clone().unwrap_or_else(|| meta.clone());
            current.model = meta.model;
            current.provider = meta.provider;
            current.permission_mode = meta.permission_mode;
            current.execution_strategy = meta.execution_strategy;
            current.agent_mode = meta.agent_mode;
            current.thinking_level = meta.thinking_level;
            current.updated_at = meta.updated_at;
            w.meta(current)
        })
    }
    fn queue_lock(&self, id: i64) -> std::io::Result<File> {
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(self.directory().join(format!("{id}.queue.lock")))?;
        file.try_lock_exclusive()?;
        Ok(file)
    }

    /// Compare, append or claim against the canonical queue, never the actor's cache.
    pub fn edit_queue(&self, id: i64, edit: QueueEdit) -> std::io::Result<QueueResult> {
        self.write(id, |w| {
            let mut meta = match w.index.meta.clone() {
                Some(meta) => meta,
                None => self
                    .read_recovery(id)?
                    .map(|s| s.meta)
                    .unwrap_or_else(|| empty_meta(id)),
            };
            let mut lease = None;
            let mut conflict = false;
            let changed = match edit {
                QueueEdit::Append(text) => {
                    meta.queued_prompts.push(text);
                    true
                }
                QueueEdit::Replace {
                    expected,
                    revision,
                    items,
                } => {
                    conflict = expected != meta.queued_prompts
                        || revision.is_some_and(|r| r != meta.queue_revision);
                    if !conflict {
                        meta.queued_prompts = items;
                    }
                    !conflict
                }
                QueueEdit::Claim { history } => {
                    if meta.queue_claim.is_some() || meta.queued_prompts.is_empty() {
                        false
                    } else {
                        if Self::effective_revision(self.read_recovery(id)?.as_ref(), &w.index)
                            != history
                        {
                            return Err(std::io::Error::other(StaleRevision));
                        }
                        let claim = QueueClaim {
                            id: meta.queue_revision + 1,
                            text: meta.queued_prompts.remove(0),
                        };
                        lease = Some(QueueLease {
                            _file: self.queue_lock(id)?,
                            session: id,
                            claim: claim.clone(),
                        });
                        meta.queue_claim = Some(claim);
                        true
                    }
                }
            };
            if changed {
                meta.queue_revision += 1;
                w.meta(meta.clone())?;
            }
            Ok(QueueResult {
                items: meta.queued_prompts,
                revision: meta.queue_revision,
                conflict,
                lease,
            })
        })
    }

    pub fn interrupted_queue(&self, id: i64) -> std::io::Result<Option<QueueClaim>> {
        let Some(claim) = self.meta_checked(id)?.and_then(|m| m.queue_claim) else {
            return Ok(None);
        };
        match self.queue_lock(id) {
            Ok(_guard) => Ok(self
                .meta_checked(id)?
                .and_then(|m| m.queue_claim)
                .filter(|current| *current == claim)),
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => Ok(None),
            Err(e) => Err(e),
        }
    }

    pub fn acknowledge_interrupted(&self, id: i64, claim: u64) -> std::io::Result<()> {
        let _guard = self.queue_lock(id)?;
        self.clear_claim(id, claim)
    }

    pub fn finish_queue(&self, lease: QueueLease) -> std::io::Result<()> {
        self.clear_claim(lease.session, lease.claim.id)
    }

    fn clear_claim(&self, id: i64, claim: u64) -> std::io::Result<()> {
        self.write(id, |w| {
            let mut meta = w
                .index
                .meta
                .clone()
                .ok_or_else(|| io_err("missing session"))?;
            if meta.queue_claim.as_ref().map(|c| c.id) != Some(claim) {
                return Err(io_err("queue claim changed"));
            }
            meta.queue_claim = None;
            w.meta(meta)
        })
    }

    pub fn update_queue(&self, id: i64, items: Vec<String>) -> std::io::Result<()> {
        self.write(id, |w| {
            let mut meta = match w.index.meta.clone() {
                Some(meta) => meta,
                None => match self.read_recovery(id)? {
                    Some(snapshot) => snapshot.meta,
                    None => empty_meta(id),
                },
            };
            meta.queue_revision += 1;
            meta.queued_prompts = items;
            w.meta(meta)
        })
    }
    pub fn next_id(&self) -> std::io::Result<i64> {
        self.workspace_update(|row| {
            let max = self.session_ids()?.into_iter().max().unwrap_or(0);
            row.next_id = row
                .next_id
                .max(max)
                .max(0)
                .checked_add(1)
                .ok_or_else(|| std::io::Error::other("session id exhausted"))?;
            Ok(row.next_id)
        })?
    }
    pub fn remove(&self, id: i64) -> std::io::Result<()> {
        self.check_execution_view_deletion(id)?;
        if !self.is_deleted_checked(id)? {
            self.write_with(id, true, |w| {
                self.check_execution_view_deletion(id)?;
                w.record(Record::Deleted)?;
                w.index.deleted = true;
                w.index.messages.clear();
                w.index.meta = None;
                w.index.has_history = false;
                Ok(())
            })?;
        } else {
            // An earlier delete may have crashed after the tombstone but
            // before dropping the draft; a tombstone always invalidates a
            // snapshot, so drop it under the same lock.
            self.clear_recovery(id)?;
        }
        self.workspace_update(|r| {
            if r.last_active == Some(id) {
                r.last_active = None
            }
        })?;
        let state = self.directory().join(format!("{id}.state"));
        if state.try_exists()? {
            std::fs::remove_dir_all(state)?;
        }
        // The job record describes this session only, and ids are never
        // reused: nothing can read it again.
        remove_file_if_exists(&self.bg_jobs(id))?;
        remove_file_if_exists(&self.session_links(id))?;
        Ok(())
    }
    pub fn is_deleted(&self, id: i64) -> bool {
        self.is_deleted_checked(id).unwrap_or(true)
    }
    /// Distinguish a durable tombstone from an unreadable session index.
    pub fn is_deleted_checked(&self, id: i64) -> std::io::Result<bool> {
        self.read_index(id).map(|i| i.deleted)
    }
    pub fn delete_workspace(&self) -> std::io::Result<()> {
        for meta in self.list() {
            self.remove(meta.id)?;
        }
        let path = self.directory().join("workspace.json");
        if path.exists() {
            std::fs::remove_file(path)?;
        }
        Ok(())
    }
    pub fn try_load_prefs(&self) -> std::io::Result<WorkspacePrefs> {
        Ok(read_json(&self.directory().join("prefs.json"))?.unwrap_or_default())
    }
    pub fn load_prefs(&self) -> WorkspacePrefs {
        self.try_load_prefs().unwrap_or_default()
    }
    pub fn save_prefs(&self, prefs: &WorkspacePrefs) -> std::io::Result<()> {
        locked(&self.directory().join("prefs.lock"), || {
            atomic_json(&self.directory().join("prefs.json"), prefs)
        })
    }

    /// Read-modify-write the workspace's preference row under the workspace
    /// lock — the only correct shape for a one-field change. Every other
    /// `load_prefs` + `save_prefs` pair is a lost update waiting for a second
    /// writer: a model pick, a linked workspace and the settings pane all
    /// write this one row from different threads.
    pub fn update_prefs<T>(&self, f: impl FnOnce(&mut WorkspacePrefs) -> T) -> std::io::Result<T> {
        locked(&self.directory().join("prefs.lock"), || {
            let path = self.directory().join("prefs.json");
            let mut prefs: WorkspacePrefs = read_json(&path)?.unwrap_or_default();
            let out = f(&mut prefs);
            atomic_json(&path, &prefs)?;
            Ok(out)
        })
    }
}

/// Fields only the user sets (pins, archive, a custom title) — an actor's
/// turn-boundary write carries stale or default values for them, so the
/// stored ones win.
fn keep_user_fields(meta: &mut SessionMeta, old: &SessionMeta) {
    meta.pinned = old.pinned;
    meta.pinned_global = old.pinned_global;
    meta.archived = old.archived;
    if old.renamed {
        meta.renamed = true;
        meta.title = old.title.clone();
    }
}

/// Canonical-only facts an actor's checkpoint or turn write must not clobber:
/// user-owned flags/title, the parked queue, and the last recorded usage.
/// Applied both when a draft is written and when a valid draft is read back,
/// so edits that land mid-turn survive the next checkpoint.
fn preserve_canonical(meta: &mut SessionMeta, old: &SessionMeta) {
    keep_user_fields(meta, old);
    meta.queued_prompts = old.queued_prompts.clone();
    meta.queue_revision = old.queue_revision;
    meta.queue_claim = old.queue_claim.clone();
    if meta.usage.is_none() {
        meta.usage = old.usage.clone();
    }
}

fn empty_meta(id: i64) -> SessionMeta {
    SessionMeta {
        id,
        title: "新会话".into(),
        preview: String::new(),
        updated_at: 0,
        ..Default::default()
    }
}

pub(super) fn get<T: serde::de::DeserializeOwned>(db: &SessionDatabase, key: &str) -> Option<T> {
    try_get(db, key).ok().flatten()
}
pub(super) fn try_get<T: serde::de::DeserializeOwned>(
    db: &SessionDatabase,
    key: &str,
) -> std::io::Result<Option<T>> {
    read_json(&db.root.join("globals").join(format!("{key}.json")))
}
pub(super) fn put(db: &SessionDatabase, key: &str, value: &impl Serialize) -> std::io::Result<()> {
    locked(&db.root.join("globals").join(format!("{key}.lock")), || {
        atomic_json(&db.root.join("globals").join(format!("{key}.json")), value)
    })
}
pub(super) fn update_global<T: serde::de::DeserializeOwned + Serialize + Default>(
    db: &SessionDatabase,
    key: &str,
    f: impl FnOnce(&mut T),
) -> std::io::Result<()> {
    locked(&db.root.join("globals").join(format!("{key}.lock")), || {
        let path = db.root.join("globals").join(format!("{key}.json"));
        let mut value = read_json(&path)?.unwrap_or_default();
        f(&mut value);
        atomic_json(&path, &value)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn store() -> (tempfile::TempDir, SessionStore) {
        let dir = tempfile::tempdir().unwrap();
        let store = SessionStore::open_at(dir.path(), &dir.path().join("conversations")).unwrap();
        (dir, store)
    }

    #[test]
    fn failed_second_links_write_restores_workspace_prefs() {
        let (_dir, store) = store();
        let row = LinkedRootPref {
            path: "/project".into(),
            access: "read".into(),
        };
        store
            .update_prefs(|p| p.linked_roots.push(row.clone()))
            .unwrap();
        let session_path = store.session_links(1);
        let result = store.update_link_layers(1, |workspace, session| {
            workspace.clear();
            session.push(row.clone());
            // The target becomes unwritable after the locked read.
            std::fs::create_dir(&session_path).unwrap();
        });
        assert!(result.is_err());
        assert_eq!(store.load_prefs().linked_roots, [row]);
    }

    #[test]
    fn malformed_session_links_abort_both_writes() {
        let (_dir, store) = store();
        let row = LinkedRootPref {
            path: "/project".into(),
            access: "read".into(),
        };
        store
            .update_prefs(|p| p.linked_roots.push(row.clone()))
            .unwrap();
        std::fs::write(store.session_links(1), b"{invalid").unwrap();
        assert!(store
            .update_link_layers(1, |w, s| {
                w.clear();
                s.clear();
            })
            .is_err());
        assert_eq!(store.load_prefs().linked_roots, [row]);
    }

    #[test]
    fn updating_corrupt_session_links_preserves_the_original_file() {
        let (_dir, store) = store();
        let path = store.session_links(1);
        std::fs::write(&path, b"{invalid").unwrap();
        assert!(store
            .update_session_links(1, |links| links.clear())
            .is_err());
        assert_eq!(std::fs::read(path).unwrap(), b"{invalid");
    }

    #[test]
    fn global_read_distinguishes_missing_from_invalid_data() {
        let (_dir, store) = store();
        assert!(try_get::<serde_json::Value>(&store.db, "sample")
            .unwrap()
            .is_none());
        put(&store.db, "sample", &serde_json::json!({"enabled": false})).unwrap();
        assert_eq!(
            try_get::<serde_json::Value>(&store.db, "sample")
                .unwrap()
                .unwrap()["enabled"],
            false
        );
        std::fs::write(store.db.root.join("globals/sample.json"), b"{invalid").unwrap();
        assert!(try_get::<serde_json::Value>(&store.db, "sample").is_err());
        assert!(get::<serde_json::Value>(&store.db, "sample").is_none());
    }

    #[test]
    fn append_preserves_prior_bytes_and_reads_selected_payloads_only() {
        let (_dir, store) = store();
        let mut history: Vec<_> = (0..100)
            .flat_map(|i| {
                [
                    ChatMessage::user(format!("q{i}")),
                    ChatMessage::assistant(format!("a{i}")),
                ]
            })
            .collect();
        store.snapshot(1, &history).unwrap();
        let prefix = std::fs::read(store.journal(1)).unwrap();
        history.push(ChatMessage::user("next"));
        store.snapshot(1, &history).unwrap();
        let current = std::fs::read(store.journal(1)).unwrap();
        assert!(current.starts_with(&prefix));
        let (page, total, turns, offset) = store.load_history_page(1, None, 10).unwrap();
        assert_eq!((page.len(), total, turns, offset), (10, 201, 101, 96));
        assert_eq!(page.last().unwrap().content.as_deref(), Some("next"));
        let index = store.read_index(1).unwrap();
        let first = index.messages[0].offset;
        let mut file = OpenOptions::new()
            .write(true)
            .open(store.journal(1))
            .unwrap();
        file.seek(SeekFrom::Start(first)).unwrap();
        file.write_all(b"!invalid!").unwrap();
        assert_eq!(store.load_history_page(1, None, 10).unwrap().0.len(), 10);
        assert!(store.load_history(1).is_none());
    }

    /// An index the current rule rejects (written before `turn_rule` existed)
    /// is rebuilt once and cached. Before, the rebuild was thrown away and
    /// every `list()` re-parsed every journal in full.
    #[test]
    fn an_outdated_index_is_rebuilt_once_and_cached() {
        let (_dir, store) = store();
        store
            .snapshot(1, &[ChatMessage::user("q"), ChatMessage::assistant("a")])
            .unwrap();
        let mut old: serde_json::Value =
            serde_json::from_slice(&std::fs::read(store.index(1)).unwrap()).unwrap();
        old.as_object_mut().unwrap().remove("turn_rule");
        std::fs::write(store.index(1), serde_json::to_vec(&old).unwrap()).unwrap();

        let rebuilt = store.read_index(1).unwrap();
        let cached: JournalIndex =
            serde_json::from_slice(&std::fs::read(store.index(1)).unwrap()).unwrap();
        assert_eq!(cached.turn_rule, TURN_RULE);
        assert_eq!(cached.bytes, rebuilt.bytes);
        // The next read starts at the cached end: nothing left to replay.
        let (_, replayed) = journal_index_rebuilt(&store.journal(1), &store.index(1)).unwrap();
        assert!(!replayed);
    }

    #[test]
    fn lost_index_is_rebuilt_and_uncommitted_or_torn_tail_is_ignored() {
        let (_dir, store) = store();
        store.snapshot(1, &[ChatMessage::user("durable")]).unwrap();
        let committed = std::fs::read(store.journal(1)).unwrap();
        std::fs::remove_file(store.index(1)).unwrap();
        let mut file = OpenOptions::new()
            .append(true)
            .open(store.journal(1))
            .unwrap();
        serde_json::to_writer(&mut file, &Record::History { from: 0 }).unwrap();
        file.write_all(b"\n").unwrap();
        serde_json::to_writer(
            &mut file,
            &Record::Message {
                message: ChatMessage::user("uncommitted"),
            },
        )
        .unwrap();
        file.write_all(b"\n{\"type\":").unwrap();
        drop(file);
        assert_eq!(
            store.load_history(1).unwrap()[0].content.as_deref(),
            Some("durable")
        );
        store
            .snapshot(
                1,
                &[
                    ChatMessage::user("durable"),
                    ChatMessage::assistant("committed"),
                ],
            )
            .unwrap();
        let bytes = std::fs::read(store.journal(1)).unwrap();
        assert!(bytes.starts_with(&committed));
        assert_eq!(store.load_history(1).unwrap().len(), 2);
    }

    #[test]
    fn stale_index_replays_a_completed_transaction_after_crash() {
        let (_dir, store) = store();
        store.snapshot(1, &[ChatMessage::user("a")]).unwrap();
        let old_index = std::fs::read(store.index(1)).unwrap();
        store
            .snapshot(1, &[ChatMessage::user("a"), ChatMessage::assistant("b")])
            .unwrap();
        std::fs::write(store.index(1), old_index).unwrap();
        assert_eq!(store.load_history(1).unwrap().len(), 2);
    }

    #[test]
    fn history_rewind_and_clear_leave_only_current_view_in_index() {
        let (_dir, store) = store();
        store
            .snapshot(1, &[ChatMessage::user("a"), ChatMessage::assistant("b")])
            .unwrap();
        store
            .snapshot(1, &[ChatMessage::notice("cleared")])
            .unwrap();
        assert_eq!(store.load_history(1).unwrap().len(), 1);
        assert_eq!(
            store.load_history(1).unwrap()[0].content.as_deref(),
            Some("cleared")
        );
    }

    #[test]
    fn meta_reads_one_session_like_its_list_row() {
        let (_dir, store) = store();
        let mut meta = empty_meta(1);
        meta.runs = Some(3);
        meta.tasks = Some(2);
        store.upsert_meta(meta).unwrap();
        store.upsert_meta(empty_meta(2)).unwrap();
        store.set_pinned(1, true).unwrap();
        let one = store.meta(1).unwrap();
        assert_eq!(one.id, 1);
        assert!(one.pinned);
        assert_eq!((one.runs, one.tasks), (Some(3), Some(2)));
        assert_eq!(store.meta(2).unwrap().runs, None);
        assert!(store.meta(9).is_none());
        store.remove(2).unwrap();
        assert!(store.meta(2).is_none());
    }

    #[test]
    fn allocating_session_ids_reports_storage_and_overflow_errors() {
        let (_dir, store) = store();
        store.workspace_update(|r| r.next_id = i64::MAX).unwrap();
        assert!(store.next_id().is_err());
        let row = store.directory().join("workspace.json");
        std::fs::remove_file(&row).unwrap();
        std::fs::create_dir(&row).unwrap();
        assert!(store.next_id().is_err());
    }

    #[test]
    fn fields_updates_and_tombstones_survive_parallel_repository_handles() {
        let (dir, store) = store();
        let other = SessionStore::open_at(dir.path(), &dir.path().join("conversations")).unwrap();
        let meta = empty_meta(1);
        store.upsert_meta(meta.clone()).unwrap();
        other.set_pinned(1, true).unwrap();
        other.update_queue(1, vec!["queue".into()]).unwrap();
        store
            .commit_turn(&[ChatMessage::assistant("reply")], meta.clone())
            .unwrap();
        let current = &other.list()[0];
        assert!(current.pinned);
        assert_eq!(current.queued_prompts, ["queue"]);
        other.remove(1).unwrap();
        assert!(store.snapshot(1, &[]).is_err());
        assert!(store.update_settings(meta).is_err());
        assert!(store.write_state(1, "todo", b"late").is_err());
        assert!(store.list().is_empty());
    }

    #[test]
    fn same_and_different_sessions_support_concurrent_writes() {
        let (dir, store) = store();
        let path = dir.path().join("conversations");
        let root = dir.path().to_path_buf();
        let a = std::thread::spawn(move || {
            let store = SessionStore::open_at(&root, &path).unwrap();
            (0..40)
                .map(|_| store.next_id().unwrap())
                .collect::<Vec<_>>()
        });
        let ids: Vec<_> = (0..40).map(|_| store.next_id().unwrap()).collect();
        let mut ids = ids;
        ids.extend(a.join().unwrap());
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), 80);
        let db = store.db.clone();
        let ws = store.ws.clone();
        let other = SessionStore { db, ws };
        let a = std::thread::spawn(move || {
            for _ in 0..40 {
                other.update_queue(1, vec!["queue".into()]).unwrap();
            }
        });
        for _ in 0..40 {
            store.set_pinned(1, true).unwrap();
        }
        a.join().unwrap();
        assert_eq!(store.list()[0].queued_prompts, ["queue"]);
    }

    #[test]
    fn stale_window_cannot_overwrite_another_windows_history() {
        let (_dir, store) = store();
        let meta = empty_meta(1);
        let first = vec![ChatMessage::user("first")];
        let revision = store.commit_turn_checked(&first, meta.clone(), 0).unwrap();
        let mut second = first.clone();
        second.push(ChatMessage::assistant("new answer"));
        store
            .commit_turn_checked(&second, meta.clone(), revision)
            .unwrap();
        let error = store
            .commit_turn_checked(&[ChatMessage::user("stale window")], meta, revision)
            .unwrap_err();
        assert!(crate::is_stale_revision(&error));
        assert!(!crate::is_stale_revision(&std::io::Error::other(
            "disk full"
        )));
        assert_eq!(
            store
                .load_history(1)
                .unwrap()
                .last()
                .unwrap()
                .content
                .as_deref(),
            Some("new answer")
        );
    }

    #[test]
    fn recovery_cleanup_failure_does_not_turn_a_successful_commit_into_an_error() {
        let (_dir, store) = store();
        let initial = vec![ChatMessage::user("initial")];
        let revision = store
            .commit_turn_checked(&initial, empty_meta(1), 0)
            .unwrap();
        // A directory cannot be unlinked as a file. It models cleanup failure
        // after the authoritative journal and its index already landed.
        std::fs::create_dir(store.recovery_path(1)).unwrap();
        let final_history = vec![ChatMessage::user("completed")];
        let revision = store
            .commit_turn_checked(&final_history, empty_meta(1), revision)
            .unwrap();
        assert_eq!(store.load_history(1).unwrap(), final_history);
        let next = vec![ChatMessage::user("next turn")];
        store
            .commit_turn_checked(&next, empty_meta(1), revision)
            .unwrap();
        assert_eq!(store.load_history(1).unwrap(), next);
    }

    #[test]
    fn repeated_checkpoints_do_not_grow_the_journal_and_a_fresh_store_sees_the_latest() {
        let (dir, store) = store();
        let meta = empty_meta(1);
        let mut history = vec![ChatMessage::user("draft")];
        let mut revision = store
            .checkpoint_turn_checked(&history, meta.clone(), 0)
            .unwrap();
        assert!(!store.journal(1).exists());
        for i in 0..150 {
            history.push(ChatMessage::assistant(format!("draft {i}")));
            revision = store
                .checkpoint_turn_checked(&history, meta.clone(), revision)
                .unwrap();
        }
        // 150 checkpoints never touched the journal; only the snapshot grew.
        assert!(!store.journal(1).exists());
        assert!(store.recovery_path(1).exists());

        let other = SessionStore::open_at(dir.path(), &dir.path().join("conversations")).unwrap();
        let loaded = other.load_history(1).expect("snapshot history");
        assert_eq!(loaded.len(), history.len());
        assert_eq!(loaded.last().unwrap().content.as_deref(), Some("draft 149"));
        assert!(other.has_history(1).unwrap());
        assert!(other.list().iter().any(|m| m.id == 1));
        assert_eq!(other.next_id().unwrap(), 2);
    }

    #[test]
    fn authoritative_commit_clears_recovery_and_the_interruption_draft() {
        let (_dir, store) = store();
        let meta = empty_meta(1);
        let draft = vec![
            ChatMessage::user("q"),
            ChatMessage::notice("上次任务因会话意外中断而停止"),
        ];
        let draft_revision = store
            .checkpoint_turn_checked(&draft, meta.clone(), 0)
            .unwrap();
        assert!(store.recovery_path(1).exists());

        let committed = vec![
            ChatMessage::user("q"),
            ChatMessage::assistant("final answer"),
        ];
        store
            .commit_turn_checked(&committed, meta, draft_revision)
            .unwrap();

        assert!(!store.recovery_path(1).exists());
        let loaded = store.load_history(1).unwrap();
        assert_eq!(loaded.len(), 2);
        assert_eq!(
            loaded.last().unwrap().content.as_deref(),
            Some("final answer")
        );
        assert!(loaded.iter().all(|m| m.notice.is_none()));
    }

    #[test]
    fn a_changed_system_prompt_replaces_one_record_instead_of_rewriting_the_journal() {
        let (_dir, store) = store();
        let meta = empty_meta(1);
        let mut history = vec![ChatMessage::system("system prompt v1")];
        history.extend((0..80).map(|i| ChatMessage::user(format!("message {i}"))));
        store.commit_turn(&history, meta.clone()).unwrap();
        let before = std::fs::metadata(store.journal(1)).unwrap().len();

        let mut changed = history.clone();
        changed[0] = ChatMessage::system("system prompt v2");
        // A real turn also appends its new messages.
        changed.push(ChatMessage::assistant("new answer"));
        store.commit_turn(&changed, meta).unwrap();
        let after = std::fs::metadata(store.journal(1)).unwrap().len();
        assert!(
            after - before < 1024,
            "a system-prompt update appended {} bytes",
            after - before
        );

        let loaded = store.load_history(1).unwrap();
        assert_eq!(loaded[0].content.as_deref(), Some("system prompt v2"));
        assert_eq!(loaded.len(), changed.len());

        // The index cache is an optimization: replaying the journal from
        // scratch must apply the replacement too.
        std::fs::remove_file(store.index(1)).unwrap();
        let replayed = store.load_history(1).unwrap();
        assert_eq!(replayed[0].content.as_deref(), Some("system prompt v2"));
        assert_eq!(replayed.len(), changed.len());
    }

    #[test]
    fn child_notices_are_indexed_in_drafts_and_journals() {
        let (_dir, store) = store();
        let notice = "[subagent worker (child_id 9) finished in the background]\ndone";
        let history = vec![
            ChatMessage::user("task"),
            ChatMessage::compacted_memory("hidden"),
            ChatMessage::host_notice("unrelated"),
            ChatMessage::assistant(notice),
            ChatMessage::host_notice(notice),
        ];
        let check = || {
            assert!(store.tool_rows(1, &["delegate"]).unwrap().is_empty());
            let rows = store.tool_rows(1, &[SUBAGENT_NOTICE]).unwrap();
            assert_eq!(rows, [notice_row(&history[4], 3)]);
        };
        let draft = store
            .checkpoint_turn_checked(&history, empty_meta(1), 0)
            .unwrap();
        check();
        store
            .commit_turn_checked(&history, empty_meta(1), draft)
            .unwrap();
        check();
    }

    #[test]
    fn compaction_keeps_the_chat_page_cursor_and_tool_indices_stable() {
        let (_dir, store) = store();
        let mut ask = ChatMessage::assistant("reading");
        ask.tool_calls = Some(vec![agent_llm_core::types::ToolCall {
            id: "read".into(),
            name: "smart_read".into(),
            arguments: "{}".into(),
        }]);
        let history = vec![
            ChatMessage::system("sys"),
            ChatMessage::user("first task"),
            ChatMessage::assistant("first result"),
            ChatMessage::user("second task"),
            ask,
            ChatMessage::tool_result("read", "evidence"),
            ChatMessage::assistant("answer"),
        ];
        let revision = store
            .commit_turn_checked(&history, empty_meta(1), 0)
            .unwrap();
        let (tail, total, _, _) = store.load_history_page(1, None, 2).unwrap();
        let before = total - tail.len();
        assert_eq!(tail.len(), 2);
        let (display, _, _, _) = store.display_page(1, None, 2).unwrap();
        assert_eq!(display, history[4..]);
        let mut compacted = history.clone();
        compacted.insert(2, ChatMessage::compacted_memory("first"));
        compacted.insert(4, ChatMessage::compacted_memory("second"));
        compacted.push(ChatMessage::compaction(900, 100, 2, true));
        let check = || {
            let (older, count, turns, _) = store.load_history_page(1, Some(before), 10).unwrap();
            assert_eq!(count, total + 1);
            assert_eq!(turns, 2);
            assert_eq!([older, tail.clone()].concat(), history);
            let rows = store.tool_rows(1, &["smart_read"]).unwrap();
            assert_eq!(rows[0].index, before);
            let trace = store.load_history_page_checked(1, None, 20, None).unwrap();
            assert_eq!(trace.history, compacted);
        };
        let draft = store
            .checkpoint_turn_checked(&compacted, empty_meta(1), revision)
            .unwrap();
        check();
        store
            .commit_turn_checked(&compacted, empty_meta(1), draft)
            .unwrap();
        check();
    }

    #[test]
    fn recovery_only_rows_are_hidden_from_history_pages_but_kept_for_resume() {
        let (_dir, store) = store();
        let meta = empty_meta(1);
        let mut history = vec![ChatMessage::system("sys"), ChatMessage::user("q")];
        let hidden = history.len();
        history.push(ChatMessage::notice("interrupted"));
        let revision = store
            .checkpoint_turn_checked_with_rows(&history, meta.clone(), 0, &[hidden])
            .unwrap();

        // Recovery readers keep the synthetic row for the resumed engine.
        assert_eq!(store.load_history(1).unwrap().len(), 3);
        // Display readers hide it and page within the visible history.
        let (page, total, turns, _) = store.load_history_page(1, None, 10).unwrap();
        assert_eq!(total, 2);
        assert_eq!(turns, 1);
        assert!(page
            .iter()
            .all(|m| m.content.as_deref() != Some("interrupted")));
        let (older, _, _, _) = store.load_history_page(1, Some(1), 10).unwrap();
        assert_eq!(older.len(), 1);
        assert_eq!(older[0].content.as_deref(), Some("sys"));

        // Once the turn commits, the notice is real history and is shown.
        store.commit_turn_checked(&history, meta, revision).unwrap();
        let (page, total, _, _) = store.load_history_page(1, None, 10).unwrap();
        assert_eq!(total, 3);
        assert!(page
            .iter()
            .any(|m| m.content.as_deref() == Some("interrupted")));
    }

    #[test]
    fn competing_commit_invalidates_the_snapshot_and_rejects_a_stale_writer() {
        let (dir, store) = store();
        let other = SessionStore::open_at(dir.path(), &dir.path().join("conversations")).unwrap();
        let meta = empty_meta(1);
        let draft = vec![ChatMessage::user("q"), ChatMessage::assistant("draft")];
        let draft_revision = store
            .checkpoint_turn_checked(&draft, meta.clone(), 0)
            .unwrap();

        let committed = vec![
            ChatMessage::user("q"),
            ChatMessage::assistant("other window"),
        ];
        other
            .commit_turn_checked(&committed, meta.clone(), draft_revision)
            .unwrap();
        assert!(!store.recovery_path(1).exists());

        let error = store
            .checkpoint_turn_checked(&draft, meta, draft_revision)
            .unwrap_err();
        assert!(crate::is_stale_revision(&error));
        assert_eq!(
            store
                .load_history(1)
                .unwrap()
                .last()
                .unwrap()
                .content
                .as_deref(),
            Some("other window")
        );
    }

    #[test]
    fn generated_title_only_updates_the_original_unrenamed_turn() {
        let (_dir, store) = store();
        let first = vec![ChatMessage::user("one"), ChatMessage::assistant("reply")];
        let mut meta = empty_meta(1);
        meta.title = "one".into();
        meta.preview = "reply".into();
        meta.updated_at = 123;
        let (rev, source) = store
            .commit_turn_checked_with_title(&first, meta, 0)
            .unwrap();
        let source = source.unwrap();
        store.set_pinned(1, true).unwrap();
        assert!(store.set_generated_title(&source, "Summary").unwrap());
        let row = store.list().pop().unwrap();
        assert_eq!(row.title, "Summary");
        assert!(row.pinned && !row.renamed);
        assert_eq!((row.updated_at, row.preview.as_str()), (123, "reply"));

        let (_, source) = store
            .commit_turn_checked_with_title(&first, row.clone(), rev)
            .unwrap();
        let source = source.unwrap();
        let mut next = first;
        next.push(ChatMessage::user("two"));
        let draft = store
            .checkpoint_turn_checked(&next, row.clone(), rev)
            .unwrap();
        assert!(!store.set_generated_title(&source, "late").unwrap());
        next.push(ChatMessage::assistant("another reply"));
        let (latest, previous) = store
            .commit_turn_checked_with_title(&next, row.clone(), draft)
            .unwrap();
        assert!(!store.set_generated_title(&source, "late").unwrap());
        let (_, current) = store
            .commit_turn_checked_with_title(&next, row.clone(), latest)
            .unwrap();
        assert!(!store
            .set_generated_title(&previous.unwrap(), "same history")
            .unwrap());
        assert!(store
            .set_generated_title(&current.unwrap(), "Updated")
            .unwrap());
        let (_, pending) = store
            .commit_turn_checked_with_title(&next, store.meta(1).unwrap(), latest)
            .unwrap();
        let pending = pending.unwrap();
        store.rename(1, "Mine").unwrap();
        assert!(!store.set_generated_title(&pending, "late").unwrap());
        assert_eq!(store.meta(1).unwrap().title, "Mine");
        let (_, manual) = store
            .commit_turn_checked_with_title(&next, row, latest)
            .unwrap();
        assert!(manual.is_none());
        store.remove(1).unwrap();
        assert!(store.set_generated_title(&pending, "late").is_err());
        assert!(store.meta(1).is_none());
    }

    #[test]
    fn a_deleted_session_cannot_be_resurrected_by_a_recovery_snapshot() {
        let (dir, store) = store();
        let meta = empty_meta(1);
        let draft = vec![ChatMessage::user("q"), ChatMessage::assistant("draft")];
        let revision = store
            .checkpoint_turn_checked(&draft, meta.clone(), 0)
            .unwrap();
        assert!(store.recovery_path(1).exists());

        store.remove(1).unwrap();
        assert!(!store.recovery_path(1).exists());
        assert!(store.load_history(1).is_none());
        assert!(!store.has_history(1).unwrap());
        assert!(store.list().is_empty());
        assert!(store
            .load_history_page_checked(1, None, 10, None)
            .unwrap()
            .history
            .is_empty());
        assert!(store
            .checkpoint_turn_checked(&draft, meta, revision)
            .is_err());

        let other = SessionStore::open_at(dir.path(), &dir.path().join("conversations")).unwrap();
        assert!(other.load_history(1).is_none());
        assert!(other.list().is_empty());
    }

    #[test]
    fn recovery_only_session_is_listed_and_allocates_the_next_id() {
        let (_dir, store) = store();
        store
            .checkpoint_turn_checked(&[ChatMessage::user("draft")], empty_meta(7), 0)
            .unwrap();
        assert!(!store.journal(7).exists());
        assert!(store.recovery_path(7).exists());
        let ids: Vec<i64> = store.list().iter().map(|m| m.id).collect();
        assert_eq!(ids, vec![7]);
        assert_eq!(store.list()[0].title, "新会话");
        assert_eq!(store.load_history(7).unwrap().len(), 1);
        assert_eq!(store.next_id().unwrap(), 8);
    }

    /// A live turn's meta comes from the sidecar, and a missing one is rebuilt
    /// from the snapshot instead of forcing the whole history to be parsed on
    /// every list.
    #[test]
    fn a_missing_recovery_sidecar_is_rebuilt_from_the_snapshot() {
        let (_dir, store) = store();
        let mut live = empty_meta(1);
        live.title = "running".into();
        store
            .checkpoint_turn_checked(&[ChatMessage::user("q")], live, 0)
            .unwrap();
        assert!(store.recovery_meta_path(1).exists());
        assert_eq!(store.meta(1).unwrap().title, "running");

        // An install from before the sidecar existed.
        std::fs::remove_file(store.recovery_meta_path(1)).unwrap();
        assert_eq!(store.meta(1).unwrap().title, "running");
        assert!(store.recovery_meta_path(1).exists());
    }

    /// Same-second stamps must not leave the order to `read_dir`: the sidebar
    /// re-reads the list every poll, and an unstable tie made rows swap.
    #[test]
    fn list_breaks_same_second_ties_by_id() {
        let (_dir, store) = store();
        for id in [3, 1, 2] {
            let mut meta = empty_meta(id);
            meta.updated_at = 100;
            store.upsert_meta(meta).unwrap();
        }
        let mut newer = empty_meta(4);
        newer.updated_at = 50;
        store.upsert_meta(newer).unwrap();
        let ids: Vec<i64> = store.list().iter().map(|m| m.id).collect();
        assert_eq!(ids, vec![3, 2, 1, 4]);
    }

    #[test]
    fn checkpoint_preserves_canonical_user_fields_queue_and_usage() {
        let (_dir, store) = store();
        let mut meta = empty_meta(1);
        meta.updated_at = 10;
        store.upsert_meta(meta.clone()).unwrap();
        store.set_pinned(1, true).unwrap();
        store.set_pinned_global(1, true).unwrap();
        store.rename(1, "我的标题").unwrap();
        store.update_queue(1, vec!["queued".into()]).unwrap();
        let mut with_usage = store.list()[0].clone();
        with_usage.usage = Some(crate::SessionUsage {
            provider: Some("B".into()),
            model: Some("shared".into()),
            prompt: 5,
            completion: 6,
            context_window: 100,
            cached: 2,
            cache_write: 3,
            breakdown: Some(crate::ContextBreakdown {
                system: 7,
                tool_results: 9,
                ..Default::default()
            }),
        });
        store.upsert_meta(with_usage).unwrap();

        // The checkpoint carries a stale/default actor meta; canonical wins.
        let draft = vec![ChatMessage::user("q"), ChatMessage::assistant("draft")];
        let revision = store
            .checkpoint_turn_checked(&draft, meta.clone(), 0)
            .unwrap();
        let current = &store.list()[0];
        assert!(current.pinned && current.pinned_global);
        assert_eq!(current.title, "我的标题");
        assert_eq!(current.queued_prompts, ["queued"]);
        assert_eq!(current.usage.as_ref().map(|u| u.prompt), Some(5));
        assert_eq!(
            current.usage.as_ref().unwrap().provider.as_deref(),
            Some("B")
        );

        // The authoritative commit keeps them too.
        let committed = vec![ChatMessage::user("q"), ChatMessage::assistant("final")];
        store
            .commit_turn_checked(&committed, meta, revision)
            .unwrap();
        let current = &store.list()[0];
        assert!(current.pinned && current.pinned_global);
        assert_eq!(current.title, "我的标题");
        assert_eq!(current.queued_prompts, ["queued"]);
        assert_eq!(current.usage.as_ref().map(|u| u.prompt), Some(5));
        let breakdown = current.usage.as_ref().and_then(|u| u.breakdown).unwrap();
        assert_eq!((breakdown.system, breakdown.tool_results), (7, 9));
    }

    #[test]
    fn usage_rows_without_a_breakdown_still_load() {
        let usage: crate::SessionUsage = serde_json::from_str(
            r#"{"prompt":1,"completion":2,"context_window":3,"cached":0,"cache_write":0}"#,
        )
        .unwrap();
        assert_eq!(usage.breakdown, None);
    }

    #[test]
    fn metadata_only_writes_keep_a_live_checkpoint_valid() {
        let (_dir, store) = store();
        let draft = vec![ChatMessage::user("q"), ChatMessage::assistant("draft")];
        let revision = store
            .checkpoint_turn_checked(&draft, empty_meta(1), 0)
            .unwrap();

        store.set_pinned(1, true).unwrap();
        store.update_queue(1, vec!["q2".into()]).unwrap();

        // The metadata epoch did not move, so the draft is still effective.
        assert_eq!(store.load_history(1).unwrap(), draft);
        let current = &store.list()[0];
        assert!(current.pinned);
        assert_eq!(current.queued_prompts, ["q2"]);
        store
            .checkpoint_turn_checked(&draft, empty_meta(1), revision)
            .unwrap();
    }

    #[test]
    fn checked_paging_refuses_a_rewrite_of_the_anchored_prefix() {
        let (_dir, store) = store();
        let meta = empty_meta(1);
        let first = vec![ChatMessage::user("q"), ChatMessage::assistant("one")];
        let first_revision = store.commit_turn_checked(&first, meta.clone(), 0).unwrap();
        let page = store.load_history_page_checked(1, None, 10, None).unwrap();
        assert_eq!(page.revision, format!("{first_revision:016x}"));
        assert_eq!(page.total, 2);
        assert_eq!(page.turns, 1);
        assert_eq!(page.history.len(), 2);
        assert_eq!(page.anchor, prefix_hex(&first, 1));

        // A rewrite of the first message (same length) invalidates the anchor.
        let rewritten = vec![ChatMessage::user("other"), ChatMessage::assistant("one")];
        store
            .commit_turn_checked(&rewritten, meta, first_revision)
            .unwrap();
        let error = store
            .load_history_page_checked(1, None, 10, Some((page.anchor_len, &page.anchor)))
            .unwrap_err();
        assert!(crate::is_stale_page(&error));
    }

    /// `len` messages of `history`, hashed the way the store anchors them.
    fn prefix_hex(history: &[ChatMessage], len: usize) -> String {
        let hashes = history[..len]
            .iter()
            .map(|m| super::message_hash(m).unwrap());
        format!("{:016x}", super::revision_of_hashes(hashes))
    }

    #[test]
    fn appends_leave_the_anchored_prefix_pageable() {
        let (_dir, store) = store();
        let meta = empty_meta(1);
        let first = vec![ChatMessage::user("q1"), ChatMessage::assistant("a1")];
        let revision = store.commit_turn_checked(&first, meta.clone(), 0).unwrap();
        let page = store.load_history_page_checked(1, None, 1, None).unwrap();
        assert_eq!(page.history[0].content.as_deref(), Some("a1"));
        assert_eq!(page.anchor, prefix_hex(&first, 1));
        let anchor = Some((page.anchor_len, page.anchor.as_str()));

        // A journal commit appends a turn: the anchor still pages older.
        let mut committed = first.clone();
        committed.extend([ChatMessage::user("q2"), ChatMessage::assistant("a2")]);
        let revision = store
            .commit_turn_checked(&committed, meta.clone(), revision)
            .unwrap();
        let older = store
            .load_history_page_checked(1, Some(1), 1, anchor)
            .unwrap();
        assert_eq!(older.history[0].content.as_deref(), Some("q1"));
        assert_eq!(older.total, 4);

        // A draft checkpoint appends one more message: the anchor still holds.
        let mut draft = committed.clone();
        draft.push(ChatMessage::user("q3"));
        store
            .checkpoint_turn_checked(&draft, meta, revision)
            .unwrap();
        let older = store
            .load_history_page_checked(1, Some(2), 2, anchor)
            .unwrap();
        assert_eq!(older.history.len(), 2);
        assert_eq!(older.total, 5);
    }

    #[test]
    fn anchor_survives_a_live_draft_rewriting_its_last_message() {
        let (_dir, store) = store();
        let meta = empty_meta(1);
        let base = vec![ChatMessage::user("q"), ChatMessage::assistant("draft")];
        let base_revision = store
            .checkpoint_turn_checked(&base, meta.clone(), 0)
            .unwrap();
        let page = store.load_history_page_checked(1, None, 10, None).unwrap();
        assert_eq!(page.anchor_len, 1);
        assert_eq!(page.anchor, prefix_hex(&base, 1));

        // Streaming rewrites the draft's last message in place: same length.
        let mut streamed = base.clone();
        streamed[1].content = Some("draft, more".into());
        assert_eq!(
            serde_json::to_value(&streamed[0]).unwrap(),
            serde_json::to_value(&base[0]).unwrap(),
            "streaming must preserve the anchored prefix"
        );
        store
            .checkpoint_turn_checked(&streamed, meta, base_revision)
            .unwrap();
        let older = store
            .load_history_page_checked(1, None, 10, Some((page.anchor_len, &page.anchor)))
            .unwrap();
        assert_eq!(
            older.history.last().unwrap().content.as_deref(),
            Some("draft, more")
        );
    }

    #[test]
    fn identical_history_commit_clears_recovery_and_does_not_resurrect_metadata() {
        let (_dir, store) = store();
        let committed = vec![ChatMessage::user("q"), ChatMessage::assistant("a")];
        let revision = store
            .commit_turn_checked(&committed, empty_meta(1), 0)
            .unwrap();

        let mut stale = empty_meta(1);
        stale.title = "STALE DRAFT".into();
        let checkpoint_revision = store
            .checkpoint_turn_checked(&committed, stale, revision)
            .unwrap();
        assert_eq!(checkpoint_revision, revision);
        assert!(store.recovery_path(1).exists());
        assert_eq!(store.list()[0].title, "STALE DRAFT");

        // Identical history: the revision still matches, so only the history
        // epoch and the cleanup keep the stale draft from resurfacing.
        store
            .commit_turn_checked(&committed, empty_meta(1), revision)
            .unwrap();
        assert!(!store.recovery_path(1).exists());
        assert_eq!(store.list()[0].title, "新会话");
    }

    #[test]
    fn checkpoint_validates_against_the_effective_snapshot_revision_not_canonical() {
        let (_dir, store) = store();
        let meta = empty_meta(1);
        let base = vec![ChatMessage::user("q")];
        let base_revision = store.commit_turn_checked(&base, meta.clone(), 0).unwrap();

        let draft = vec![ChatMessage::user("q"), ChatMessage::assistant("draft")];
        let draft_revision = store
            .checkpoint_turn_checked(&draft, meta.clone(), base_revision)
            .unwrap();
        assert_ne!(draft_revision, base_revision);
        // Reusing the canonical revision (the snapshot's base) is no longer
        // the effective revision, so the same-base reuse is rejected.
        let error = store
            .checkpoint_turn_checked(&draft, meta.clone(), base_revision)
            .unwrap_err();
        assert!(crate::is_stale_revision(&error));
        // The effective revision still works and replaces the snapshot.
        store
            .checkpoint_turn_checked(&draft, meta, draft_revision)
            .unwrap();
    }

    #[test]
    fn stale_snapshot_cannot_reappear_when_canonical_history_reverts() {
        let (dir, store) = store();
        let meta = empty_meta(1);
        let original = vec![ChatMessage::user("q"), ChatMessage::assistant("original")];
        let original_revision = store
            .commit_turn_checked(&original, meta.clone(), 0)
            .unwrap();

        let draft = vec![
            ChatMessage::user("q"),
            ChatMessage::assistant("recovered draft"),
        ];
        let draft_revision = store
            .checkpoint_turn_checked(&draft, meta.clone(), original_revision)
            .unwrap();
        let stale_snapshot = std::fs::read(store.recovery_path(1)).unwrap();

        // Another window commits a different history, then reverts canonical
        // to `original` — the very revision the snapshot was based on (ABA).
        let intermediate = vec![
            ChatMessage::user("q"),
            ChatMessage::assistant("intermediate"),
        ];
        let intermediate_revision = store
            .commit_turn_checked(&intermediate, meta.clone(), draft_revision)
            .unwrap();
        assert!(!store.recovery_path(1).exists());
        store
            .commit_turn_checked(&original, meta.clone(), intermediate_revision)
            .unwrap();
        assert!(!store.recovery_path(1).exists());

        // Simulate a crash where the unlink never happened: the old snapshot
        // is back and its base revision now equals canonical again.
        std::fs::write(store.recovery_path(1), &stale_snapshot).unwrap();

        let loaded = store.load_history(1).unwrap();
        assert_eq!(loaded, original);
        let page = store.load_history_page_checked(1, None, 10, None).unwrap();
        assert_eq!(page.history, original);
        assert_eq!(page.revision, format!("{original_revision:016x}"));

        // A cold handle rebuilds the epoch from the journal and agrees.
        let other = SessionStore::open_at(dir.path(), &dir.path().join("conversations")).unwrap();
        assert_eq!(other.load_history(1).unwrap(), original);
    }

    #[test]
    fn corrupt_recovery_snapshot_falls_back_to_the_journal() {
        let (_dir, store) = store();
        let history = vec![ChatMessage::user("q"), ChatMessage::assistant("a")];
        let revision = store
            .commit_turn_checked(&history, empty_meta(1), 0)
            .unwrap();
        store
            .checkpoint_turn_checked(&history, empty_meta(1), revision)
            .unwrap();
        std::fs::write(store.recovery_path(1), b"{not json").unwrap();
        assert_eq!(store.load_history(1).unwrap(), history);
        assert!(store.has_history(1).unwrap());
    }

    #[test]
    fn archived_session_cannot_be_pinned() {
        let (_dir, store) = store();
        store.upsert_meta(empty_meta(1)).unwrap();
        assert!(store.set_archived(1, true).unwrap());
        assert!(store.set_pinned(1, true).unwrap());
        assert!(store.set_pinned_global(1, true).unwrap());
        let meta = store.meta(1).unwrap();
        assert!(meta.archived);
        assert!(!meta.pinned);
        assert!(!meta.pinned_global);
    }
}
