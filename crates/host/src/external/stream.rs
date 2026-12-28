//! Editor leases share the desktop instance allocator and event sequence,
//! but expose only transcript events and public meters. Approvals and
//! compaction notes stay off the desktop stream.
use crate::session::Lifecycle;
use agent_ipc::{AgentState, UiEvent};
use serde_json::{json, Value};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc, LazyLock, Mutex, OnceLock, Weak,
    },
};

type EditorKey = (String, i64);
type Sink = Arc<dyn Fn(Arc<Value>) + Send + Sync>;
static EDITORS: LazyLock<Mutex<HashMap<EditorKey, Arc<Stream>>>> = LazyLock::new(Default::default);
static CHANGES: LazyLock<Mutex<HashMap<String, Weak<Counter>>>> = LazyLock::new(Default::default);
const UPDATES: usize = 2048;

#[derive(Default)]
pub(crate) struct Counter {
    pub revision: AtomicU64,
    pub dirty: Mutex<HashSet<i64>>,
    updates: Mutex<VecDeque<(u64, i64)>>,
    pub sink: OnceLock<Sink>,
}
impl Counter {
    pub fn mark(&self, id: i64) {
        self.dirty
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(id);
        let mut updates = self.updates.lock().unwrap_or_else(|e| e.into_inner());
        let revision = self.revision.fetch_add(1, Ordering::AcqRel) + 1;
        if updates.len() == UPDATES {
            updates.pop_front();
        }
        updates.push_back((revision, id));
    }
    pub fn since(&self, cursor: u64) -> (u64, Option<HashSet<i64>>) {
        let updates = self.updates.lock().unwrap_or_else(|e| e.into_inner());
        let revision = self.revision.load(Ordering::Acquire);
        let valid = cursor <= revision
            && updates
                .front()
                .is_none_or(|(v, _)| *v <= cursor.saturating_add(1));
        (
            revision,
            valid.then(|| {
                updates
                    .iter()
                    .rev()
                    .take_while(|(v, _)| *v > cursor)
                    .map(|(_, id)| *id)
                    .collect()
            }),
        )
    }
    fn control(&self, root: &Path, id: i64) {
        self.mark(id);
        if let Some(sink) = self.sink.get() {
            sink(Arc::new(
                json!({"control":"editor","root":root,"session":id}),
            ));
        }
    }
}
pub(crate) fn change_counter(root: &Path) -> Arc<Counter> {
    let mut changes = CHANGES.lock().unwrap_or_else(|e| e.into_inner());
    changes.retain(|_, value| value.strong_count() > 0);
    let entry = changes.entry(husk_store::workspace_key(root)).or_default();
    if let Some(value) = entry.upgrade() {
        return value;
    }
    let value = Arc::new(Counter::default());
    *entry = Arc::downgrade(&value);
    value
}
pub fn editor_revision(root: &Path) -> u64 {
    change_counter(root).revision.load(Ordering::Acquire)
}

#[derive(Default)]
struct Stream {
    lifecycle: Lifecycle,
    running: AtomicBool,
}
pub fn editor_status(root: &Path, id: i64) -> Option<Value> {
    let streams = EDITORS.lock().unwrap_or_else(|e| e.into_inner());
    let stream = streams.get(&(husk_store::workspace_key(root), id))?;
    Some(
        json!({"instance":stream.lifecycle.instance(),"sequence":stream.lifecycle.sequence.load(Ordering::Acquire),
        "running":stream.running.load(Ordering::Acquire),
        "compacting":stream.lifecycle.compacting.load(Ordering::Acquire),"conflict":false}),
    )
}
pub fn editor_attached(root: &Path, id: i64) -> bool {
    EDITORS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .contains_key(&(husk_store::workspace_key(root), id))
}

pub(super) struct EditorLease {
    root: PathBuf,
    key: EditorKey,
    changes: Arc<Counter>,
    stream: Arc<Stream>,
}
impl EditorLease {
    pub fn claim(root: &Path, id: i64, changes: Arc<Counter>) -> std::io::Result<Self> {
        let key = (husk_store::workspace_key(root), id);
        let mut editors = EDITORS.lock().unwrap_or_else(|e| e.into_inner());
        let std::collections::hash_map::Entry::Vacant(entry) = editors.entry(key.clone()) else {
            return Err(std::io::Error::other("Editor session already in use"));
        };
        let stream = entry.insert(Arc::new(Stream::default())).clone();
        Ok(Self {
            root: root.into(),
            key,
            changes,
            stream,
        })
    }
}
impl Drop for EditorLease {
    fn drop(&mut self) {
        EDITORS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.key);
        self.changes.control(&self.root, self.key.1);
    }
}

pub(super) struct EditorTurn {
    root: PathBuf,
    id: i64,
    changes: Arc<Counter>,
    stream: Arc<Stream>,
    resume_after_compaction: bool,
}
impl EditorTurn {
    pub fn begin(lease: &EditorLease) -> Self {
        lease.stream.running.store(true, Ordering::Release);
        lease.changes.control(&lease.root, lease.key.1);
        Self {
            root: lease.root.clone(),
            id: lease.key.1,
            changes: lease.changes.clone(),
            stream: lease.stream.clone(),
            resume_after_compaction: false,
        }
    }
    pub fn event(&mut self, event: &UiEvent) {
        let compacting = &self.stream.lifecycle.compacting;
        let public;
        let event = match event {
            UiEvent::StateChanged(AgentState::Compacting) | UiEvent::CompactionStarted { .. } => {
                compacting.store(true, Ordering::Release);
                self.resume_after_compaction = true;
                event
            }
            UiEvent::Compacted {
                before_tokens,
                after_tokens,
                removed_messages,
                context_window,
                manual,
                ..
            } => {
                compacting.store(false, Ordering::Release);
                public = UiEvent::Compacted {
                    before_tokens: *before_tokens,
                    after_tokens: *after_tokens,
                    removed_messages: *removed_messages,
                    context_window: *context_window,
                    manual: *manual,
                    note: String::new(),
                };
                &public
            }
            // Also emitted when cancellation or a failure skipped Compacted.
            UiEvent::StateChanged(AgentState::Reasoning) if self.resume_after_compaction => {
                compacting.store(false, Ordering::Release);
                self.resume_after_compaction = false;
                event
            }
            UiEvent::UserPrompt(_)
            | UiEvent::AssistantMessage(_)
            | UiEvent::TextDelta { .. }
            | UiEvent::Usage { .. }
            | UiEvent::StreamAttempt { .. } => event,
            UiEvent::Custom { kind, .. }
                if matches!(
                    kind.as_str(),
                    "husk:session_cost"
                        | "usage.deployment"
                        | crate::checkpoint::USAGE_CACHE_WRITE
                        | crate::context_breakdown::CONTEXT_BREAKDOWN
                ) =>
            {
                event
            }
            _ => return,
        };
        let Some(sink) = self.changes.sink.get() else {
            return;
        };
        let sequence = self
            .stream
            .lifecycle
            .sequence
            .fetch_add(1, Ordering::AcqRel)
            + 1;
        sink(Arc::new(
            json!({"root":self.root,"session":self.id,"editor":true,"instance":self.stream.lifecycle.instance(),
            "sequence":sequence,"event":event}),
        ));
    }
}
impl Drop for EditorTurn {
    fn drop(&mut self) {
        self.stream
            .lifecycle
            .compacting
            .store(false, Ordering::Release);
        self.stream.running.store(false, Ordering::Release);
        self.changes.control(&self.root, self.id);
    }
}

#[test]
fn editor_compaction_exposes_progress_and_stats_but_not_the_summary() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let counter = change_counter(root);
    let frames = Arc::new(Mutex::new(Vec::new()));
    let output = frames.clone();
    let _ = counter.sink.set(Arc::new(move |frame| {
        if frame.get("event").is_some() {
            output.lock().unwrap().push(frame);
        }
    }));
    let lease = EditorLease::claim(root, 1, counter).unwrap();
    let status = || editor_status(root, 1).unwrap();
    let mut turn = EditorTurn::begin(&lease);
    let start = UiEvent::StateChanged(AgentState::Compacting);
    let resume = UiEvent::StateChanged(AgentState::Reasoning);
    turn.event(&resume);
    assert_eq!(status()["sequence"], 0);
    turn.event(&start);
    turn.event(&UiEvent::CompactionStarted { manual: false });
    assert_eq!(status()["compacting"], true);
    turn.event(&UiEvent::Compacted {
        before_tokens: 800,
        after_tokens: 200,
        removed_messages: 4,
        context_window: 1000,
        manual: false,
        note: "internal summary".into(),
    });
    assert_eq!(status()["compacting"], false);
    turn.event(&resume);
    turn.event(&UiEvent::Custom {
        kind: "private".into(),
        payload: json!("hidden"),
    });
    turn.event(&UiEvent::Usage {
        prompt_tokens: 233,
        completion_tokens: 10,
        cached_tokens: 20,
        context_window: 1000,
    });
    {
        let frames = frames.lock().unwrap();
        assert_eq!(frames.len(), 5);
        assert_eq!(frames[2]["event"]["Compacted"]["after_tokens"], 200);
        assert_eq!(frames[2]["event"]["Compacted"]["note"], "");
        assert_eq!(frames[3]["event"]["StateChanged"], "Reasoning");
        assert_eq!(frames[4]["event"]["Usage"]["prompt_tokens"], 233);
    }
    turn.event(&start);
    turn.event(&resume);
    assert_eq!(status()["compacting"], false);
    turn.event(&start);
    drop(turn);
    assert_eq!(status()["running"], false);
    assert_eq!(status()["compacting"], false);
}
