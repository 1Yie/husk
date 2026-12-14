//! `agent_cmd` — the single invoke for all `UiCommand`s.
//!
//! One command, the enum carries the intent. `Cancel`, `Steer` and `ToolDecision`
//! bypass the command pump (direct flag / channel) so they are not queued behind a
//! running turn.

use agent_ipc::UiEvent;
use husk_host::command::UiCommand;
use tauri::State;

use crate::kernel::KernelState;

async fn execution_control(
    state: &State<'_, KernelState>,
    root: String,
    session_id: i64,
    action: husk_host::code_mode::HostExecutionAction,
) -> Result<serde_json::Value, String> {
    let reply = {
        let mgr = state.0.lock().map_err(|e| e.to_string())?;
        mgr.begin_execution_request(&root, session_id, action)?
    };
    tokio::time::timeout(std::time::Duration::from_secs(30), reply)
        .await
        .map_err(|_| "execution control remains pending; query the owning session".to_string())?
        .map_err(|_| "session closed before execution control completed".to_string())?
}

#[tauri::command]
pub async fn code_mode_state(
    state: State<'_, KernelState>,
    root: String,
    session_id: i64,
) -> Result<serde_json::Value, String> {
    execution_control(
        &state,
        root,
        session_id,
        husk_host::code_mode::HostExecutionAction::Status,
    )
    .await
}

#[tauri::command]
pub async fn execution_strategy_set(
    state: State<'_, KernelState>,
    root: String,
    session_id: i64,
    execution_strategy: String,
) -> Result<serde_json::Value, String> {
    let strategy = husk_host::code_mode::ExecutionStrategy::parse(&execution_strategy)
        .map_err(|e| e.to_string())?;
    execution_control(
        &state,
        root,
        session_id,
        husk_host::code_mode::HostExecutionAction::SetStrategy(strategy),
    )
    .await
}

#[tauri::command]
pub async fn code_mode_resolve(
    state: State<'_, KernelState>,
    root: String,
    session_id: i64,
    view_id: String,
    revision: u64,
    decision: husk_host::code_mode::UserPublicationDecision,
) -> Result<serde_json::Value, String> {
    execution_control(
        &state,
        root,
        session_id,
        husk_host::code_mode::HostExecutionAction::Resolve {
            view_id,
            revision,
            decision,
        },
    )
    .await
}

#[tauri::command]
pub fn execution_strategy_default_set(
    execution_strategy: String,
) -> Result<serde_json::Value, String> {
    husk_host::code_mode::ExecutionStrategy::parse(&execution_strategy)
        .map_err(|e| e.to_string())?;
    let mut defaults = husk_host::prefs::load_default_preferences();
    defaults.execution_strategy = execution_strategy;
    husk_host::prefs::save_default_preferences(&defaults).map_err(|e| e.to_string())?;
    serde_json::to_value(defaults).map_err(|e| e.to_string())
}

/// `paste_clipboard` — read the *system* clipboard from Rust, for the composer's
/// Ctrl+V and its context menu.
///
/// WebKitGTK's own `paste` event is not a dependable carrier for images: pasting
/// into a plain `<textarea>` can deliver no `clipboardData` at all. The bytes are
/// reachable here regardless.
///
/// `kind` = `"image"` (default) stages the clipboard image as an attachment;
/// `"text"` returns the clipboard string. An image-less clipboard is `null`, not an
/// error — the caller then leaves the browser's own paste alone.
///
/// `async` so `read_image` does not run on the main thread (arboard can deadlock on
/// Linux when the clipboard holds data this app copied).
#[tauri::command]
pub async fn paste_clipboard(
    app: tauri::AppHandle,
    state: State<'_, KernelState>,
    kind: String,
) -> Result<serde_json::Value, String> {
    use tauri_plugin_clipboard_manager::ClipboardExt;
    let clipboard = app.clipboard();

    if kind == "text" {
        return Ok(match clipboard.read_text() {
            Ok(text) if !text.is_empty() => serde_json::json!({ "kind": "text", "text": text }),
            _ => serde_json::Value::Null,
        });
    }

    let Ok(image) = clipboard.read_image() else {
        return Ok(serde_json::Value::Null);
    };
    let (width, height) = (image.width(), image.height());
    if width == 0 || height == 0 {
        return Ok(serde_json::Value::Null);
    }
    let png = crate::ipc::sessions::encode_png(image.rgba(), width, height)?;
    // Lock only long enough to copy the root — never across the clipboard or
    // file work above.
    let root = {
        let mgr = state.0.lock().map_err(|e| e.to_string())?;
        mgr.workspace_root.clone()
    };
    if root.as_os_str().is_empty() {
        return Err("没有打开的工作区".into());
    }
    crate::ipc::sessions::stage_clipboard_image(&png, &root)
}

/// `get_ui_stats` — delivery counters for every live session's UI event
/// queue. The status chip reads them so a lagging consumer (dropped deltas,
/// deepening queue) is visible instead of silent. Control events are never
/// dropped, so `dropped > 0` always means *text* was lost.
#[tauri::command]
pub async fn get_ui_stats(
    state: State<'_, KernelState>,
) -> Result<agent_kernel::channels::UiStatsSnapshot, String> {
    // The StreamHealth chip polls this on an interval — a SYNC command waits
    // on the main thread while a worker holds the manager through an MCP
    // handshake, freezing the UI. Same `spawn_blocking` rule as
    // `agent_session`.
    let kernel = state.inner().0.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let mgr = kernel.lock().map_err(|e| e.to_string())?;
        Ok(mgr.ui_stats())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[derive(serde::Deserialize)]
pub struct SessionTarget {
    root: String,
    id: i64,
}

fn check_recipient(
    cmd: &UiCommand,
    target: Option<&SessionTarget>,
    root: &std::path::Path,
    id: i64,
) -> Result<(), String> {
    if matches!(
        cmd,
        UiCommand::Prompt { .. }
            | UiCommand::Steer { .. }
            | UiCommand::SteerChild { .. }
            | UiCommand::Enqueue { .. }
            | UiCommand::SetQueued { .. }
    ) && !target.is_some_and(|t| {
        id > 0 && t.id == id && super::sessions::workspace_paths_match(&t.root, root)
    }) {
        return Err("当前会话已切换，请确认目标会话后重新发送".into());
    }
    Ok(())
}

#[cfg(test)]
#[test]
fn submissions_require_the_active_workspace_and_session() {
    let root = std::path::Path::new("/project-a");
    let target = SessionTarget {
        root: "/project-a".into(),
        id: 7,
    };
    for cmd in [
        UiCommand::Prompt { text: "p".into() },
        UiCommand::Steer { text: "s".into() },
        UiCommand::SteerChild {
            child_id: 2,
            text: "c".into(),
        },
        UiCommand::Enqueue { text: "q".into() },
        UiCommand::SetQueued { items: vec![] },
    ] {
        assert!(check_recipient(&cmd, None, root, 7).is_err());
        assert!(check_recipient(&cmd, Some(&target), root, 8).is_err());
        assert!(
            check_recipient(&cmd, Some(&target), std::path::Path::new("/project-b"), 7).is_err()
        );
        check_recipient(&cmd, Some(&target), root, 7).unwrap();
    }
    check_recipient(&UiCommand::Cancel, None, root, 7).unwrap();
}

#[tauri::command]
pub async fn agent_cmd(
    state: State<'_, KernelState>,
    cmd: UiCommand,
    target: Option<SessionTarget>,
) -> Result<(), String> {
    // Sync commands run on the main thread — locking the manager here while a
    // spawn_blocking worker holds it through an MCP handshake freezes the UI.
    // Forward off-thread instead; the mutex keeps per-sender ordering.
    let kernel = state.inner().0.clone();
    tauri::async_runtime::spawn_blocking(move || agent_cmd_inner(kernel, cmd, target))
        .await
        .map_err(|e| e.to_string())?
}

fn agent_cmd_inner(
    kernel: std::sync::Arc<std::sync::Mutex<husk_host::session_manager::SessionManager>>,
    cmd: UiCommand,
    target: Option<SessionTarget>,
) -> Result<(), String> {
    let mut mgr = kernel.lock().map_err(|e| e.to_string())?;
    check_recipient(&cmd, target.as_ref(), &mgr.workspace_root, mgr.active_id)?;
    let (
        cancel,
        background_cancel,
        session_id,
        steer_tx,
        decision,
        pending_approval,
        ask,
        permissions,
        agent_mode,
        model,
        ui,
        cmd_tx,
        queue,
    ) = {
        let Some(handle) = mgr.active() else {
            return Err("no active session".into());
        };
        (
            handle.cancel.clone(),
            handle.background_cancel.clone(),
            handle.id,
            handle.steer_tx.clone(),
            handle.decision.clone(),
            handle.pending_approval.clone(),
            handle.ask.clone(),
            handle.permissions.clone(),
            handle.agent_mode.clone(),
            handle.model.clone(),
            handle.ui.clone(),
            handle.cmd_tx.clone(),
            handle.queue.clone(),
        )
    };

    // `Cancel` bypasses the command pump (direct flag) so it isn't queued
    // behind a running `run_turn`.
    if matches!(cmd, UiCommand::Cancel) {
        cancel.store(true, std::sync::atomic::Ordering::Relaxed);
        // A background subagent outlives the turn, so one stop action ends it
        // too: the flag catches a child that parks later, the abort the ones
        // already running.
        background_cancel.store(true, std::sync::atomic::Ordering::Relaxed);
        agent_kernel::tools::delegate::abort_children(session_id);
        return Ok(());
    }
    if let UiCommand::Steer { text } = &cmd {
        steer_tx.try_send(text.clone()).map_err(|e| e.to_string())?;
        return Ok(());
    }
    if let UiCommand::SteerChild { child_id, text } = &cmd {
        // The active session owns the child; the client names only the child.
        mgr.steer_active_child(*child_id, text.clone())?;
        return Ok(());
    }

    if let UiCommand::ToolDecision {
        request_id,
        approved,
        action,
    } = &cmd
    {
        // A verdict is written into the ACTIVE session's slot, so one meant for
        // a different conversation (the user switched away, or clicked a card
        // whose turn already ended) lands where nothing is waiting and is then
        // discarded as stale — silently, leaving the real approval parked until
        // the engine's 300 s timeout. Say so instead: the UI turns the error
        // into a visible retry. `0` means the shell has not seen the request
        // yet, which must not block a fast click.
        let waiting = pending_approval.load(std::sync::atomic::Ordering::Relaxed);
        if waiting != 0 && waiting != *request_id {
            return Err(format!(
                "审批 #{request_id} 已失效，当前等待的请求是 #{waiting}"
            ));
        }
        // A delegated child draws its card on this session's stream, so the
        // click arrives here — but the engine waiting on it is the child's.
        // Hand it over before the session's own slot: request ids are minted
        // process-wide, so a hit is unambiguous.
        if agent_kernel::tools::delegate::deliver_child_decision(
            *request_id,
            *approved,
            action.clone(),
        ) {
            return Ok(());
        }
        // The pickup wait must not hold the kernel lock: the event forwarder
        // takes it on every state change, so this very approval's transition
        // would queue behind it.
        drop(mgr);
        return husk_host::session_manager::deliver_decision(
            &decision,
            *request_id,
            *approved,
            action.clone(),
        );
    }
    if let UiCommand::AnswerQuestion { request_id, answer } = &cmd {
        // Only a matched answer resolves the parked card — `answer()` returns
        // false for a stale/duplicate request_id, and echoing that would drop
        // a *different* live question's card.
        if ask.answer(*request_id, answer.clone()) {
            // Echo the resolution so the frontend clears `pendingQuestion`
            // from the view buffer — the answered card must not resurrect on
            // the next session switch.
            let _ = ui.send(UiEvent::QuestionAnswered {
                request_id: *request_id,
            });
        }
        return Ok(());
    }
    // Queue ops bypass the pump too: the deque is shared with the actor, so
    // an `Enqueue`/`SetQueued` applies instantly — a pump-carried write would
    // sit behind the running turn and the `QueuedPrompts` echo (the queue
    // panel's only data source) would not surface until the turn ended.
    // `Enqueue` still forwards a `DrainQueue` marker so the parked item runs
    // the moment a slot frees up; `SetQueued` is a pure list write.
    if let UiCommand::Enqueue { text } = &cmd {
        let session_id = mgr.active_id;
        let items = {
            let mut q = queue.lock().map_err(|e| e.to_string())?;
            q.push_back(text.clone());
            q.iter().cloned().collect::<Vec<_>>()
        };
        let _ = ui.send(UiEvent::QueuedPrompts {
            items: items.clone(),
        });
        mgr.set_session_queued(session_id, items);
        cmd_tx
            .try_send(UiCommand::DrainQueue)
            .map_err(|e| e.to_string())?;
        return Ok(());
    }
    if let UiCommand::SetQueued { items } = &cmd {
        let session_id = mgr.active_id;
        *queue.lock().map_err(|e| e.to_string())? = items.clone().into();
        let _ = ui.send(UiEvent::QueuedPrompts {
            items: items.clone(),
        });
        mgr.set_session_queued(session_id, items.clone());
        return Ok(());
    }
    // Composer settings are PER-SESSION: the command goes only to the active
    // actor, which applies it to its own engine and persists it into its own
    // SessionMeta. They deliberately do NOT touch the manager-level workspace
    // default (`mgr.set_*`) — that's what used to leak one session's
    // model/mode/level into every other session's display & spawn.
    // `SetPermissionMode`/`SetAgentMode` still write the live handle slots here
    // so a mid-turn swap applies at the next dispatch rather than after the turn.
    if let UiCommand::SetPermissionMode { mode } = &cmd {
        if let Ok(mut gate) = permissions.write() {
            // In place: rebuilding the gate would drop the session's allow rules.
            gate.set_mode(agent_kernel::permissions::PermissionMode::from_str(mode));
        }
    }
    if let UiCommand::SetAgentMode { mode } = &cmd {
        if let Ok(mut slot) = agent_mode.write() {
            *slot = husk_host::mode::AgentMode::from_str(mode)
                .as_str()
                .to_string();
        }
    }
    // Per-session tool whitelisting (computer-use's "本会话允许"): write
    // the live gate directly so the next dispatch sees it — forwarding
    // through `cmd_tx` would only apply it at the actor's next `handle`,
    // and a `computer` call paused in AwaitingToolConfirmation is waiting
    // on the *decision* slot, not the command pump, so the gate has to be
    // hot right now.
    if let UiCommand::ApproveSessionTool { tool_name } = &cmd {
        if let Ok(mut gate) = permissions.write() {
            gate.allow_tool_for_session(tool_name);
        }
        // Notify the UI — the computer-use overlay mounts off this event.
        let _ = ui.send(UiEvent::SessionToolWhitelisted {
            tool_name: tool_name.clone(),
            stopped: false,
        });
        return Ok(());
    }
    // The overlay's "停止" button — same direct-write path. Session-level
    // revoke so the NEXT `computer` call drops back to Ask; any running
    // call isn't retro-cancelled.
    if let UiCommand::RevokeSessionTool { tool_name } = &cmd {
        if let Ok(mut gate) = permissions.write() {
            gate.revoke_tool_for_session(tool_name);
        }
        let _ = ui.send(UiEvent::SessionToolWhitelisted {
            tool_name: tool_name.clone(),
            stopped: true,
        });
        return Ok(());
    }
    // `SetModel` still travels the pump (the provider rebuild belongs to the
    // actor), but the live slot is written as soon as it is queued: behind a
    // running turn the pump only drains at turn end, and until then every
    // `model_info` read snapped the composer back to the old model. Written
    // after the send, so a full queue never advertises a switch that won't run.
    let pick = match &cmd {
        UiCommand::SetModel { provider, model } => Some((provider.clone(), model.clone())),
        _ => None,
    };
    cmd_tx.try_send(cmd).map_err(|e| e.to_string())?;
    if let Some(pick) = pick {
        if let Ok(mut slot) = model.write() {
            *slot = pick;
        }
    }
    Ok(())
}
