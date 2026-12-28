use crate::kernel::KernelState;
use husk_device::browser;
use serde_json::Value;
use std::sync::Arc;
use tauri::{Manager, Webview};
mod native;
pub use native::{close_pages, close_tab, hide_pages};

fn main_window(window: &Webview) -> Result<(), String> {
    super::local_application(window)
}
fn active(
    window: &Webview,
    state: Option<&KernelState>,
    root: &str,
    id: i64,
) -> Result<Arc<browser::Slot>, String> {
    main_window(window)?;
    if id < 0 {
        return window
            .state::<super::managed::Connections>()
            .page(state, root, id);
    }
    let state = state.ok_or("本机会话不可用")?;
    let mgr = state.0.selection();
    if id <= 0
        || mgr.root.as_os_str().is_empty()
        || mgr.active != id
        || !super::sessions::workspace_paths_match(root, &mgr.root)
    {
        return Err("对话已切换".into());
    }
    browser::slot(&mgr.root, id)
}
#[tauri::command]
pub async fn browser_settings(
    window: Webview,
    action: String,
    config: Option<Value>,
) -> Result<Value, String> {
    main_window(&window)?;
    if window.try_state::<KernelState>().is_none() {
        if action != "get" {
            return Err("请在主窗口修改浏览器设置".into());
        }
        return Ok(serde_json::json!({"config":browser::current()}));
    }
    super::computer_settings::invoke(window.app_handle().clone(), "browser", action, config).await
}
#[tauri::command]
pub async fn browser_control(
    window: Webview,
    root: String,
    id: i64,
    action: String,
    args: Value,
) -> Result<Value, String> {
    if action == "pageHide" {
        main_window(&window)?;
        return native::hide(&window, &root, id, &args);
    }
    let state = window.try_state::<KernelState>();
    if action == "pagePeek" {
        let state = state.ok_or("本机会话不可用")?;
        main_window(&window)?;
        let ws = {
            let mgr = state.0.selection();
            if id <= 0
                || mgr.root.as_os_str().is_empty()
                || mgr.active != id
                || !super::sessions::workspace_paths_match(&root, &mgr.root)
            {
                return Ok(Value::Null);
            }
            mgr.root.clone()
        };
        return Ok(browser::peek_slot(&ws, id)
            .map(|slot| slot.peek_state())
            .unwrap_or(Value::Null));
    }
    let slot = active(&window, state.as_deref(), &root, id)?;
    if action == "pageSnapshot" {
        return native::snapshot(&window, &slot, id, &args).await;
    }
    if action == "pageFind" {
        return native::find(&window, &slot, id, &args).await;
    }
    native::control(&window, slot, id, &action, args)
}
