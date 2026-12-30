use super::{SessionEvent, SessionHandle, SessionManager};
use crate::command::{SessionTarget, UiCommand};
use crate::commands::CommandRegistry;
use agent_ipc::UiEvent;
use agent_kernel::permissions::PermissionGate;
use agent_kernel::tools::{delegate, registry::ToolVerdict};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};

impl SessionHandle {
    /// The event relay may already have published Idle while the actor still
    /// owns the command, commits a checkpoint or hands off a queued prompt.
    /// Keep the two submission paths and the window snapshot consistent.
    pub(super) fn busy_for_turn(&self) -> bool {
        self.running
            || self.lifecycle.settling.load(Ordering::Acquire)
            || !self
                .lifecycle
                .idle(|| self.cmd_tx.capacity() == self.cmd_tx.max_capacity())
    }

    pub fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Acquire)
    }

    pub(super) fn parent_approval(&self) -> Option<UiEvent> {
        self.lifecycle
            .plugin_approval
            .pending()
            .or_else(|| self.approvals.pending())
    }

    pub fn pending_interactions(&self) -> (Vec<UiEvent>, Option<UiEvent>, Option<UiEvent>) {
        (
            delegate::pending_child_approvals(self.child_owner),
            self.parent_approval(),
            self.ask.pending_question(),
        )
    }
}

impl SessionManager {
    pub async fn control_job(
        state: &Mutex<Self>,
        target: &SessionTarget,
        job: &str,
        action: &str,
    ) -> Result<serde_json::Value, String> {
        let reg = {
            let mgr = state.lock().map_err(|e| e.to_string())?;
            if action == "remove" {
                if let Some(jobs) = mgr.remove_bg_record(&target.root, target.id, job) {
                    return Ok(jobs);
                }
            }
            mgr.bg_registry(&target.root, target.id)
                .ok_or("会话未运行")?
        };
        match action {
            "kill" => reg.kill(job).await?,
            "pause" => reg.set_paused(job, true)?,
            "resume" => reg.set_paused(job, false)?,
            "remove" => reg.remove(job)?,
            _ => return Err(format!("bg_control: unknown action {action:?}")),
        }
        let mgr = state.lock().map_err(|e| e.to_string())?;
        Ok(mgr.bg_jobs_for_display(&target.root, target.id))
    }

    /// Admit a command to the selected instance or deliver a control directly.
    pub fn submit(
        state: &Mutex<Self>,
        target: &SessionTarget,
        cmd: UiCommand,
    ) -> Result<(), String> {
        Self::submit_checked(state, target, None, cmd)
    }

    pub(super) fn submit_checked(
        state: &Mutex<Self>,
        target: &SessionTarget,
        instance: Option<u64>,
        cmd: UiCommand,
    ) -> Result<(), String> {
        let mgr = state.lock().map_err(|e| e.to_string())?;
        let id = if instance.is_some() {
            target.id
        } else {
            mgr.active_id
        };
        if !mgr.workspace_active || !target.matches(&mgr.workspace_root, id) {
            return Err("当前会话已切换，请确认目标会话后重新发送".into());
        }
        let h = mgr.handles.get(&id).ok_or("no active session")?;
        if let Some(expected) = instance {
            if h.lifecycle.instance() != expected {
                return Err("stale session instance".into());
            }
            if matches!(
                cmd,
                UiCommand::Internal(crate::command::Internal::DevicePrompt { .. })
                    | UiCommand::Prompt { .. }
                    | UiCommand::Retry
                    | UiCommand::UndoLastTurn
            ) && h.busy_for_turn()
            {
                return Err("session busy".into());
            }
        }
        if h.cmd_tx.is_closed() || !h.lifecycle.live() {
            return Err("会话已关闭".into());
        }
        if h.lifecycle.conflicted()
            && matches!(
                cmd,
                UiCommand::Internal(crate::command::Internal::DevicePrompt { .. })
                    | UiCommand::Prompt { .. }
                    | UiCommand::Retry
                    | UiCommand::UndoLastTurn
                    | UiCommand::Steer { .. }
                    | UiCommand::Enqueue { .. }
                    | UiCommand::SetQueued { .. }
                    | UiCommand::SetQueuedAt { .. }
            )
        {
            return Err("历史已变更，请先保留本地副本或重新加载会话".into());
        }
        if matches!(
            &cmd,
            UiCommand::Cancel
                | UiCommand::SetPermissionMode { .. }
                | UiCommand::SetAgentMode { .. }
                | UiCommand::RevokeSessionTool { .. }
        ) {
            h.lifecycle.devices.revoke();
        }
        match cmd {
            UiCommand::Enqueue { .. }
            | UiCommand::SetQueued { .. }
            | UiCommand::SetQueuedAt { .. } => {
                let commit = mgr.prepare_queue_edit(h, cmd)?;
                drop(mgr);
                commit()
            }
            UiCommand::Cancel => {
                h.cancel.store(true, Ordering::Release);
                h.background_cancel.store(true, Ordering::Release);
                delegate::abort_children(h.child_owner);
                Ok(())
            }
            UiCommand::Steer { text } => {
                if !CommandRegistry::can_steer(&text) {
                    return Err("指令不能插入当前回合".into());
                }
                h.steer_tx.try_send(text).map_err(|e| e.to_string())
            }
            UiCommand::PromoteQueued { .. } => Err("提升队列消息需要请求编号".into()),
            UiCommand::SteerChild { child_id, text } => {
                if !CommandRegistry::can_steer(&text) {
                    return Err("指令不能插入子代理回合".into());
                }
                delegate::steer_child(h.child_owner, child_id, text)
            }
            UiCommand::StopChild { child_id } => delegate::abort_child(h.child_owner, child_id)
                .then_some(())
                .ok_or_else(|| format!("子代理 #{child_id} 已结束")),
            UiCommand::StopChildren => {
                delegate::abort_children(h.child_owner);
                Ok(())
            }
            UiCommand::ChildDecision {
                child_id,
                request_id,
                approved,
                action,
            } => {
                let owner = h.child_owner;
                drop(mgr);
                delegate::deliver_child_decision(owner, child_id, request_id, approved, action)
                    .then_some(())
                    .ok_or_else(|| format!("子代理审批 #{request_id} 已失效"))
            }
            UiCommand::ToolDecision {
                request_id,
                approved,
                action,
            } => {
                if let Some(result) =
                    h.lifecycle
                        .plugin_approval
                        .decide(request_id, approved, action.as_deref())
                {
                    return result;
                }
                let inbox = h.approvals.clone();
                drop(mgr);
                inbox.deliver(request_id, ToolVerdict { approved, action }, None)
            }
            UiCommand::ApproveSessionTool {
                request_id,
                tool_name,
            } => {
                let inbox = h.approvals.clone();
                drop(mgr);
                inbox.deliver(
                    request_id,
                    ToolVerdict {
                        approved: true,
                        action: None,
                    },
                    Some(tool_name),
                )
            }
            UiCommand::AnswerQuestion { request_id, answer } => {
                let (ask, ui) = (h.ask.clone(), h.ui.clone());
                drop(mgr);
                if !ask.answer(request_id, answer) {
                    return Err(format!("问题 #{request_id} 已失效或已回答"));
                }
                let _ = ui.send(UiEvent::QuestionAnswered { request_id });
                Ok(())
            }
            UiCommand::RevokeSessionTool { tool_name } => {
                h.permissions
                    .write()
                    .map_err(|e| e.to_string())?
                    .revoke_grants(&tool_name);
                let _ = h.ui.send(UiEvent::SessionToolWhitelisted {
                    tool_name,
                    stopped: true,
                });
                Ok(())
            }
            UiCommand::Internal(crate::command::Internal::Freeze(_))
            | UiCommand::Internal(crate::command::Internal::SettingsApplied(_))
            | UiCommand::Internal(crate::command::Internal::HostExecution(_))
            | UiCommand::Internal(crate::command::Internal::Admitted { .. })
            | UiCommand::Internal(crate::command::Internal::SetFastMode)
            | UiCommand::Internal(crate::command::Internal::PersistPermissionMode)
            | UiCommand::Internal(crate::command::Internal::DrainQueue) => {
                Err("该命令仅限宿主内部使用".into())
            }
            _ => mgr.submit_to_actor(h, cmd),
        }
    }

    fn submit_to_actor(&self, h: &SessionHandle, cmd: UiCommand) -> Result<(), String> {
        match &cmd {
            UiCommand::Prompt { text }
                if h.running && CommandRegistry::requires_confirmation(text) =>
            {
                return Err("请在回合结束后确认清空或撤销".into());
            }
            UiCommand::SetAgentMode { mode } => {
                let normalized = crate::mode::AgentMode::from_str(mode).as_str();
                let is_office = crate::office::is_office_root(&self.workspace_root);
                if is_office && normalized != "office" {
                    return Err("工作模式不支持切换代理模式".into());
                }
                if !is_office && normalized == "office" {
                    return Err("请在侧栏切换到工作模式".into());
                }
                if h.code_mode
                    .as_ref()
                    .is_some_and(|h| h.has_unresolved_view())
                {
                    return Err("请先处理待发布的工作区变更，再切换模式。".into());
                }
            }
            _ => {}
        }
        // A failed reservation must leave both the live slots and persisted mode intact.
        let permit = h.cmd_tx.try_reserve().map_err(|e| e.to_string())?;
        match &cmd {
            UiCommand::SetPermissionMode { mode } => {
                let next = crate::prefs::parse_permission_mode(mode)?;
                let mut gate = h.permissions.write().map_err(|e| e.to_string())?;
                let revoked = gate.mode() != next && gate.revoke_grants("computer");
                gate.set_mode(next);
                drop(gate);
                if revoked {
                    let _ = h.ui.send(UiEvent::SessionToolWhitelisted {
                        tool_name: "computer".into(),
                        stopped: true,
                    });
                }
                // An older queued mode must never undo a more recent restriction.
                permit.send(UiCommand::Internal(
                    crate::command::Internal::PersistPermissionMode,
                ));
                return Ok(());
            }
            UiCommand::SetAgentMode { mode } => {
                *h.agent_mode.write().map_err(|e| e.to_string())? =
                    crate::mode::AgentMode::from_str(mode).as_str().to_string();
            }
            _ => {}
        }
        if let UiCommand::Internal(crate::command::Internal::DevicePrompt { link, .. }) = &cmd {
            h.lifecycle.devices.bind(link.clone());
        }
        permit.send(cmd);
        Ok(())
    }
}

impl SessionEvent {
    /// Apply live sidebar state to the producer before the shell publishes it.
    pub fn apply(&self, state: &Mutex<SessionManager>) -> bool {
        if !self.attached() {
            return false;
        }
        let cleared =
            matches!(&self.event, UiEvent::Custom { kind, .. } if kind == "husk:history_cleared");
        if !cleared
            && !matches!(
                &self.event,
                UiEvent::StateChanged(_) | UiEvent::AssistantMessage(_)
            )
        {
            return true;
        }
        let Ok(mut mgr) = state.lock() else {
            return false;
        };
        let Some(h) = mgr
            .handle_mut_at(&self.root, self.id)
            .filter(|h| h.child_owner == self.owner)
        else {
            return false;
        };
        match &self.event {
            UiEvent::StateChanged(s) => {
                if h.running && !s.is_active() {
                    h.lifecycle.terminal_event();
                }
                h.running = s.is_active();
                h.lifecycle.compacting.store(
                    matches!(s, agent_ipc::AgentState::Compacting),
                    Ordering::Release,
                );
            }
            UiEvent::AssistantMessage(t) => h.preview = t.chars().take(60).collect(),
            _ if cleared => h.preview.clear(),
            _ => {}
        }
        true
    }
}

/// Stop handles belong to the granted instance, even when its workspace is parked.
#[derive(Clone)]
pub struct Controlled {
    owner: delegate::ChildOwner,
    cancel: Arc<AtomicBool>,
    permissions: Arc<RwLock<PermissionGate>>,
    ui: agent_kernel::channels::UiSink,
}

impl Controlled {
    pub(crate) fn new(
        owner: delegate::ChildOwner,
        cancel: Arc<AtomicBool>,
        permissions: Arc<RwLock<PermissionGate>>,
        ui: agent_kernel::channels::UiSink,
    ) -> Self {
        Self {
            owner,
            cancel,
            permissions,
            ui,
        }
    }

    pub fn of(h: &SessionHandle) -> Self {
        Self::new(
            h.child_owner,
            h.cancel.clone(),
            h.permissions.clone(),
            h.ui.clone(),
        )
    }

    pub(crate) fn automatic_observation(&self) -> bool {
        !self.cancel.load(Ordering::Acquire)
            && self
                .permissions
                .read()
                .is_ok_and(|gate| crate::desktop::automatic_observation(&gate))
    }

    // A change during the cursor preview invalidates the approved dispatch.
    pub(crate) fn input_permission(
        &self,
        action: &str,
        observation: Option<(&str, bool)>,
    ) -> Option<(agent_kernel::permissions::PermissionMode, bool)> {
        if self.cancel.load(Ordering::Acquire) {
            return None;
        }
        let gate = self.permissions.read().ok()?;
        crate::desktop::input_permission(&gate, action, observation)
    }

    pub fn is(&self, owner: delegate::ChildOwner) -> bool {
        self.owner == owner
    }

    pub fn stop(self) {
        self.permissions
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .revoke_grants("computer");
        self.cancel.store(true, Ordering::Release);
        let _ = self.ui.send(UiEvent::SessionToolWhitelisted {
            tool_name: "computer".into(),
            stopped: true,
        });
    }
}

#[cfg(test)]
#[test]
fn tightening_permissions_revokes_desktop_access_and_stale_commands_cannot_restore_it() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("root");
    std::fs::create_dir(&root).unwrap();
    let paths =
        agent_paths::AppPaths::new(tmp.path().join("config"), tmp.path().join("data"), ".husk");
    let (mgr, _events) = SessionManager::spawn_at(Some(root), paths).unwrap();
    let target = SessionTarget {
        root: mgr.workspace_root.to_string_lossy().into_owned(),
        id: mgr.active_id,
    };
    let permissions = mgr.active().unwrap().permissions.clone();
    let state = Mutex::new(mgr);
    let switch = |mode: &str| {
        SessionManager::submit(
            &state,
            &target,
            UiCommand::SetPermissionMode { mode: mode.into() },
        )
    };
    switch("auto").unwrap();
    permissions
        .write()
        .unwrap()
        .allow_tool_for_session("computer");
    switch("dontAsk").unwrap();
    assert!(switch("unsupported").is_err());
    let mut gate = permissions.write().unwrap();
    assert_eq!(gate.mode().as_str(), "dontAsk");
    assert!(!gate.revoke_grants("computer"));
}

#[cfg(test)]
#[test]
fn full_mailbox_rejects_live_changes_but_allows_instance_controls() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("workspace");
    std::fs::create_dir(&root).unwrap();
    let paths =
        agent_paths::AppPaths::new(tmp.path().join("config"), tmp.path().join("data"), ".husk");
    let (mgr, _events) = SessionManager::spawn_at(Some(root), paths).unwrap();
    let target = SessionTarget {
        root: mgr.workspace_root.to_string_lossy().into_owned(),
        id: mgr.active_id,
    };
    let h = mgr.active().unwrap();
    let tx = h.cmd_tx.clone();
    let permits = tx.try_reserve_many(tx.max_capacity()).unwrap();
    let model = h.model.read().unwrap().clone();
    let agent_mode = h.agent_mode.read().unwrap().clone();
    let permission = h.permissions.read().unwrap().mode();
    let overlay = Controlled::of(h);
    let old = h.cancel.clone();
    let state = Mutex::new(mgr);
    let submit = |cmd| SessionManager::submit(&state, &target, cmd);
    // A full mailbox cannot drop the saved threshold.
    state.lock().unwrap().broadcast_compact_at(0.7);
    assert_eq!(
        *state
            .lock()
            .unwrap()
            .active()
            .unwrap()
            .compact_at
            .read()
            .unwrap(),
        0.7
    );
    for cmd in [
        UiCommand::SetModel {
            provider: "other".into(),
            model: "other".into(),
        },
        UiCommand::SetAgentMode {
            mode: "plan".into(),
        },
        UiCommand::SetPermissionMode {
            mode: "auto".into(),
        },
    ] {
        assert!(submit(cmd).unwrap_err().contains("capacity"));
    }
    assert!(submit(UiCommand::AnswerQuestion {
        request_id: 7,
        answer: "stale".into()
    })
    .unwrap_err()
    .contains("已失效"));
    assert!(submit(UiCommand::ToolDecision {
        request_id: 7,
        approved: true,
        action: None
    })
    .unwrap_err()
    .contains("已失效"));
    submit(UiCommand::Cancel).unwrap();
    {
        let mgr = state.lock().unwrap();
        let h = mgr.active().unwrap();
        assert_eq!(*h.model.read().unwrap(), model);
        assert_eq!(*h.agent_mode.read().unwrap(), agent_mode);
        assert_eq!(h.permissions.read().unwrap().mode(), permission);
        assert!(h.cancelled());
        mgr.store.set_pinned(target.id, true).unwrap();
    }
    state.lock().unwrap().new_session().unwrap();
    old.store(false, Ordering::Release);
    overlay.stop();
    assert!(old.load(Ordering::Acquire));
    assert!(!state.lock().unwrap().active().unwrap().cancelled());
    assert!(submit(UiCommand::Cancel).is_err());
    drop(permits);
}

#[cfg(test)]
#[test]
fn queue_admission_publishes_only_committed_items() {
    use std::sync::{Arc, Mutex};
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("workspace");
    std::fs::create_dir(&root).unwrap();
    let paths =
        agent_paths::AppPaths::new(dir.path().join("config"), dir.path().join("data"), ".husk");
    let (mgr, mut rx) = SessionManager::spawn_at(Some(root), paths).unwrap();
    let id = mgr.active_id;
    let root = mgr.workspace_root.to_string_lossy().into_owned();
    let store = mgr.active_store().unwrap();
    let handle = mgr.active().unwrap();
    let tx = handle.cmd_tx.clone();
    let queue = handle.queue.clone();
    let ui = handle.ui.clone();
    let kernel = Arc::new(Mutex::new(mgr));
    let target = SessionTarget { root, id };
    let enqueue = || {
        SessionManager::submit(
            &kernel,
            &target,
            UiCommand::Enqueue {
                text: "/diff".into(),
            },
        )
    };
    let permits = tx.try_reserve_many(tx.max_capacity()).unwrap();
    assert!(enqueue().is_err());
    assert!(queue.lock().unwrap().is_empty());
    assert!(store.meta(id).unwrap().queued_prompts.is_empty());
    drop(permits);

    // The local command exercises the real drain without a provider.
    enqueue().unwrap();
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    let mut next_event = || {
        rt.block_on(async {
            tokio::time::timeout(std::time::Duration::from_secs(3), rx.recv()).await
        })
        .unwrap()
        .unwrap()
        .event
    };
    for expected in [vec!["/diff"], vec![]] {
        loop {
            if let UiEvent::QueuedPrompts { items } = next_event() {
                assert_eq!(items, expected);
                break;
            }
        }
    }
    assert!(store.meta(id).unwrap().queued_prompts.is_empty());
    let stale = SessionManager::submit(
        &kernel,
        &target,
        UiCommand::SetQueued {
            expected: vec!["/diff".into()],
            items: vec!["stale".into()],
        },
    );
    assert!(stale.is_err());
    kernel.lock().unwrap().handle_mut(id).unwrap().cmd_tx = tokio::sync::mpsc::channel(1).0;
    assert!(enqueue().is_err());
    assert!(store.meta(id).unwrap().queued_prompts.is_empty());
    kernel.lock().unwrap().handle_mut(id).unwrap().cmd_tx = tx.clone();
    // The empty queue event reports a claim, not its completion. Wait for
    // the actor to finish /diff before exercising deletion and stale writes.
    let (reply, ready) = std::sync::mpsc::sync_channel(1);
    tx.try_send(UiCommand::Internal(crate::command::Internal::Freeze(reply)))
        .unwrap();
    let frozen = ready
        .recv_timeout(std::time::Duration::from_secs(3))
        .unwrap()
        .unwrap();
    assert!(store.meta(id).unwrap().queue_claim.is_none());
    drop(frozen);
    store.remove(id).unwrap();
    assert!(enqueue().is_err());
    assert_eq!(tx.capacity(), tx.max_capacity());
    assert!(queue.lock().unwrap().is_empty());
    ui.send(UiEvent::SystemMessage("queue barrier".into()))
        .unwrap();
    loop {
        match next_event() {
            UiEvent::SystemMessage(msg) if msg == "queue barrier" => break,
            UiEvent::QueuedPrompts { .. } => panic!("rejected write was echoed"),
            _ => {}
        }
    }
}

#[cfg(test)]
#[test]
fn office_and_project_mode_invariants_reject_cross_mode_switches() {
    let tmp = tempfile::tempdir().unwrap();
    let project = tmp.path().join("project");
    std::fs::create_dir(&project).unwrap();
    let paths =
        agent_paths::AppPaths::new(tmp.path().join("config"), tmp.path().join("data"), ".husk");
    let (mgr, _events) = SessionManager::spawn_at(Some(project), paths).unwrap();
    let proj_target = SessionTarget {
        root: mgr.workspace_root.to_string_lossy().into_owned(),
        id: mgr.active_id,
    };
    let office_dir = crate::office::office_root().unwrap();
    let state = Mutex::new(mgr);

    // Regular project rejects switching into `office`.
    let err = SessionManager::submit(
        &state,
        &proj_target,
        UiCommand::SetAgentMode {
            mode: "office".into(),
        },
    )
    .unwrap_err();
    assert!(err.contains("工作模式"), "{err}");
    assert_eq!(
        *state
            .lock()
            .unwrap()
            .active()
            .unwrap()
            .agent_mode
            .read()
            .unwrap(),
        "build"
    );

    // Switch to office workspace: rejects switching out of `office`.
    state.lock().unwrap().switch_workspace(office_dir).unwrap();
    let office_target = {
        let m = state.lock().unwrap();
        SessionTarget {
            root: m.workspace_root.to_string_lossy().into_owned(),
            id: m.active_id,
        }
    };
    for other in ["build", "plan", "goal"] {
        let err = SessionManager::submit(
            &state,
            &office_target,
            UiCommand::SetAgentMode { mode: other.into() },
        )
        .unwrap_err();
        assert!(err.contains("工作模式"), "{other}: {err}");
        assert_eq!(
            *state
                .lock()
                .unwrap()
                .active()
                .unwrap()
                .agent_mode
                .read()
                .unwrap(),
            "office"
        );
    }
}
