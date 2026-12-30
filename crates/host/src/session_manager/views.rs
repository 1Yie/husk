//! Fixed-workspace core. Only the legacy desktop manager has navigation state.
pub(crate) mod connectors;
mod plugin_install;
mod plugin_package;
mod shutdown;
pub use shutdown::Frozen;
mod requests;
use super::{assembly::Assembly, ResumeHistory, SessionManager, SessionStore};
use crate::command::{SessionTarget, UiCommand};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use tokio::sync::broadcast;

type EventSink = Arc<dyn Fn(Arc<Value>) + Send + Sync>;

struct Stream {
    tx: broadcast::Sender<Arc<Value>>,
    views: usize,
}

pub struct WorkspaceCore {
    runtime_lifetime: Arc<()>,
    connectors: Arc<connectors::Connectors>,
    manager: Arc<Mutex<SessionManager>>,
    publish: std::sync::OnceLock<EventSink>,
    changes: Arc<crate::external::Counter>,
    sidebar_read: Mutex<()>,
    draft_version: std::sync::atomic::AtomicU64,
    drafts: Mutex<HashMap<u64, String>>,
    // Only ids allocated by this owner, never pre-existing user data.
    reservations: Mutex<std::collections::HashSet<i64>>,
    // Captured while subscribers are still present. Actual I/O is deferred
    // until the stop decision has been acknowledged.
    retiring: std::sync::OnceLock<(Arc<SessionStore>, Vec<i64>)>,
    // Acquire after manager if both are needed. One bounded ring per live instance.
    streams: Mutex<HashMap<u64, Stream>>,
}

pub struct SessionView {
    device: Mutex<Option<Arc<crate::device::Link>>>,
    core: Arc<WorkspaceCore>,
    target: SessionTarget,
    instance: u64,
    events: broadcast::Receiver<Arc<Value>>,
}

impl WorkspaceCore {
    pub fn start(
        root: std::path::PathBuf,
        paths: agent_paths::AppPaths,
    ) -> std::io::Result<Arc<Self>> {
        Self::start_with_runtime(root, paths, None)
    }
    pub fn start_with_runtime(
        root: std::path::PathBuf,
        paths: agent_paths::AppPaths,
        runtime: Option<crate::code_mode::HostCodeModeConfig>,
    ) -> std::io::Result<Arc<Self>> {
        let (manager, rx) = SessionManager::boot(Some(root), paths, runtime, false)?;
        let core = Arc::new(Self {
            runtime_lifetime: Arc::new(()),
            connectors: Arc::new(connectors::Connectors::new(
                manager.workspace_root.clone(),
                manager.paths.clone(),
            )),
            sidebar_read: Default::default(),
            draft_version: Default::default(),
            changes: crate::external::change_counter(&manager.workspace_root),
            drafts: Mutex::default(),
            reservations: Mutex::default(),
            retiring: Default::default(),
            manager: Arc::new(Mutex::new(manager)),
            publish: Default::default(),
            streams: Mutex::new(HashMap::new()),
        });
        let weak = Arc::downgrade(&core);
        let lifetime = core.runtime_lifetime.clone();
        std::thread::Builder::new()
            .name("core-events".into())
            .spawn(move || {
                let _lifetime = lifetime;
                // Close the receiver before releasing its lifetime token.
                let mut rx = rx;
                while let Some(message) = rx.blocking_recv() {
                    let Some(core) = weak.upgrade() else { break };
                    if !message.apply(&core.manager) {
                        continue;
                    }
                    let Ok(streams) = core.streams.lock() else {
                        break;
                    };
                    let Some((instance, sequence)) = message.next_cursor() else {
                        continue;
                    };
                    let sender = streams.get(&instance).map(|stream| stream.tx.clone());
                    drop(streams);
                    use agent_ipc::UiEvent;
                    if let Ok(mut drafts) = core.drafts.lock() {
                        match &message.event {
                            UiEvent::TextDelta {
                                text,
                                parent: None,
                                child_id: None,
                            } => {
                                let draft = drafts.entry(instance).or_default();
                                if draft.len() + text.len() <= 65536 {
                                    draft.push_str(text);
                                }
                            }
                            UiEvent::StreamAttempt { child_id: None, .. }
                            | UiEvent::AssistantMessage(_)
                            | UiEvent::UserPrompt(_) => {
                                drafts.remove(&instance);
                            }
                            UiEvent::StateChanged(state) if !state.is_active() => {
                                drafts.remove(&instance);
                            }
                            _ => {}
                        }
                    }
                    if matches!(message.event, UiEvent::TextDelta { .. }) {
                        core.draft_version
                            .fetch_add(1, std::sync::atomic::Ordering::Release);
                    } else {
                        core.changes.mark(message.id);
                    }
                    if sender.is_some() || core.publish.get().is_some() {
                        let envelope = Arc::new(json!({
                            "instance": instance,
                            "sequence": sequence,
                            "session": message.id,
                            "root": message.root,
                            "event": message.event,
                        }));
                        if let Some(publish) = core.publish.get() {
                            publish(envelope.clone())
                        }
                        if let Some(sender) = sender {
                            let _ = sender.send(envelope);
                        }
                    }
                }
            })?;
        Ok(core)
    }

    /// A non-owning shutdown fence covers the event receiver and the complete
    /// lifetime of every actor runtime, even after its handle was replaced.
    pub fn shutdown_fence(&self) -> std::sync::Weak<()> {
        Arc::downgrade(&self.runtime_lifetime)
    }

    /// Called only when the project registry has exclusive ownership and
    /// no client is attaching. Do not force retirement of an idle-looking
    /// actor. Only its own retirement check knows about unpublished work.
    pub fn can_release(&self) -> bool {
        if Arc::strong_count(&self.manager) != 1
            || !self.connectors.can_release()
            || !self.streams.try_lock().is_ok_and(|views| views.is_empty())
        {
            return false;
        }
        match self.manager.try_lock() {
            Ok(mgr) => {
                Arc::strong_count(&self.runtime_lifetime) == 2
                    && mgr.handles.values().all(|h| !h.lifecycle.live())
            }
            Err(std::sync::TryLockError::WouldBlock) => false,
            Err(std::sync::TryLockError::Poisoned(error)) => {
                // Inspect only to prove retirement. A failed event receiver
                // may already have dropped its own lifetime token. Never
                // mistake a surviving actor's token for the receiver's.
                let mgr = error.into_inner();
                let count = Arc::strong_count(&self.runtime_lifetime);
                let owners = 1 + usize::from(!mgr.event_tx.is_closed());
                count == owners && mgr.handles.values().all(shutdown::safely_retired)
            }
        }
    }

    /// Only after exclusive retirement or a successful, irrevocable freeze.
    /// A transient event stream disconnect merely parks its actor. Any view
    /// still attached during an upgrade may have a draft in its desktop.
    pub fn prepare_retirement(&self) {
        let (Ok(mgr), Ok(mut fresh)) = (self.manager.lock(), self.reservations.lock()) else {
            return;
        };
        let Ok(streams) = self.streams.lock() else {
            return;
        };
        let ids: Vec<_> = fresh
            .drain()
            .filter(|id| {
                mgr.handles.get(id).is_none_or(|h| {
                    !streams.contains_key(&h.lifecycle.instance())
                        && !h.lifecycle.conflicted()
                        && !h.lifecycle.settings_pending()
                        && shutdown::active_work(h).is_none()
                })
            })
            .collect();
        let _ = self.retiring.set((mgr.store.clone(), ids));
    }

    pub fn release_resources(&self) {
        if let Some((store, ids)) = self.retiring.get() {
            for &id in ids {
                if let Err(error) = store.discard_reservation(id) {
                    tracing::warn!(%error, session=id, "retaining unused reservation");
                }
            }
        }
        agent_tools_serena::shutdown(&self.connectors.root);
    }

    pub fn desktop_manager(&self) -> Arc<Mutex<SessionManager>> {
        self.manager.clone()
    }

    pub fn publish_events(&self, sink: impl Fn(Arc<Value>) + Send + Sync + 'static) {
        let sink = Arc::new(sink);
        let _ = self.changes.sink.set(sink.clone());
        let _ = self.connectors.publish.set(sink.clone());
        let _ = self.publish.set(sink);
    }

    pub fn delete(&self, id: i64) -> Result<Vec<String>, String> {
        let mut mgr = self.manager.lock().map_err(|e| e.to_string())?;
        if crate::external::editor_attached(&mgr.workspace_root, id)
            || mgr.handles.get(&id).is_some_and(|h| !Self::can_stop(h))
        {
            return Err("请先结束未完成的任务并释放编辑器会话".into());
        }
        SessionManager::require_session(&mgr.store, id).map_err(|e| e.to_string())?;
        let warnings = mgr.remove_session(id).map_err(|e| e.to_string())?;
        self.changes.mark(id);
        Ok(warnings)
    }

    pub fn select(self: &Arc<Self>, id: Option<i64>) -> Result<SessionView, String> {
        let view = self.attach(id)?;
        let mgr = self.manager.lock().map_err(|e| e.to_string())?;
        mgr.store
            .set_last_active(view.id())
            .map_err(|e| e.to_string())?;
        Ok(view)
    }
    pub fn changes_since(&self, cursor: u64) -> (u64, Option<std::collections::HashSet<i64>>) {
        self.changes.since(cursor)
    }

    pub fn live_rows(&self) -> HashMap<i64, (String, bool)> {
        self.manager
            .lock()
            .map(|mgr| super::live_overlay(Some(&mgr.handles)))
            .unwrap_or_default()
    }

    pub fn revision(&self) -> u64 {
        self.changes
            .revision
            .load(std::sync::atomic::Ordering::Acquire)
    }
    pub fn draft_version(&self) -> u64 {
        self.draft_version
            .load(std::sync::atomic::Ordering::Acquire)
    }
    pub fn draft(&self, id: i64) -> Result<Value, String> {
        let mgr = self.manager.lock().map_err(|e| e.to_string())?;
        let Some(handle) = mgr.handles.get(&id) else {
            return Ok(Value::Null);
        };
        let drafts = self.drafts.lock().map_err(|e| e.to_string())?;
        Ok(json!(drafts.get(&handle.lifecycle.instance())))
    }
    pub fn idle(&self) -> bool {
        self.manager
            .try_lock()
            .is_ok_and(|mgr| mgr.handles.values().all(Self::can_stop))
    }
    fn can_stop(h: &super::SessionHandle) -> bool {
        shutdown::blocker(h).is_none()
    }

    pub fn sessions(&self) -> Result<Value, String> {
        // Serialize refreshes, keeping disk reads outside the command lock.
        let _read = self.sidebar_read.lock().map_err(|e| e.to_string())?;
        let dirty = std::mem::take(&mut *self.changes.dirty.lock().map_err(|e| e.to_string())?);
        let store = self
            .manager
            .lock()
            .map_err(|e| e.to_string())?
            .store
            .clone();
        let updates: Vec<_> = dirty.iter().filter_map(|id| store.meta(*id)).collect();
        let mut mgr = self.manager.lock().map_err(|e| e.to_string())?;
        if !dirty.is_empty() {
            mgr.metas.retain(|m| !dirty.contains(&m.id));
            mgr.metas.extend(updates);
            mgr.metas.sort_by(|a, b| {
                b.pinned
                    .cmp(&a.pinned)
                    .then(b.updated_at.cmp(&a.updated_at))
                    .then(b.id.cmp(&a.id))
            });
        }
        let archived: std::collections::HashSet<_> = mgr
            .metas
            .iter()
            .filter(|m| m.archived)
            .map(|m| m.id)
            .collect();
        let rows = mgr.sidebar_rows().into_iter().map(|(id,title,preview,_,running,pinned)| {
            json!({"id":id,"title":title,"preview":preview,"running":running,"pinned":pinned,"archived":archived.contains(&id)})
        }).collect();
        Ok(Value::Array(rows))
    }

    /// Reading an editor transcript must never spawn a desktop actor or inherit grants.
    pub fn inspect(&self, id: i64, before: Option<usize>) -> Result<Value, String> {
        let (root, store) = {
            let mgr = self.manager.lock().map_err(|e| e.to_string())?;
            (mgr.workspace_root.clone(), mgr.store.clone())
        };
        let meta = SessionManager::require_session(&store, id).map_err(|e| e.to_string())?;
        let snapshot = store
            .display_snapshot(id, before, 50)
            .map_err(|e| e.to_string())?;
        let recovery = snapshot.recovery_unknown_tools;
        let (rows, total, turns, offset, revision) =
            SessionManager::render_snapshot(&store, id, snapshot).map_err(|e| e.to_string())?;
        let mgr = self.manager.lock().map_err(|e| e.to_string())?;
        let live = mgr.handles.get(&id).filter(|h| h.lifecycle.live());
        let draft = live.and_then(|h| {
            self.drafts
                .lock()
                .ok()?
                .get(&h.lifecycle.instance())
                .cloned()
        });
        let question = live.and_then(|h| h.ask.pending_question());
        let approval = live.and_then(|h| h.parent_approval());
        let status = live.and_then(|_| mgr.stream_status(id));
        let editor = crate::external::editor_attached(&root, id);
        let recovery =
            recovery.filter(|_| !editor && !status.as_ref().is_some_and(|s| s["running"] == true));
        Ok(
            json!({"session":id,"recovery_unknown_tools":recovery,"draft":draft,"question":question,"queue":meta.queued_prompts,"queue_revision":meta.queue_revision,"status":status,"approval":approval,"history":rows,"total":total,"turns":turns,"turn_offset":offset,
            "revision":revision,"editor_active":editor}),
        )
    }

    /// None reserves a fresh id, even when another client has an empty draft.
    pub fn attach(self: &Arc<Self>, requested: Option<i64>) -> Result<SessionView, String> {
        self.attach_inner(requested, None)
    }

    fn attach_inner(
        self: &Arc<Self>,
        requested: Option<i64>,
        resolution: Option<(&SessionView, bool)>,
    ) -> Result<SessionView, String> {
        let lock = || self.manager.lock().map_err(|e| e.to_string());
        let mut setup = Assembly::capture(&*lock()?);
        setup.managed_plugins = Some(self.connectors.clone());
        setup.runtime_lifetime = Some(self.runtime_lifetime.clone());
        let store = setup.store.clone();
        let id = match requested {
            Some(id) => id,
            None => {
                let id = SessionManager::reserve_session(&store).map_err(|e| e.to_string())?;
                self.reservations
                    .lock()
                    .map_err(|e| e.to_string())?
                    .insert(id);
                id
            }
        };
        let meta = SessionManager::require_session(&store, id).map_err(|e| e.to_string())?;
        if crate::external::editor_attached(&setup.workspace_root, id) {
            return Err(
                "Session is active in the editor. Close it there before taking over.".into(),
            );
        }
        let bind = |mgr: &SessionManager| -> Result<Option<SessionView>, String> {
            let Some(h) = mgr.handles.get(&id) else {
                return Ok(None);
            };
            if h.lifecycle.select().is_none() {
                return Ok(None);
            }
            let instance = h.lifecycle.instance();
            let mut streams = self.streams.lock().map_err(|e| e.to_string())?;
            let stream = streams.entry(instance).or_insert_with(|| Stream {
                tx: broadcast::channel(128).0,
                views: 0,
            });
            stream.views += 1;
            Ok(Some(SessionView {
                device: Mutex::default(),
                core: self.clone(),
                target: SessionTarget {
                    root: mgr.workspace_root.to_string_lossy().into_owned(),
                    id,
                },
                instance,
                events: stream.tx.subscribe(),
            }))
        };
        if let Some((previous, _)) = resolution {
            previous.check_conflict(&*lock()?)?;
        } else if let Some(view) = bind(&*lock()?)? {
            return Ok(view);
        }
        setup.resolve_defaults();
        let history = store
            .load_history_checked(id)
            .map_err(|e| e.to_string())?
            .map(ResumeHistory::new);
        let revision = history.as_ref().map_or(0, ResumeHistory::revision);
        let launch = setup.prepare(id, Some(meta), history);
        if store.current_revision(id).map_err(|e| e.to_string())? != revision {
            return Err("history changed during attach".into());
        }
        let mut mgr = lock()?;
        let copy = if let Some((previous, preserve)) = resolution {
            // Loading the durable side can fail or another window can attach.
            // Only replace the exact preflighted actor after a successful save.
            previous.check_conflict(&mgr)?;
            SessionManager::require_session(&mgr.store, id).map_err(|e| e.to_string())?;
            if preserve {
                Some(mgr.fork_session(id).map_err(|e| e.to_string())?)
            } else {
                store.set_last_active(id).map_err(|e| e.to_string())?;
                None
            }
        } else {
            if let Some(view) = bind(&mgr)? {
                return Ok(view);
            }
            SessionManager::require_session(&mgr.store, id).map_err(|e| e.to_string())?;
            None
        };
        mgr.handles.insert(id, launch());
        self.changes.mark(id);
        let view = bind(&mgr)?.ok_or_else(|| "session closed during attach".to_string())?;
        drop(mgr);
        if let Some(copy) = copy {
            // Park a clean source with its own queue and review cards. The
            // copy gets only the local transcript, never pending work.
            drop(view);
            self.select(Some(copy))
        } else {
            Ok(view)
        }
    }
}

impl SessionManager {
    /// Apply live, session-owned device references to a display page only.
    pub fn display_device_previews(&self, id: i64, rows: &mut [Value]) {
        if let Some(h) = self.handles.get(&id).filter(|h| h.lifecycle.live()) {
            h.lifecycle.devices.display_previews(rows);
        }
    }
}

impl SessionView {
    pub fn resolve_conflict(&self, preserve: bool) -> Result<SessionView, String> {
        self.core
            .attach_inner(Some(self.id()), Some((self, preserve)))
    }

    fn check_conflict(&self, mgr: &SessionManager) -> Result<(), String> {
        let h = mgr
            .handles
            .get(&self.id())
            .filter(|h| {
                h.lifecycle.instance() == self.instance
                    && h.lifecycle.live()
                    && h.lifecycle.conflicted()
            })
            .ok_or("会话已变更，请刷新后再处理冲突")?;
        if !self
            .core
            .streams
            .lock()
            .map_err(|e| e.to_string())?
            .get(&self.instance)
            .is_some_and(|s| s.views == 1)
        {
            return Err("请先关闭其他窗口中的同一会话".into());
        }
        if let Some(reason) = shutdown::active_work(h) {
            return Err(format!("请先完成当前会话的任务 · {reason}"));
        }
        if !h.lifecycle.can_resolve_history(|| {
            h.cmd_tx.capacity() == h.cmd_tx.max_capacity()
                && h.steer_tx.capacity() == h.steer_tx.max_capacity()
        }) {
            return Err("会话正在处理命令或保存设置，请稍后再试".into());
        }
        Ok(())
    }

    fn preview_slot(&self) -> Result<Arc<crate::device::Slot>, String> {
        Ok(self.checked()?.handles[&self.id()]
            .lifecycle
            .devices
            .clone())
    }
    pub fn has_device_preview(&self, name: &str) -> Result<bool, String> {
        Ok(self.preview_slot()?.has_preview(name))
    }
    pub fn device_preview(&self, name: &str) -> Result<String, String> {
        self.preview_slot()?.preview(name)
    }
    pub fn device_prompt(&mut self, text: String) -> Result<Value, String> {
        let link = {
            let mgr = self.checked()?;
            let h = &mgr.handles[&self.id()];
            if *h.agent_mode.read().map_err(|e| e.to_string())? == "plan" {
                return Err("计划模式不允许设备操作".into());
            }
            h.lifecycle.devices.prepare(&text)?
        };
        self.submit(UiCommand::Internal(
            crate::command::Internal::DevicePrompt {
                text,
                link: link.clone(),
            },
        ))?;
        *self.device.lock().unwrap() = Some(link);
        Ok(json!(true))
    }
    pub fn take_device(&self) -> Option<crate::device::Lease> {
        self.device
            .lock()
            .unwrap()
            .take()
            .map(crate::device::Lease::new)
    }
    pub fn device_chunk(&self, id: u64, offset: usize, data: &str) -> Result<Value, String> {
        let _guard = self.checked()?;
        self.device
            .lock()
            .unwrap()
            .as_ref()
            .ok_or("没有设备任务")?
            .chunk(id, offset, data)?;
        Ok(json!(true))
    }
    pub fn device_poll(&self, claim: Option<u64>) -> Result<Value, String> {
        let _guard = self.checked()?;
        self.device
            .lock()
            .unwrap()
            .as_ref()
            .ok_or("没有设备任务")?
            .poll(claim)
    }
    pub fn device_reply(
        &self,
        request: u64,
        result: Result<String, String>,
        digest: Option<&str>,
        offset: usize,
        more: bool,
    ) -> Result<Value, String> {
        let _guard = self.checked()?;
        self.device
            .lock()
            .unwrap()
            .as_ref()
            .ok_or("没有设备任务")?
            .complete(request, result, digest, offset, more)?;
        Ok(json!(true))
    }

    pub fn id(&self) -> i64 {
        self.target.id
    }
    pub fn instance(&self) -> u64 {
        self.instance
    }
    pub fn submit(&self, cmd: UiCommand) -> Result<(), String> {
        SessionManager::submit_checked(&self.core.manager, &self.target, Some(self.instance), cmd)
    }
    /// Only for first-send confirmation. Normal model picker reads must not
    /// wait for an actor that is streaming or waiting for tool approval.
    pub fn wait_for_settings(&self) -> Result<(), String> {
        let (reply, ready) = std::sync::mpsc::sync_channel(1);
        {
            let mgr = self.checked()?;
            let handle = &mgr.handles[&self.id()];
            if handle.running {
                return Err("会话正在运行".into());
            }
            handle
                .cmd_tx
                .try_send(UiCommand::Internal(
                    crate::command::Internal::SettingsApplied(reply),
                ))
                .map_err(|e| e.to_string())?;
        }
        // The actor may need the manager during a model switch.
        ready
            .recv_timeout(std::time::Duration::from_secs(5))
            .map_err(|_| "未能确认会话设置".to_string())?;
        let mgr = self.after_window_updates()?;
        let handle = &mgr.handles[&self.id()];
        if handle.lifecycle.settings_pending() {
            return Err("会话设置尚未保存".into());
        }
        if handle.busy_for_turn() || handle.lifecycle.conflicted() {
            return Err("会话尚未就绪".into());
        }
        Ok(())
    }
    fn after_window_updates(&self) -> Result<std::sync::MutexGuard<'_, SessionManager>, String> {
        let mgr = self.checked()?;
        let handle = &mgr.handles[&self.id()];
        if handle.running || !handle.busy_for_turn() {
            return Ok(mgr);
        }
        let lifecycle = handle.lifecycle.clone();
        drop(mgr);
        lifecycle.wait_for_window();
        self.checked()
    }
    fn checked(&self) -> Result<std::sync::MutexGuard<'_, SessionManager>, String> {
        let mgr = self.core.manager.lock().map_err(|e| e.to_string())?;
        if !mgr
            .handles
            .get(&self.id())
            .is_some_and(|h| h.lifecycle.live() && h.lifecycle.instance() == self.instance)
        {
            return Err("stale session instance".into());
        }
        Ok(mgr)
    }

    pub fn edit(&self, action: &str, value: &str) -> Result<Value, String> {
        let mut mgr = self.checked()?;
        let id = self.id();
        let result = match action {
            "pin" => mgr
                .store
                .set_pinned(id, value.parse().map_err(|_| "Invalid pin")?),
            "archive" => mgr
                .store
                .set_archived(id, value.parse().map_err(|_| "Invalid archive")?),
            "rename" if value.chars().count() <= 200 => mgr.store.rename(id, value.trim()),
            "delete" if value.is_empty() => {
                let handle = &mgr.handles[&id];
                if !WorkspaceCore::can_stop(handle) {
                    return Err("Finish pending work before deleting".into());
                }
                let warnings = mgr.delete_session(id).map_err(|e| e.to_string())?;
                self.core.changes.mark(id);
                return Ok(json!({"warnings":warnings}));
            }
            _ => return Err("Invalid session edit".into()),
        }
        .map_err(|e| e.to_string())?;
        self.core.changes.mark(id);
        Ok(json!(result))
    }
    pub fn options(&self) -> Result<Value, String> {
        let info = self.checked()?.model_info_inner(false, self.id());
        serde_json::to_value(info).map_err(|e| e.to_string())
    }

    pub fn configure(&self, key: &str, value: &str, provider: Option<&str>) -> Result<(), String> {
        let info = self.checked()?.model_info_inner(false, self.id());
        let cmd = match key {
            "speed" => {
                let tier = serde_json::from_value(json!(value)).map_err(|_| "unsupported speed")?;
                self.checked()?.set_fast_mode_for(self.id(), tier)?;
                return Ok(());
            }
            "model"
                if info
                    .models
                    .iter()
                    .any(|m| Some(m.provider.as_str()) == provider && m.model == value) =>
            {
                UiCommand::SetModel {
                    provider: provider.unwrap().into(),
                    model: value.into(),
                }
            }
            "permission" if info.permission_modes.iter().any(|p| p == value) => {
                UiCommand::SetPermissionMode { mode: value.into() }
            }
            "mode" if matches!(value, "build" | "plan" | "goal") => {
                UiCommand::SetAgentMode { mode: value.into() }
            }
            "thinking"
                if info.models.iter().any(|m| {
                    m.model == info.active_model
                        && m.provider == info.active_provider
                        && m.available_levels.iter().any(|level| level == value)
                }) =>
            {
                UiCommand::SetThinkingLevel {
                    level: value.into(),
                }
            }
            _ => return Err("Unsupported session setting".into()),
        };
        self.submit(cmd)
    }
    pub fn execution(
        &self,
        action: crate::code_mode::HostExecutionAction,
    ) -> Result<Value, String> {
        let reply =
            self.checked()?
                .begin_execution_request(&self.target.root, self.id(), action)?;
        // Wait on this connection only. Other clients can still approve or cancel.
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .map_err(|e| e.to_string())?;
        runtime.block_on(async {
            tokio::time::timeout(std::time::Duration::from_secs(30), reply)
                .await
                .map_err(|_| "Execution request pending; check session status")?
                .map_err(|_| "Session closed before execution control completed")?
        })
    }
    pub fn snapshot(&self, before: Option<usize>, count: usize) -> Result<Value, String> {
        let (store, status, pending, local, devices) = {
            let mgr = self.core.manager.lock().map_err(|e| e.to_string())?;
            let h = mgr
                .handles
                .get(&self.id())
                .filter(|h| h.lifecycle.live() && h.lifecycle.instance() == self.instance)
                .ok_or("stale session instance")?;
            (
                mgr.store.clone(),
                mgr.stream_status(self.id()),
                h.pending_interactions(),
                h.lifecycle.local_history(),
                h.lifecycle.devices.clone(),
            )
        };
        let (mut rows, total, turns, turn_offset, revision) = SessionManager::display_view(
            &store,
            self.id(),
            before,
            count.clamp(1, 100),
            local.as_deref(),
        )
        .map_err(|e| e.to_string())?;
        devices.display_previews(&mut rows);
        Ok(
            json!({"session":self.id(),"status":status,"pending":pending,"history":rows,"turns":turns,"turn_offset":turn_offset,"total":total,"revision":revision}),
        )
    }
    /// Lag is explicit: discard local deltas and fetch a new snapshot.
    pub fn poll_event(&mut self) -> Result<Value, String> {
        use broadcast::error::TryRecvError;
        match self.events.try_recv() {
            Ok(event) => Ok((*event).clone()),
            Err(TryRecvError::Empty) => Ok(Value::Null),
            Err(TryRecvError::Closed) => Err("stream closed".into()),
            Err(TryRecvError::Lagged(_)) => {
                self.events = self.events.resubscribe();
                Err("stream lagged; reload snapshot".into())
            }
        }
    }

    pub async fn next_event(&mut self) -> Result<Arc<Value>, broadcast::error::RecvError> {
        self.events.recv().await
    }
}

impl Drop for SessionView {
    fn drop(&mut self) {
        if let Some(link) = self.device.lock().unwrap().take() {
            link.close()
        }
        // The last view must still release its stream after an interrupted
        // operation. Only the matching actor may decide when it can park
        // and retire; never reuse or clear a poisoned manager.
        let mgr = self.core.manager.lock().unwrap_or_else(|e| e.into_inner());
        let Ok(mut streams) = self.core.streams.lock() else {
            return;
        };
        if let Some(stream) = streams.get_mut(&self.instance) {
            stream.views -= 1;
            if stream.views == 0 {
                streams.remove(&self.instance);
                if let Some(h) = mgr
                    .handles
                    .get(&self.id())
                    .filter(|h| h.lifecycle.instance() == self.instance)
                {
                    h.lifecycle.park();
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn core(dir: &std::path::Path, name: &str) -> Arc<WorkspaceCore> {
        let root = dir.join(name);
        std::fs::create_dir_all(&root).unwrap();
        WorkspaceCore::start(
            root,
            agent_paths::AppPaths::new(dir.join("config"), dir.join("data"), ".husk"),
        )
        .unwrap()
    }
    #[test]
    fn shutdown_probe_never_waits_behind_an_in_progress_workspace_write() {
        use std::time::{Duration, Instant};
        let tmp = tempfile::tempdir().unwrap();
        let ws = core(tmp.path(), "busy");
        let hold = ws.manager.lock().unwrap();
        let (send, receive) = std::sync::mpsc::channel();
        let target = ws.clone();
        let check = std::thread::spawn(move || {
            let blocked = !target.idle() && !target.blockers().is_empty();
            let frozen = target.freeze(Instant::now() + Duration::from_millis(100));
            let _ = send.send(blocked && frozen.is_err());
        });
        let outcome = receive.recv_timeout(Duration::from_secs(2));
        drop(hold);
        check.join().unwrap();
        assert_eq!(outcome, Ok(true));
        assert!(ws.idle());
    }

    #[test]
    fn a_failed_manager_can_retire_only_after_the_last_view_and_runtime_leave() {
        use std::time::{Duration, Instant};
        let tmp = tempfile::tempdir().unwrap();
        let ws = core(tmp.path(), "retire");
        let view = ws.select(None).unwrap();
        view.wait_for_settings().unwrap();
        let manager = ws.desktop_manager();
        let id = view.id();
        assert!(std::thread::spawn(move || {
            // A failed manager cannot receive the final idle notification.
            let mut guard = manager.lock().unwrap();
            guard.handles.get_mut(&id).unwrap().running = true;
            panic!("interrupted workspace operation");
        })
        .join()
        .is_err());
        assert!(!ws.can_release());
        let fence = ws.runtime_lifetime.clone();
        drop(view);
        assert!(!ws.can_release());
        drop(fence);
        let until = Instant::now() + Duration::from_secs(5);
        while !ws.can_release() {
            assert!(Instant::now() < until, "workspace never released");
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(ws.manager.is_poisoned());
    }

    #[test]
    fn window_prompt_waits_for_queued_status_then_admits_once() {
        use crate::code_mode::HostExecutionAction;
        use std::time::{Duration, Instant};
        let tmp = tempfile::tempdir().unwrap();
        let ws = core(tmp.path(), "probe");
        let view = ws.attach(None).unwrap();
        let id = view.id();
        view.wait_for_settings().unwrap();
        // Hold the command pump so the status query cannot finish before
        // the foreground request reaches the admission gate.
        let frozen = ws.freeze(Instant::now() + Duration::from_secs(3)).unwrap();
        let (lifecycle, probe) = {
            let mgr = ws.manager.lock().unwrap();
            let probe = mgr
                .begin_execution_request(&view.target.root, id, HostExecutionAction::Status)
                .unwrap();
            (mgr.handles[&id].lifecycle.clone(), probe)
        };
        let submit = move || {
            view.window_command(
                UiCommand::Prompt {
                    text: "/diff".into(),
                },
                "after-probe",
                "generation",
                "test-window".into(),
            )
        };
        std::thread::scope(|scope| {
            let pending = scope.spawn(&submit);
            let deadline = Instant::now() + Duration::from_secs(2);
            while lifecycle.admissions.try_lock().is_ok() {
                assert!(!pending.is_finished() && Instant::now() < deadline);
                std::thread::yield_now();
            }
            drop(frozen);
            probe.blocking_recv().unwrap().unwrap();
            let first = pending.join().unwrap().unwrap();
            assert_eq!(submit().unwrap()["turn"], first["turn"]);
        });
    }

    #[test]
    fn views_route_controls_independently_and_reject_stale_instances() {
        let tmp = tempfile::tempdir().unwrap();
        let a = core(tmp.path(), "a");
        let b = core(tmp.path(), "b");
        let first = a.attach(None).unwrap();
        let second = a.attach(None).unwrap();
        let other = b.attach(None).unwrap();
        assert_eq!(first.id(), other.id());
        assert_ne!(first.id(), second.id());
        let shared = a.attach(Some(first.id())).unwrap();
        assert_eq!(shared.instance(), first.instance());
        let tx = a.manager.lock().unwrap().handles[&first.id()]
            .cmd_tx
            .clone();
        let _reservation = tx.try_reserve().unwrap();
        // Admission and a window polling for readiness must agree even
        // before the actor has emitted its first StateChanged event.
        assert_eq!(
            a.manager.lock().unwrap().stream_status(first.id()).unwrap()["running"],
            true
        );
        assert_eq!(
            shared
                .submit(UiCommand::Prompt {
                    text: "busy".into()
                })
                .unwrap_err(),
            "session busy"
        );
        shared.submit(UiCommand::Cancel).unwrap();
        assert!(!b.manager.lock().unwrap().handles[&other.id()].cancelled());
        let mgr = a.manager.lock().unwrap();
        assert_ne!(mgr.active_id, first.id());
        assert!(mgr.handles[&first.id()].cancelled());
        assert!(!mgr.handles[&second.id()].cancelled());
        drop(mgr);
        assert!(SessionManager::submit_checked(
            &a.manager,
            &first.target,
            Some(second.instance()),
            UiCommand::Cancel
        )
        .is_err());
        assert!(SessionManager::submit(&a.manager, &first.target, UiCommand::Cancel).is_err());
        assert!(a
            .sessions()
            .unwrap()
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["id"] == second.id()));
    }

    #[test]
    fn conflict_resolution_waits_for_reserved_commands_and_admission() {
        let tmp = tempfile::tempdir().unwrap();
        let workspace = core(tmp.path(), "conflicted");
        let view = workspace.attach(None).unwrap();
        let (commands, steer, lifecycle) = {
            let mgr = workspace.manager.lock().unwrap();
            let h = &mgr.handles[&view.id()];
            (h.cmd_tx.clone(), h.steer_tx.clone(), h.lifecycle.clone())
        };
        lifecycle.conflict(Vec::new());
        let command = commands.try_reserve().unwrap();
        assert!(view.resolve_conflict(false).is_err());
        drop(command);
        let insert = steer.try_reserve().unwrap();
        assert!(view.resolve_conflict(true).is_err());
        drop(insert);
        let admission = lifecycle.admissions.lock().unwrap();
        assert!(view.resolve_conflict(false).is_err());
        drop(admission);
        let next = view.resolve_conflict(false).unwrap();
        assert_ne!(next.instance(), view.instance());
        assert!(view.submit(UiCommand::Cancel).is_err());
        assert!(view.resolve_conflict(false).is_err());
        assert!(next.resolve_conflict(true).is_err());
    }

    #[test]
    fn queue_edits_follow_the_binding_and_detect_stale_writes() {
        let tmp = tempfile::tempdir().unwrap();
        let core = core(tmp.path(), "queue");
        let first = core.attach(None).unwrap();
        let shared = core.attach(Some(first.id())).unwrap();
        let other = core.attach(None).unwrap();
        let edit = || UiCommand::SetQueued {
            expected: vec![],
            items: vec!["/diff".into()],
        };
        first.submit(edit()).unwrap();
        assert!(shared.submit(edit()).is_err());
        let mgr = core.manager.lock().unwrap();
        assert_eq!(
            mgr.store.meta(first.id()).unwrap().queued_prompts,
            ["/diff"]
        );
        assert_eq!(mgr.active_id, 0);
        assert!(mgr
            .store
            .meta(other.id())
            .unwrap()
            .queued_prompts
            .is_empty());
    }

    #[test]
    fn deleted_sessions_reject_stale_views_and_queued_sessions_are_protected() {
        let tmp = tempfile::tempdir().unwrap();
        let workspace = core(tmp.path(), "edits");
        let a = workspace.attach(None).unwrap();
        let b = workspace.attach(Some(a.id())).unwrap();
        a.edit("rename", "first").unwrap();
        assert_eq!(workspace.sessions().unwrap()[0]["title"], "first");
        a.edit("delete", "").unwrap();
        assert!(b.edit("rename", "resurrect").is_err());
        assert!(workspace.attach(Some(a.id())).is_err());
        assert_eq!(workspace.sessions().unwrap(), json!([]));
        let queued = workspace.attach(None).unwrap();
        queued
            .submit(UiCommand::SetQueued {
                expected: vec![],
                items: vec!["later".into()],
            })
            .unwrap();
        assert!(queued.edit("delete", "").is_err());
    }

    #[test]
    fn slow_subscriber_only_lags_its_own_view() {
        let tmp = tempfile::tempdir().unwrap();
        let a = core(tmp.path(), "events");
        let mut slow = a.attach(None).unwrap();
        let mut fast = a.attach(Some(slow.id())).unwrap();
        let mut other = a.attach(None).unwrap();
        let streams = a.streams.lock().unwrap();
        let tx = &streams[&slow.instance()].tx;
        while fast.events.try_recv().is_ok() {}
        while other.events.try_recv().is_ok() {}
        for n in 0..256 {
            tx.send(Arc::new(json!(n))).unwrap();
            assert_eq!(*fast.events.try_recv().unwrap(), json!(n));
        }
        assert!(matches!(
            slow.events.try_recv(),
            Err(broadcast::error::TryRecvError::Lagged(_))
        ));
        assert!(other.events.is_empty());
    }
}
