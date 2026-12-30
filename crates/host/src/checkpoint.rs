//! Durable recovery points for a turn that has not returned to its actor yet.
//!
//! The engine owns a mutable history for the entire turn. Its provider boundary
//! exposes each round's canonical context, while the returned stream exposes the
//! draft that has not entered that history yet. Keep both on disk; never depend
//! on Drop or a cooperative cancellation to save a running task.

use crate::context_breakdown::CONTEXT_BREAKDOWN;
use agent_kernel::channels::{UiReceiver, UiSink};
use agent_kernel::hooks::{AgentHook, HookChain};
use futures::Stream;
use husk_llm::types::{now_ms, ChatMessage, Role, StreamChunk, ToolCall, ToolCallAssembler};
use husk_llm::{BoxStream, Capabilities, LlmProvider, ModelParams};
use husk_store::{SessionMeta, SessionStore};
use std::collections::VecDeque;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::Duration;
use tokio::sync::oneshot;
use tracing::Instrument;

mod cost;
mod scripts;
mod timing;

const BARRIER: &str = "husk:checkpoint_barrier";

/// How often a streaming draft is persisted. A larger window trades a little
/// crash-recovery detail for far less serialization + page-cache churn: a
/// multi-megabyte history was being copied and rewritten four times a second.
/// Tool/approval boundaries still flush explicitly.
const CHECKPOINT_INTERVAL: Duration = Duration::from_millis(1000);
/// Retry cadence after a transient snapshot-write failure. Kept short and
/// separate from the draft cadence: a deleted/locked session must fail out
/// quickly instead of delaying shutdown by the streaming interval.
const CHECKPOINT_RETRY_DELAY: Duration = Duration::from_millis(250);
const INTERRUPTED_TURN: &str = "上次任务因会话意外中断而停止，已恢复到最后保存的进度。";
const INTERRUPTED_TOOL: &str = "会话在工具结果保存前中断，执行结果未知。继续前请检查实际状态，不要假定操作未执行，也不要直接重复有副作用的操作。";
/// UI-only extension accompanying a `Usage` event: the round's cache *write*
/// tokens, which the shared `UiEvent::Usage` shape cannot carry.
pub(crate) const USAGE_CACHE_WRITE: &str = "husk:usage_cache_write";

pub(crate) struct TurnCheckpoint {
    store: Arc<SessionStore>,
    ui: UiSink,
    state: Mutex<State>,
    /// At most one blocking writer runs; mutations coalesce into its next snapshot.
    writing: AtomicBool,
    dirty: AtomicBool,
    written: tokio::sync::Notify,
    relay: Mutex<Option<(UiReceiver, UiSink)>>,
    barriers: Mutex<std::collections::HashMap<u64, oneshot::Sender<()>>>,
    next_barrier: std::sync::atomic::AtomicU64,
    /// Provider-side cache-write counter for the current session.
    usage: Mutex<Option<Arc<husk_llm::UsageObserver>>>,
    /// Estimated composition of the latest request — relayed after the
    /// `Usage` event that request produced.
    breakdown: Arc<crate::context_breakdown::RequestObserver>,
}

struct State {
    revision: u64,
    generation: u64,
    active: Option<ActiveTurn>,
    cost_config: Option<Arc<husk_llm::AppConfig>>,
    latest_usage: Option<husk_store::SessionUsage>,
    /// Saving is given up for this turn (stale revision or repeated IO errors).
    failed: bool,
    /// Consecutive transient IO failures; the next save retries.
    failures: u8,
    /// The user has already been told about the current failure streak.
    notified: bool,
    settings: Option<LiveSettings>,
    /// Exact identities captured at the engine's before-tool boundary.
    dispatched: VecDeque<ToolCall>,
    // A device proxy requires an acknowledged write, even if a plugin
    // hook times out. Only synthetic missing results qualify.
    saved_pending: Vec<ToolCall>,
    issued_calls: std::collections::HashSet<String>,
}

/// Transient save errors tolerated before the turn stops saving.
const MAX_SAVE_FAILURES: u8 = 5;

struct LiveSettings {
    permissions: Arc<std::sync::RwLock<agent_kernel::permissions::PermissionGate>>,
    agent_mode: Arc<std::sync::RwLock<String>>,
    thinking: Arc<std::sync::RwLock<Option<String>>>,
}

struct ActiveTurn {
    editor: Option<crate::external::EditorWrite>,
    pending_compaction: bool,
    prior_compactions: usize,
    context_window: u32,
    scripts: scripts::Scripts,
    history: Vec<ChatMessage>,
    request: Vec<ChatMessage>,
    meta: SessionMeta,
}

struct RelayCleanup {
    checkpoint: std::sync::Weak<TurnCheckpoint>,
    forward: UiSink,
}

impl Drop for RelayCleanup {
    fn drop(&mut self) {
        if let Some(checkpoint) = self.checkpoint.upgrade() {
            checkpoint.ui.close();
            checkpoint
                .barriers
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clear();
        }
        self.forward.close();
    }
}

impl TurnCheckpoint {
    pub(crate) fn new(
        store: Arc<SessionStore>,
        revision: u64,
        ui: UiSink,
        events: UiReceiver,
        forward: UiSink,
    ) -> Arc<Self> {
        Arc::new(Self {
            store,
            ui,
            relay: Mutex::new(Some((events, forward))),
            barriers: Mutex::new(std::collections::HashMap::new()),
            next_barrier: std::sync::atomic::AtomicU64::new(0),
            usage: Mutex::new(None),
            breakdown: Arc::new(crate::context_breakdown::RequestObserver::default()),
            writing: AtomicBool::new(false),
            dirty: AtomicBool::new(false),
            written: tokio::sync::Notify::new(),
            state: Mutex::new(State {
                revision,
                generation: 0,
                active: None,
                cost_config: None,
                latest_usage: None,
                failed: false,
                failures: 0,
                notified: false,
                settings: None,
                dispatched: VecDeque::new(),
                saved_pending: Vec::new(),
                issued_calls: Default::default(),
            }),
        })
    }

    pub(crate) fn set_settings(
        &self,
        permissions: Arc<std::sync::RwLock<agent_kernel::permissions::PermissionGate>>,
        agent_mode: Arc<std::sync::RwLock<String>>,
        thinking: Arc<std::sync::RwLock<Option<String>>>,
    ) {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .settings = Some(LiveSettings {
            permissions,
            agent_mode,
            thinking,
        });
    }

    /// Share the provider's cache-write counter with the relay.
    pub(crate) fn set_usage_observer(&self, observer: Arc<husk_llm::UsageObserver>) {
        *self.usage.lock().unwrap_or_else(|e| e.into_inner()) = Some(observer);
    }

    /// Composition of the latest request — persisted beside its usage so a
    /// reopened session's context card keeps the split.
    pub(crate) fn last_breakdown(&self) -> Option<husk_store::ContextBreakdown> {
        self.breakdown.latest()
    }

    pub(crate) fn breakdown_observer(&self) -> Arc<crate::context_breakdown::RequestObserver> {
        self.breakdown.clone()
    }

    fn usage_cache_write(&self) -> Option<u32> {
        self.usage
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .map(|observer| observer.cache_write())
    }

    pub(crate) fn start(self: &Arc<Self>) {
        self.start_relay(None);
    }

    fn start_relay(self: &Arc<Self>, owner: Option<Arc<Self>>) {
        let relay = self.relay.lock().unwrap_or_else(|e| e.into_inner()).take();
        let Some((mut events, forward)) = relay else {
            return;
        };
        let checkpoint = Arc::downgrade(self);
        tokio::spawn(async move {
            // The editor explicitly closes its sink on drop. Keep processing
            // queued tool results even if transport teardown skips closed().
            let _owner = owner;
            let _cleanup = RelayCleanup {
                checkpoint: checkpoint.clone(),
                forward: forward.clone(),
            };
            while let Some(event) = events.recv().await {
                let mut cache_write = None;
                let mut breakdown = None;
                if let Some(checkpoint) = checkpoint.upgrade() {
                    if let agent_ipc::UiEvent::Custom { kind, payload } = &event {
                        if kind == BARRIER {
                            if let Some(id) = payload.as_u64() {
                                if let Some(done) = checkpoint
                                    .barriers
                                    .lock()
                                    .unwrap_or_else(|e| e.into_inner())
                                    .remove(&id)
                                {
                                    let _ = done.send(());
                                }
                            }
                            continue;
                        }
                    }
                    checkpoint.observe(&event);
                    // Once a tool/approval is visible, its preceding draft
                    // and any completed result must already survive a crash.
                    // Await the blocking worker here without blocking Tokio;
                    // token deltas still flow without a disk wait.
                    if matches!(
                        &event,
                        agent_ipc::UiEvent::ApprovalRequested { .. }
                            | agent_ipc::UiEvent::ToolCallStarted {
                                parent: None,
                                child_id: None,
                                ..
                            }
                            | agent_ipc::UiEvent::ToolCallFinished {
                                parent: None,
                                child_id: None,
                                ..
                            }
                    ) {
                        checkpoint.flush().await;
                    }
                    if matches!(&event, agent_ipc::UiEvent::Usage { .. }) {
                        cache_write = checkpoint.usage_cache_write();
                        breakdown = checkpoint.breakdown.live_payload();
                    }
                }
                let _ = forward.send(event);
                // The shared Usage shape has no cache-write slot; the UI gets
                // it as a product event immediately after the Usage it belongs
                // to. Persistence reads the same observer at turn end.
                if let Some(tokens) = cache_write {
                    let _ = forward.send(agent_ipc::UiEvent::Custom {
                        kind: USAGE_CACHE_WRITE.into(),
                        payload: tokens.into(),
                    });
                }
                // Same pattern for the request's estimated composition.
                if let Some(breakdown) = breakdown {
                    let _ = forward.send(agent_ipc::UiEvent::Custom {
                        kind: CONTEXT_BREAKDOWN.into(),
                        payload: breakdown,
                    });
                }
            }
        });
    }

    pub(crate) async fn drain(self: &Arc<Self>) {
        // Keep this invariant at the wait site as well as the actor entry
        // points: an unstarted relay must never leave a barrier waiting.
        self.start();
        let id = self
            .next_barrier
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let (done, ready) = oneshot::channel();
        self.barriers
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(id, done);
        if self
            .ui
            .send(agent_ipc::UiEvent::Custom {
                kind: BARRIER.into(),
                payload: id.into(),
            })
            .is_err()
        {
            self.barriers
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&id);
            return;
        }
        let _ = ready.await;
        self.flush().await;
    }

    /// Wait only at provider/turn boundaries, never while polling its stream.
    async fn flush(&self) {
        loop {
            let done = self.written.notified();
            tokio::pin!(done);
            done.as_mut().enable();
            if !self.writing.load(Ordering::Acquire) && !self.dirty.load(Ordering::Acquire) {
                return;
            }
            done.await;
        }
    }

    /// A drained writer can have given up. Do not continue a turn from
    /// tool results that recovery could not save. A later turn resets the
    /// failure streak in begin(); independent work has no active turn.
    pub(crate) async fn require_saved(&self) -> Result<(), &'static str> {
        self.flush().await;
        let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.active.is_some() && (state.failed || state.failures != 0) {
            return Err("会话进度保存失败，已停止后续操作。请检查磁盘空间和写入权限。");
        }
        Ok(())
    }

    fn observe(self: &Arc<Self>, event: &agent_ipc::UiEvent) {
        if let agent_ipc::UiEvent::Compacted { after_tokens, .. } = event {
            self.record_compaction(*after_tokens);
            return;
        }
        if !matches!(
            event,
            agent_ipc::UiEvent::ToolCallQueued { .. }
                | agent_ipc::UiEvent::ToolCallStarted { .. }
                | agent_ipc::UiEvent::ToolCallFinished { .. }
        ) {
            return;
        }
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(active) = &mut state.active {
            active.scripts.observe(event);
        }
        let agent_ipc::UiEvent::ToolCallFinished {
            call_id,
            name,
            ok,
            content,
            parent: None,
            child_id: None,
            ..
        } = event
        else {
            return;
        };
        // Script containers bypass the registry. Their nested calls have their
        // own hooks, but only the projected outer result belongs in history.
        if name == agent_kernel::code_mode::SCRIPT_TOOL_NAME {
            if let Some(call) = state
                .active
                .as_ref()
                .and_then(|active| {
                    active
                        .history
                        .iter()
                        .rev()
                        .flat_map(|m| m.tool_calls.iter().flatten())
                        .find(|c| c.id == *call_id && c.name == *name)
                })
                .cloned()
            {
                state.dispatched.push_back(call);
            }
        }
        // A queued call can finish without owning a dispatch record.
        let Some(index) = state.dispatched.iter().position(|call| call.id == *call_id) else {
            tracing::debug!(tool = %name, call_id = %call_id, "tool result has no recorded dispatch; checkpoint skipped it");
            return;
        };
        let call = state
            .dispatched
            .remove(index)
            .expect("index came from the locked dispatch queue");
        let Some(active) = &mut state.active else {
            return;
        };
        if active
            .history
            .iter()
            .any(|m| m.tool_call_id.as_deref() == Some(call.id.as_str()))
        {
            return;
        }
        if !active
            .history
            .iter()
            .flat_map(|m| m.tool_calls.iter().flatten())
            .any(|c| c.id == call.id)
        {
            return;
        }
        let mut output = ChatMessage::tool_result(call.id, content.clone());
        output.is_error = Some(!ok);
        active.history.push(output);
        self.save(state);
    }

    pub(crate) fn revision(&self) -> u64 {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .revision
    }

    pub(crate) fn set_revision(&self, revision: u64) {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .revision = revision;
    }

    pub(crate) fn begin(
        self: &Arc<Self>,
        history: &[ChatMessage],
        input: &str,
        meta: SessionMeta,
        prior_compactions: usize,
        context_window: u32,
    ) {
        self.begin_turn(
            history,
            input,
            meta,
            prior_compactions,
            context_window,
            None,
        );
    }

    pub(crate) fn begin_editor(
        self: &Arc<Self>,
        history: &[ChatMessage],
        input: &str,
        meta: SessionMeta,
        context_window: u32,
        write: crate::external::EditorWrite,
    ) {
        self.start_relay(Some(self.clone()));
        let prior = history
            .iter()
            .filter(|m| m.notice == Some(husk_llm::types::NoticeKind::Compacted))
            .count();
        self.begin_turn(history, input, meta, prior, context_window, Some(write));
    }

    fn begin_turn(
        self: &Arc<Self>,
        history: &[ChatMessage],
        input: &str,
        meta: SessionMeta,
        prior_compactions: usize,
        context_window: u32,
        editor: Option<crate::external::EditorWrite>,
    ) {
        let mut meta = meta;
        if meta.usage.is_none() && meta.runs.unwrap_or_default() > 0 {
            // Older editor sessions can have replies but no metering at all.
            meta.usage = Some(husk_store::SessionUsage {
                session_cost: Some(husk_store::SessionCost {
                    total: None,
                    partial: true,
                }),
                ..Default::default()
            });
        }
        let mut history = history.to_vec();
        history.push(ChatMessage::user(input));
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.failed = false;
        state.failures = 0;
        state.notified = false;
        state.dispatched.clear();
        state.saved_pending.clear();
        state.issued_calls.clear();
        state.latest_usage = None;
        state.generation += 1;
        state.active = Some(ActiveTurn {
            editor,
            pending_compaction: false,
            prior_compactions,
            context_window,
            scripts: scripts::Scripts::default(),
            request: Vec::new(),
            history,
            meta,
        });
        self.save(state);
    }

    // ToolCallFinished carries text only. The canonical transcript owns image references.
    fn publish_tool_images(&self, history: &[ChatMessage], previous: &[ChatMessage]) {
        let Some(last) = history
            .iter()
            .rposition(|m| matches!(m.role, Role::Assistant | Role::User))
        else {
            return;
        };
        let Some(calls) = history[last].tool_calls.as_ref() else {
            return;
        };
        for (index, row) in history.iter().enumerate().skip(last + 1) {
            if row.role != Role::Tool || row.images.is_empty() {
                continue;
            }
            let Some(call) = calls
                .iter()
                .find(|c| Some(&c.id) == row.tool_call_id.as_ref())
            else {
                continue;
            };
            if previous.get(index) == Some(row) {
                continue;
            }
            let _ = self.ui.send(agent_ipc::UiEvent::Custom {
                kind: "tool.images".into(),
                payload: serde_json::json!({
                    "call_id": call.id, "name": call.name, "images": row.images
                }),
            });
        }
    }

    pub(crate) async fn end(self: &Arc<Self>, history: &[ChatMessage]) {
        // The engine can stop between Compacted and the next provider entry.
        // No tool can have been dispatched in that gap. Checkpoint the exact
        // boundary now, without ever replacing a later partial stream draft.
        let pending = self
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .active
            .as_ref()
            .is_some_and(|active| active.pending_compaction);
        if pending {
            self.record_canonical(history);
            self.flush().await;
        }

        let active = self
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .active
            .take();
        if let Some(mut active) = active {
            self.publish_tool_images(history, &active.request);
            let writes = active.scripts.pending(history);
            if !writes.is_empty() {
                let store = self.store.clone();
                let id = active.meta.id;
                let editor = active.editor;
                if let Err(error) = tokio::task::spawn_blocking(move || {
                    let _editor = editor;
                    scripts::save(&store, id, writes)
                })
                .await
                {
                    tracing::warn!(%error, "Code Mode replay writer stopped");
                }
            }
        }
    }

    /// Keep the plugin chain shared for reloads, but make the recovery hook
    /// private to this engine so another session cannot consume its call ids.
    pub(crate) fn hooks(self: &Arc<Self>, shared: HookChain) -> HookChain {
        HookChain::layered(
            vec![Arc::new(RecoveryHook {
                checkpoint: Arc::downgrade(self),
            })],
            &shared,
        )
    }

    pub(crate) async fn durable(self: &Arc<Self>) -> bool {
        self.drain().await;
        let (id, revision) = {
            let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            let Some(active) = state.active.as_ref() else {
                return false;
            };
            if state.failed || state.failures != 0 {
                return false;
            }
            (active.meta.id, state.revision)
        };
        // A dropped await does not cancel the blocking fsync or its file lock.
        let checkpoint = self.clone();
        tokio::task::spawn_blocking(move || checkpoint.store.sync_checkpoint(id, revision))
            .await
            .is_ok_and(|r| r.is_ok())
    }

    pub(crate) async fn reserve_call(
        self: &Arc<Self>,
        name: &str,
        args: &serde_json::Value,
    ) -> bool {
        if !self.durable().await {
            return false;
        }
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.failed || state.active.is_none() || state.failures != 0 {
            return false;
        }
        let Some(call) = state.dispatched.iter().find(|call| {
            call.name == name
                && !state.issued_calls.contains(&call.id)
                && state.saved_pending.contains(call)
                && serde_json::from_str::<serde_json::Value>(&call.arguments)
                    .as_ref()
                    .ok()
                    == Some(args)
        }) else {
            return false;
        };
        let id = call.id.clone();
        state.issued_calls.insert(id)
    }

    fn dispatch(&self, call: &ToolCall) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let known = state.active.as_ref().is_some_and(|active| {
            active
                .history
                .iter()
                .flat_map(|m| m.tool_calls.iter().flatten())
                .any(|c| c.id == call.id)
        });
        if known {
            state.dispatched.push_back(call.clone());
        }
    }

    /// Standalone checkpoints have no wire transform: observe actual input.
    /// Session assembly uses `wrap_recovery` with the observer further inward.
    #[allow(dead_code)] // Retain the standalone entry point, covered by checkpoint tests.
    pub(crate) fn wrap(self: &Arc<Self>, provider: Arc<dyn LlmProvider>) -> Arc<dyn LlmProvider> {
        self.wrap_recovery(self.breakdown.wrap(provider))
    }

    /// Foreground assembly installs the shared observer further inward, after
    /// live state/fitting. Recovery must continue to see the real history here.
    pub(crate) fn wrap_recovery(
        self: &Arc<Self>,
        provider: Arc<dyn LlmProvider>,
    ) -> Arc<dyn LlmProvider> {
        self.wrap_recovery_as(provider, None)
    }

    pub(crate) fn wrap_recovery_as(
        self: &Arc<Self>,
        provider: Arc<dyn LlmProvider>,
        provider_key: Option<String>,
    ) -> Arc<dyn LlmProvider> {
        Arc::new(CheckpointProvider {
            provider,
            provider_key,
            purpose: Purpose::Foreground,
            checkpoint: self.clone(),
        })
    }

    /// The router checkpoints canonical history before projecting it for
    /// each deployment. Meter that wire request without saving its projection.
    pub(crate) fn wrap_routed(
        self: &Arc<Self>,
        provider: Arc<dyn LlmProvider>,
        provider_key: String,
        window: u32,
    ) -> Arc<dyn LlmProvider> {
        Arc::new(CheckpointProvider {
            provider,
            provider_key: Some(provider_key),
            purpose: Purpose::Routed(window),
            checkpoint: self.clone(),
        })
    }

    pub(crate) fn wrap_compaction(
        self: &Arc<Self>,
        provider: Arc<dyn LlmProvider>,
        provider_key: String,
        observer: Arc<husk_llm::UsageObserver>,
    ) -> Arc<dyn LlmProvider> {
        Arc::new(CheckpointProvider {
            provider,
            provider_key: Some(provider_key),
            purpose: Purpose::Summary(observer),
            checkpoint: self.clone(),
        })
    }

    fn generation(&self) -> u64 {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .generation
    }

    pub(crate) fn record_canonical(self: &Arc<Self>, messages: &[ChatMessage]) {
        self.request(messages, true);
    }

    pub(crate) async fn before_routed_tools(self: &Arc<Self>, messages: &[ChatMessage]) {
        self.drain().await;
        self.record_canonical(messages);
        self.flush().await;
    }

    fn request(self: &Arc<Self>, messages: &[ChatMessage], native_tools: bool) -> Option<u64> {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let state_ref = &mut *state;
        let active = state_ref.active.as_mut()?;
        // The kernel preserves the complete system message across rounds and
        // compaction. A different system context is a different request; never
        // recognize it by a shared first line or a prompt-text prefix.
        if messages.first() != active.history.first() {
            return None;
        }
        let mut request = messages.to_vec();
        if !native_tools {
            // Flattening preserves the following tool-result ids. Restore a
            // structured call only from those ids, with an exact wire-copy
            // check; repeated/truncated text cannot select another call.
            restore_tool_calls(&mut request, &active.history)?;
        }
        // A retry resends the same context. Preserve the old partial until the
        // replacement attempt actually produces a chunk (establishment may fail).
        if active.request != request {
            self.publish_tool_images(&request, &active.request);
            active.history = request.clone();
            active.request = request;
            active.pending_compaction = false;
            // A compaction event precedes this canonical snapshot. Never
            // publish its estimate alongside the previous, uncompressed rows.
            if let Some(usage) = &state_ref.latest_usage {
                active.meta.usage = Some(usage.clone());
            }
        }
        state.generation += 1;
        let generation = state.generation;
        self.save(state);
        Some(generation)
    }

    fn draft(self: &Arc<Self>, generation: u64, message: ChatMessage) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.generation != generation {
            return;
        }
        let Some(active) = &mut state.active else {
            return;
        };
        active.history.clone_from(&active.request);
        if message.content.as_ref().is_some_and(|s| !s.is_empty())
            || message.reasoning.as_ref().is_some_and(|s| !s.is_empty())
            || message.tool_calls.is_some()
            || message.provider_state.is_some()
        {
            active.history.push(message);
        }
        self.save(state);
    }

    /// The stream only marks the latest snapshot dirty. A single blocking
    /// worker performs file locking and serialization off Tokio workers.
    fn save(self: &Arc<Self>, state: std::sync::MutexGuard<'_, State>) {
        drop(state);
        self.dirty.store(true, Ordering::Release);
        self.start_writer();
    }

    fn start_writer(self: &Arc<Self>) {
        if self
            .writing
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return;
        }
        let checkpoint = self.clone();
        tokio::task::spawn_blocking(move || {
            let _done = WriterCleanup(checkpoint.clone());
            while checkpoint.dirty.swap(false, Ordering::AcqRel) {
                if checkpoint.save_snapshot() {
                    // Retry even when the model is idle and produces no new
                    // chunks. This sleeps only on the blocking pool.
                    std::thread::sleep(CHECKPOINT_RETRY_DELAY);
                    checkpoint.dirty.store(true, Ordering::Release);
                }
            }
        });
    }

    /// Returns true for a bounded transient retry.
    fn save_snapshot(&self) -> bool {
        let (history, recovery_rows, meta, expected, writes) = {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if state.failed {
                return false;
            }
            let state = &mut *state;
            let Some(active) = &mut state.active else {
                return false;
            };
            // `meta.updated_at` stays the turn-start stamp `begin` was given:
            // the sidebar orders by it, and re-stamping on every streamed
            // write made concurrently running sessions overtake each other.
            if let Some(settings) = &state.settings {
                active.meta.permission_mode = settings
                    .permissions
                    .read()
                    .ok()
                    .map(|gate| gate.mode().as_str().to_string());
                active.meta.agent_mode = settings.agent_mode.read().ok().map(|mode| mode.clone());
                active.meta.thinking_level = settings
                    .thinking
                    .read()
                    .ok()
                    .and_then(|level| level.clone());
            }
            let rows = if active.editor.is_some() {
                &active.history[active
                    .history
                    .iter()
                    .take_while(|m| m.role == Role::System)
                    .count()..]
            } else {
                active.history.as_slice()
            };
            let (mut history, recovery_rows) = recovery_history(rows);
            crate::session::stamp_compactions(
                &mut history,
                active.prior_compactions,
                active.context_window,
            );
            // The draft's run/task counters describe the history it is about to
            // write, not the one the turn started on: a crash mid-turn would
            // otherwise reopen the session on the pre-turn totals until the
            // next commit re-based them. `recovery_history` is what actually
            // lands in the snapshot (dropped drafts, synthetic rows), so it is
            // also what the counts must describe.
            let (runs, tasks) = crate::session::history_counts(&history);
            active.meta.runs = Some(runs);
            active.meta.tasks = Some(tasks);
            let writes = active.scripts.pending(&history);
            (
                history,
                recovery_rows,
                active.meta.clone(),
                state.revision,
                writes,
            )
        };
        scripts::save(&self.store, meta.id, writes);
        let result =
            self.store
                .checkpoint_turn_checked_with_rows(&history, meta, expected, &recovery_rows);
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        match result {
            Ok(revision) => {
                state.failures = 0;
                state.notified = false;
                // `set_revision` may have moved on while we wrote.
                if state.revision == expected {
                    state.revision = revision;
                    state.saved_pending.clear();
                    for i in &recovery_rows {
                        if let Some(id) = &history[*i].tool_call_id {
                            if let Some(call) = history[..*i]
                                .iter()
                                .rev()
                                .flat_map(|row| row.tool_calls.iter().flatten())
                                .find(|call| &call.id == id)
                            {
                                state.saved_pending.push(call.clone());
                            }
                        }
                    }
                }
                false
            }
            Err(error) => {
                // A stale window must never overwrite a competing writer.
                state.failures = state.failures.saturating_add(1);
                if husk_store::is_stale_revision(&error) || state.failures >= MAX_SAVE_FAILURES {
                    state.failed = true;
                }
                if !state.notified {
                    state.notified = true;
                    let _ = self.ui.send(agent_ipc::UiEvent::SystemMessage(format!(
                        "保存运行中的会话失败: {error}"
                    )));
                }
                !state.failed
            }
        }
    }
}

/// Reset the worker flag even if a serializer or file operation panics.
struct WriterCleanup(Arc<TurnCheckpoint>);

impl Drop for WriterCleanup {
    fn drop(&mut self) {
        self.0.writing.store(false, Ordering::Release);
        self.0.written.notify_waiters();
        if self.0.dirty.load(Ordering::Acquire) && !std::thread::panicking() {
            self.0.start_writer();
        }
    }
}

/// Records each top-level call id before user hooks run: vetoes and
/// permission denials also emit a result. Calls execute in order; nested
/// tools bypass this hook. It is a private layer of this engine's chain, so
/// every shared plugin hook keeps its own timeout.
struct RecoveryHook {
    checkpoint: std::sync::Weak<TurnCheckpoint>,
}

#[async_trait::async_trait]
impl AgentHook for RecoveryHook {
    fn id(&self) -> &str {
        "husk.recovery"
    }

    async fn before_tool_execute(
        &self,
        _ctx: &agent_kernel::tools::registry::ToolCtx,
        call: &mut ToolCall,
    ) -> anyhow::Result<()> {
        if let Some(checkpoint) = self.checkpoint.upgrade() {
            checkpoint.dispatch(call);
            // The kernel skips a timed-out hook. Return an explicit veto
            // before its deadline, including when the journal lock is busy.
            let budget =
                agent_kernel::hooks::HOOK_TIMEOUT.saturating_sub(Duration::from_millis(200));
            tokio::time::timeout(budget, async {
                checkpoint.drain().await;
                checkpoint.require_saved().await
            })
            .await
            .map_err(|_| anyhow::anyhow!("等待会话保存超时，已阻止本次工具调用"))?
            .map_err(anyhow::Error::msg)?;
        }
        Ok(())
    }
}

/// Restore a flattened assistant only from the exact ids on its following
/// result rows. Unknown/ambiguous wire changes leave the previous recovery
/// point intact until the engine supplies its authoritative final history.
fn restore_tool_calls(request: &mut [ChatMessage], known: &[ChatMessage]) -> Option<()> {
    for index in 0..request.len() {
        if request[index].role != Role::Assistant || request[index].tool_calls.is_some() {
            continue;
        }
        let ids: Vec<_> = request[index + 1..]
            .iter()
            .take_while(|m| m.role == Role::Tool)
            .filter_map(|m| m.tool_call_id.as_deref())
            .collect();
        if ids.is_empty() {
            continue;
        }
        let mut candidates = known.iter().filter(|message| {
            message.tool_calls.as_ref().is_some_and(|calls| {
                calls.len() == ids.len() && calls.iter().all(|call| ids.contains(&call.id.as_str()))
            })
        });
        let original = candidates.next()?;
        if candidates.next().is_some() {
            return None;
        }
        let mut flat = vec![original.clone()];
        agent_kernel::compaction::flatten_tool_calls_for_wire(&mut flat);
        if flat[0] != request[index] {
            return None;
        }
        request[index].content = original.content.clone();
        request[index].tool_calls = original.tool_calls.clone();
    }
    Some(())
}

impl Drop for TurnCheckpoint {
    fn drop(&mut self) {
        self.ui.close();
    }
}

/// Build the snapshot the resumed engine needs: unknown tool outcomes are
/// paired explicitly and the turn is marked interrupted. Also returns the
/// indices of those synthetic rows so display pages can hide them — the live
/// turn has not been interrupted and must not tell the user it was.
fn recovery_history(history: &[ChatMessage]) -> (Vec<ChatMessage>, Vec<usize>) {
    let outputs: std::collections::HashSet<_> = history
        .iter()
        .filter(|m| m.role == Role::Tool)
        .filter_map(|m| m.tool_call_id.as_deref())
        .collect();
    let mut recovered = Vec::with_capacity(history.len());
    let mut recovery_rows = Vec::new();
    for message in history {
        let mut message = message.clone();
        archive_message(&mut message);
        if message.role == Role::Assistant && message.content.as_ref().is_some_and(String::is_empty)
        {
            message.content = None;
        }
        // Pending calls have an explicit UNKNOWN outcome in the recovery copy.
        // They remain visible and strict providers receive paired calls/results.
        // The live engine never sees these placeholders or re-executes them.
        let pending: Vec<_> = message
            .tool_calls
            .iter()
            .flatten()
            .filter(|call| !outputs.contains(call.id.as_str()))
            .map(|call| {
                let mut placeholder =
                    ChatMessage::tool_result_err(call.id.clone(), INTERRUPTED_TOOL);
                placeholder.ts = message.ts;
                placeholder
            })
            .collect();
        recovered.push(message);
        for placeholder in pending {
            recovered.push(placeholder);
            recovery_rows.push(recovered.len() - 1);
        }
    }
    // Meter-only flushes must keep the same history revision, even if the
    // previous writer is still settling while another actor resumes it.
    let mut interrupted = ChatMessage::notice(INTERRUPTED_TURN);
    interrupted.ts = history.last().and_then(|row| row.ts);
    recovered.push(interrupted);
    recovery_rows.push(recovered.len() - 1);
    (recovered, recovery_rows)
}

#[derive(Clone)]
enum Purpose {
    Foreground,
    Routed(u32),
    Summary(Arc<husk_llm::UsageObserver>),
}

struct CheckpointProvider {
    provider: Arc<dyn LlmProvider>,
    provider_key: Option<String>,
    purpose: Purpose,
    checkpoint: Arc<TurnCheckpoint>,
}

#[async_trait::async_trait]
impl LlmProvider for CheckpointProvider {
    fn id(&self) -> &'static str {
        self.provider.id()
    }

    fn capabilities(&self) -> Capabilities {
        self.provider.capabilities()
    }

    fn native_tool_calls(&self) -> bool {
        self.provider.native_tool_calls()
    }

    async fn chat_stream(
        &self,
        model: &str,
        messages: &[ChatMessage],
        tools: Option<serde_json::Value>,
        temperature: f32,
        reasoning_effort: Option<&str>,
        params: &ModelParams,
    ) -> anyhow::Result<BoxStream<StreamChunk>> {
        let mut timing = timing::Request::new(self.checkpoint.local_session_id(), &self.purpose);
        let generation = match &self.purpose {
            Purpose::Routed(_) => Some(self.checkpoint.generation()),
            Purpose::Summary(observer) => {
                self.checkpoint.drain().await;
                observer.reset();
                Some(self.checkpoint.generation())
            }
            Purpose::Foreground => {
                self.checkpoint.drain().await;
                let generation = self.checkpoint.request(messages, self.native_tool_calls());
                self.checkpoint.require_saved().await.map_err(|message| {
                    timing.finish("checkpoint_error");
                    anyhow::Error::msg(message)
                })?;
                generation
            }
        };
        timing.saved();
        let stream = self
            .provider
            .chat_stream(
                model,
                messages,
                tools,
                temperature,
                reasoning_effort,
                params,
            )
            .instrument(timing.span.clone())
            .await
            .inspect_err(|_| timing.finish("open_error"))?;
        let stream = timing.stream(stream);
        let Some(generation) = generation else {
            return Ok(stream);
        };
        let stream = self.checkpoint.meter_stream(
            stream,
            generation,
            self.provider_key.clone(),
            model,
            self.purpose.clone(),
        );
        if !matches!(self.purpose, Purpose::Foreground) {
            return Ok(stream);
        }
        Ok(Box::pin(CheckpointStream {
            inner: stream,
            checkpoint: self.checkpoint.clone(),
            generation,
            message: ChatMessage::assistant(""),
            model: model.to_owned(),
            assembler: ToolCallAssembler::new(),
            reasoning_started: None,
            dirty: false,
            first_chunk: true,
            timer: tokio::time::interval(CHECKPOINT_INTERVAL),
        }))
    }
}

struct CheckpointStream {
    inner: BoxStream<StreamChunk>,
    checkpoint: Arc<TurnCheckpoint>,
    generation: u64,
    message: ChatMessage,
    model: String,
    assembler: ToolCallAssembler,
    reasoning_started: Option<i64>,
    dirty: bool,
    first_chunk: bool,
    timer: tokio::time::Interval,
}

impl CheckpointStream {
    fn flush(&mut self) {
        if self.dirty {
            self.checkpoint.draft(self.generation, self.message.clone());
            self.dirty = false;
        }
    }
}

impl Stream for CheckpointStream {
    type Item = anyhow::Result<StreamChunk>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        if self.timer.poll_tick(cx).is_ready() {
            self.flush();
        }
        match self.inner.as_mut().poll_next(cx) {
            Poll::Ready(Some(Ok(mut chunk))) => {
                if let StreamChunk::ProviderState(state) = &mut chunk {
                    agent_kernel::code_mode::archive_replay(state);
                }
                match &chunk {
                    StreamChunk::ContentDelta(text) => {
                        self.message
                            .content
                            .get_or_insert_with(String::new)
                            .push_str(text);
                        self.dirty = true;
                    }
                    StreamChunk::ReasoningDelta(text) => {
                        if self.reasoning_started.is_none() {
                            self.message.reasoning_model = Some(self.model.clone());
                        }
                        let now = now_ms();
                        let started = *self.reasoning_started.get_or_insert(now);
                        self.message
                            .reasoning
                            .get_or_insert_with(String::new)
                            .push_str(text);
                        self.message.duration_ms = Some(now - started);
                        self.dirty = true;
                    }
                    StreamChunk::ToolCallDelta { .. } => {
                        self.assembler.feed(&chunk);
                    }
                    StreamChunk::Done { .. } => {
                        let calls: Vec<_> = std::mem::take(&mut self.assembler)
                            .finish()
                            .into_iter()
                            .filter(|c| !c.name.trim().is_empty())
                            .map(agent_kernel::code_mode::history_call)
                            .collect();
                        self.message.tool_calls = (!calls.is_empty()).then_some(calls);
                        self.dirty = true;
                        self.flush();
                    }
                    StreamChunk::Error(_) | StreamChunk::Interrupted { .. } => self.flush(),
                    StreamChunk::ProviderState(state) => {
                        self.message.provider_state = Some(state.clone());
                        self.dirty = true;
                    }
                    StreamChunk::Keepalive | StreamChunk::ToolCallPreview(_) => {}
                }
                if self.first_chunk {
                    self.first_chunk = false;
                    self.dirty = true;
                    self.flush();
                }
                Poll::Ready(Some(Ok(chunk)))
            }
            Poll::Ready(Some(Err(error))) => {
                self.flush();
                Poll::Ready(Some(Err(error)))
            }
            Poll::Ready(None) => {
                self.flush();
                Poll::Ready(None)
            }
            Poll::Pending => Poll::Pending,
        }
    }
}

impl Drop for CheckpointStream {
    fn drop(&mut self) {
        self.flush();
    }
}

#[cfg(test)]
#[path = "checkpoint_tests.rs"]
mod tests;

pub(crate) use agent_kernel::code_mode::archive_message;

#[test]
fn provider_replay_keeps_metadata_without_program_input() {
    for name in ["codemode", "code_mode"] {
        let call = serde_json::json!({"name":name,"id":"id","arguments":"AUDIT_PARAMETER","signature":"signed"});
        for data in [
            serde_json::json!([call]),
            serde_json::json!({"version":1,"output":[call]}),
        ] {
            let mut state = husk_llm::ProviderState {
                origin: "test".into(),
                model: "test".into(),
                data: data.to_string(),
            };
            agent_kernel::code_mode::archive_replay(&mut state);
            assert!(!state.data.contains("AUDIT_PARAMETER"));
            assert!(state.data.contains("signed"));
            assert!(!state.data.contains("archived program"));
            assert!(state.data.contains("{}"));
        }
    }
}
