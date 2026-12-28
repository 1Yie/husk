//! IPC layer — the `agent_*` invokes + the kernel→webview event forwarder.
//!
//! `commands` / `sessions` are the UI→kernel invokes; `forwarder` is the
//! kernel→webview pump. `main.rs` collects the commands via
//! `generate_handler![ipc::commands::agent_cmd, ipc::sessions::agent_session]`.

pub mod browser;
pub mod commands;
pub mod computer_settings;
pub mod cue;
pub mod forwarder;
#[cfg(target_os = "linux")]
pub mod layer_shell;
#[cfg(target_os = "macos")]
pub mod macos_notifications;
pub mod managed;
pub mod overlay;
pub mod sessions;
pub mod sidebar_glass;
pub mod terminal;
pub mod update;
pub mod workspace_files;
mod workspace_source;

pub(crate) fn local_application(window: &tauri::Webview) -> Result<(), String> {
    if window.label() != "main" {
        return Err("Only the main view may access workspace resources".into());
    }
    #[cfg(debug_assertions)]
    use tauri::Manager;
    let url = window.url().map_err(|e| e.to_string())?;
    let bundled = (url.scheme() == "tauri" && url.host_str() == Some("localhost"))
        || (matches!(url.scheme(), "http" | "https") && url.host_str() == Some("tauri.localhost"));
    let mut local =
        bundled && url.port().is_none() && url.username().is_empty() && url.password().is_none();
    #[cfg(debug_assertions)]
    if let Some(dev_url) = &window.app_handle().config().build.dev_url {
        // Unlike a configurable remote dev server, only loopback development is local.
        let loopback = matches!(
            dev_url.host_str(),
            Some("localhost" | "127.0.0.1" | "[::1]" | "::1")
        );
        local |= loopback
            && matches!(dev_url.scheme(), "http" | "https")
            && url.origin() == dev_url.origin()
            && url.username().is_empty()
            && url.password().is_none();
    }
    if !local {
        return Err("IPC requires a local application webview".into());
    }
    Ok(())
}
