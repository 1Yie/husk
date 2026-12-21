use crate::kernel::KernelState;
use husk_host::browser;
use serde_json::Value;
use std::sync::Arc;
use tauri::{State, Webview};
mod native;
pub use native::{close_pages, close_tab, hide_pages};

fn main_window(window: &Webview) -> Result<(), String> {
    super::local_application(window)
}
fn active(
    window: &Webview,
    state: &KernelState,
    root: &str,
    id: i64,
) -> Result<Arc<browser::Slot>, String> {
    main_window(window)?;
    let mgr = state.0.lock().map_err(|_| "工作区不可用")?;
    if id <= 0
        || !mgr.workspace_active
        || mgr.active_id != id
        || !super::sessions::workspace_paths_match(root, &mgr.workspace_root)
    {
        return Err("对话已切换".into());
    }
    browser::slot(&mgr.workspace_root, id)
}
#[tauri::command]
pub async fn browser_settings(
    window: Webview,
    action: String,
    config: Option<browser::Config>,
) -> Result<Value, String> {
    main_window(&window)?;
    browser::configure(&action, config.unwrap_or_default()).await
}
#[tauri::command]
pub async fn browser_control(
    window: Webview,
    state: State<'_, KernelState>,
    root: String,
    id: i64,
    action: String,
    args: Value,
) -> Result<Value, String> {
    if action == "pageHide" {
        main_window(&window)?;
        return native::hide(&window, &root, id, &args);
    }
    if action == "pagePeek" {
        main_window(&window)?;
        let ws = {
            let mgr = state.0.lock().map_err(|_| "工作区不可用")?;
            if id <= 0
                || !mgr.workspace_active
                || mgr.active_id != id
                || !super::sessions::workspace_paths_match(&root, &mgr.workspace_root)
            {
                return Ok(Value::Null);
            }
            mgr.workspace_root.clone()
        };
        return Ok(browser::peek_slot(&ws, id)
            .map(|slot| slot.peek_state())
            .unwrap_or(Value::Null));
    }
    let slot = active(&window, &state, &root, id)?;
    #[cfg(target_os = "macos")]
    if action == "pageSnapshot" {
        return native::snapshot(&window, &slot, id, &args).await;
    }
    if action == "pageFind" {
        return native::find(&window, &slot, id, &args).await;
    }
    native::control(&window, slot, id, &action, args)
}
