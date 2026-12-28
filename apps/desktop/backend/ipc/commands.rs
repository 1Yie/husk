//! `agent_cmd` — the single invoke for all `UiCommand`s.
//!
//! One command, the enum carries the intent. `Cancel`, `Steer` and `ToolDecision`
//! bypass the command pump (direct flag / channel) so they are not queued behind a
//! running turn.

use husk_ipc::command::{SessionTarget, UiCommand};
use tauri::State;

use crate::kernel::KernelState;

async fn execution_control(
    state: &State<'_, KernelState>,
    root: String,
    session_id: i64,
    op: &'static str,
    payload: Option<serde_json::Value>,
) -> Result<serde_json::Value, String> {
    let client = state.0.clone();
    tauri::async_runtime::spawn_blocking(move || {
        client.session(op, Some(session_id), Some(&root), payload)
    })
    .await
    .map_err(|e| e.to_string())?
}
#[tauri::command]
pub async fn code_mode_state(
    state: State<'_, KernelState>,
    root: String,
    session_id: i64,
) -> Result<serde_json::Value, String> {
    execution_control(&state, root, session_id, "execution", None).await
}

#[tauri::command]
pub async fn script_tool_set(
    state: State<'_, KernelState>,
    root: String,
    session_id: i64,
    enabled: bool,
) -> Result<serde_json::Value, String> {
    execution_control(
        &state,
        root,
        session_id,
        "script_tool",
        Some(serde_json::json!({"enabled": enabled})),
    )
    .await
}

#[tauri::command]
pub async fn script_tool_default_set(
    state: State<'_, KernelState>,
    enabled: bool,
) -> Result<serde_json::Value, String> {
    let client = state.0.clone();
    tauri::async_runtime::spawn_blocking(move || {
        client.session("script_tool_default", None, None, Some(enabled.into()))
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn execution_strategy_set(
    state: State<'_, KernelState>,
    root: String,
    session_id: i64,
    execution_strategy: String,
) -> Result<serde_json::Value, String> {
    let strategy = husk_ipc::execution::ExecutionStrategy::parse(&execution_strategy)
        .map_err(|e| e.to_string())?;
    execution_control(
        &state,
        root,
        session_id,
        "strategy",
        Some(serde_json::json!({"strategy":strategy})),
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
    decision: husk_ipc::execution::UserPublicationDecision,
) -> Result<serde_json::Value, String> {
    execution_control(
        &state,
        root,
        session_id,
        "resolve",
        Some(serde_json::json!({"view_id":view_id,"revision":revision,"decision":decision})),
    )
    .await
}

#[tauri::command]
pub async fn execution_strategy_default_set(
    state: State<'_, KernelState>,
    execution_strategy: String,
) -> Result<serde_json::Value, String> {
    let client = state.0.clone();
    tauri::async_runtime::spawn_blocking(move || {
        client.session(
            "execution_default",
            None,
            None,
            Some(execution_strategy.into()),
        )
    })
    .await
    .map_err(|e| e.to_string())?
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
    let root = state.0.root()?;
    crate::ipc::sessions::stage_clipboard_image(&png, &root)
}

#[tauri::command]
pub async fn get_ui_stats(state: State<'_, KernelState>) -> Result<serde_json::Value, String> {
    let client = state.0.clone();
    tauri::async_runtime::spawn_blocking(move || {
        use std::sync::atomic::Ordering;
        let mut stats = client.session("ui_stats", None, None, None)?;
        stats["ipc_retries"] = super::forwarder::EMIT_RETRIES
            .load(Ordering::Relaxed)
            .into();
        stats["ipc_lost"] = super::forwarder::EMIT_LOST.load(Ordering::Relaxed).into();
        Ok(stats)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn agent_cmd(
    window: tauri::Webview,
    devices: State<'_, super::managed::Connections>,
    state: State<'_, KernelState>,
    cmd: UiCommand,
    target: Option<SessionTarget>,
    request_id: Option<String>,
    retry_text: Option<String>,
) -> Result<serde_json::Value, serde_json::Value> {
    super::local_application(&window)?;
    let target = target.ok_or("missing session target")?;
    let client = state.0.clone();
    let intent = match &cmd {
        UiCommand::Prompt { text } => Some((text.as_str().into(), false)),
        UiCommand::Retry => retry_text
            .as_deref()
            .map(|raw| (husk_device::control::original_device_prompt(raw), true)),
        _ => None,
    };
    if let Some((text, retry)) = intent {
        if husk_device::target(&text).is_some() {
            if !window.window().is_visible().unwrap_or(false) {
                return Err("窗口不可见".into());
            }
            let request = request_id.ok_or("设备请求缺少唯一标识")?;
            let text = text.into_owned();
            let devices = devices.inner().clone();
            return tauri::async_runtime::spawn_blocking(move || {
                devices.submit(
                    Some(client),
                    target.root.into(),
                    target.id,
                    &text,
                    &request,
                    None,
                    retry,
                )
            })
            .await
            .map_err(|e| e.to_string())?;
        }
    }
    // Ordinary prompts stay on the chat transport. Offer only the capabilities
    // of this visible window. Core intersects them with its own policy and
    // decides whether to request a driver after approval.
    let native = if matches!(cmd, UiCommand::Prompt { .. } | UiCommand::Retry)
        && window.window().is_visible().unwrap_or(false)
    {
        let browser = husk_device::browser::agent_enabled();
        let computer = husk_device::desktop::settings().enabled;
        (browser || computer).then(|| serde_json::json!({"browser":browser,"computer":computer}))
    } else {
        None
    };
    if matches!(
        cmd,
        UiCommand::Cancel
            | UiCommand::SetPermissionMode { .. }
            | UiCommand::SetAgentMode { .. }
            | UiCommand::RevokeSessionTool { .. }
    ) {
        let current = client.selection();
        if target.matches(&current.root, current.active) {
            devices.stop_device();
        }
    }
    tauri::async_runtime::spawn_blocking(move || {
        client.call_command(serde_json::json!({
            "op":"command","path":target.root,"id":target.id,"payload":cmd,"request_id":request_id,"native":native
        }))
    })
    .await
    .map_err(|e| e.to_string())?
}
