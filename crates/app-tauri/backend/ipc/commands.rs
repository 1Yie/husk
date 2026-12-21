//! `agent_cmd` — the single invoke for all `UiCommand`s.
//!
//! One command, the enum carries the intent. `Cancel`, `Steer` and `ToolDecision`
//! bypass the command pump (direct flag / channel) so they are not queued behind a
//! running turn.

use husk_host::command::{SessionTarget, UiCommand};
use husk_host::session_manager::SessionManager;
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
    husk_host::prefs::update_defaults(|defaults| defaults.execution_strategy = execution_strategy)
        .map_err(|e| e.to_string())?;
    let defaults = husk_host::prefs::load_default_preferences();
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
    const MAX_CLIPBOARD_DIM: u32 = 16384;
    if width > MAX_CLIPBOARD_DIM || height > MAX_CLIPBOARD_DIM {
        return Err(format!(
            "剪贴板图片分辨率过大（{width}×{height}，上限 {MAX_CLIPBOARD_DIM}px）"
        ));
    }
    let png = crate::ipc::sessions::encode_png(image.rgba(), width, height)?;
    // Lock only long enough to copy the root — never across the clipboard or
    // file work above.
    let root = {
        let mgr = state.0.lock().map_err(|e| e.to_string())?;
        if !mgr.workspace_active || mgr.workspace_root.as_os_str().is_empty() {
            return Err("没有打开的工作区".into());
        }
        mgr.workspace_root.clone()
    };
    crate::ipc::sessions::stage_clipboard_image(&png, &root)
}

#[derive(serde::Serialize)]
pub struct DeliveryStats {
    #[serde(flatten)]
    queue: agent_kernel::channels::UiStatsSnapshot,
    ipc_retries: u64,
    ipc_lost: u64,
}

/// `get_ui_stats` — delivery counters for every live session's UI event
/// queue. The status chip reads them so a lagging consumer (dropped deltas,
/// deepening queue) is visible instead of silent. Control events are never
/// dropped, so `dropped > 0` always means *text* was lost.
#[tauri::command]
pub async fn get_ui_stats(state: State<'_, KernelState>) -> Result<DeliveryStats, String> {
    // The StreamHealth chip polls this on an interval — a SYNC command waits
    // on the main thread while a worker holds the manager through an MCP
    // handshake, freezing the UI. Same `spawn_blocking` rule as
    // `agent_session`.
    let kernel = state.inner().0.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let mgr = kernel.lock().map_err(|e| e.to_string())?;
        use std::sync::atomic::Ordering;
        Ok(DeliveryStats {
            queue: mgr.ui_stats(),
            ipc_retries: super::forwarder::EMIT_RETRIES.load(Ordering::Relaxed),
            ipc_lost: super::forwarder::EMIT_LOST.load(Ordering::Relaxed),
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(test)]
#[test]
fn a_blocked_workspace_read_is_independent_of_controls_and_selection() {
    use std::sync::{mpsc, Arc, Mutex};
    use std::time::Duration;

    let tmp = tempfile::tempdir().unwrap();
    let a = tmp.path().join("a");
    let b = tmp.path().join("b");
    std::fs::create_dir(&a).unwrap();
    std::fs::create_dir(&b).unwrap();
    let paths =
        agent_paths::AppPaths::new(tmp.path().join("config"), tmp.path().join("data"), ".husk");
    let (mgr, _events) =
        husk_host::session_manager::SessionManager::spawn_at(Some(a), paths).unwrap();
    let id = mgr.active_id;
    let root = mgr.workspace_root.to_string_lossy().into_owned();
    let kernel = Arc::new(Mutex::new(mgr));
    let (entered, ready) = mpsc::channel();
    let (release, gate) = mpsc::channel();
    let reader = kernel.clone();
    let blocked = std::thread::spawn(move || {
        super::sessions::workspace_query(&reader, |_, active| {
            assert!(active);
            entered.send(()).unwrap();
            gate.recv_timeout(Duration::from_secs(5)).unwrap();
            serde_json::json!("old result")
        })
    });
    ready.recv_timeout(Duration::from_secs(5)).unwrap();
    let submit = |cmd| {
        agent_cmd_inner(
            kernel.clone(),
            cmd,
            Some(SessionTarget {
                id,
                root: root.clone(),
            }),
        )
    };
    submit(UiCommand::Cancel).unwrap();
    assert!(kernel.lock().unwrap().active().unwrap().cancelled());
    let stale = submit(UiCommand::ToolDecision {
        request_id: 7,
        approved: false,
        action: None,
    });
    assert!(stale.unwrap_err().contains("审批 #7 已失效"));
    kernel.lock().unwrap().switch_workspace(b).unwrap();
    release.send(()).unwrap();
    assert!(blocked
        .join()
        .unwrap()
        .unwrap_err()
        .contains("工作区已切换"));
}

#[cfg(test)]
#[test]
fn submissions_require_the_active_workspace_and_session() {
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
    let store = mgr.active_store().unwrap();
    let kernel = std::sync::Arc::new(std::sync::Mutex::new(mgr));
    for cmd in [
        UiCommand::Cancel,
        UiCommand::Enqueue {
            text: "/diff".into(),
        },
        UiCommand::Prompt {
            text: "/clear".into(),
        },
        UiCommand::SetPermissionMode {
            mode: "auto".into(),
        },
    ] {
        for wrong in [
            None,
            Some(SessionTarget {
                id: target.id + 1,
                ..target.clone()
            }),
            Some(SessionTarget {
                root: tmp.path().to_string_lossy().into_owned(),
                ..target.clone()
            }),
        ] {
            assert!(agent_cmd_inner(kernel.clone(), cmd.clone(), wrong).is_err());
        }
    }
    assert!(store.meta(target.id).unwrap().queued_prompts.is_empty());
    agent_cmd_inner(
        kernel,
        UiCommand::Enqueue {
            text: "/diff".into(),
        },
        Some(target),
    )
    .unwrap();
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
    kernel: std::sync::Arc<std::sync::Mutex<SessionManager>>,
    cmd: UiCommand,
    target: Option<SessionTarget>,
) -> Result<(), String> {
    SessionManager::submit(&kernel, &target.ok_or("missing session target")?, cmd)
}
