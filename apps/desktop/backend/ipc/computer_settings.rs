//! Native drivers consume public snapshots. The profile owner serializes
//! reads, comparisons and writes, even for a client attached to stable.
use crate::kernel::KernelState;
use husk_device::{
    browser,
    desktop::{self, ComputerSettings},
};
use serde_json::{json, Value};
use tauri::{AppHandle, Emitter, Manager};

// Keep the refresh triggered by a remote save ordered with local replies.
// This mutex is never held on the event loop after application setup.
static REFRESH: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn apply(app: &AppHandle, kind: &str, config: &Value) {
    let connections = app.state::<super::managed::Connections>();
    if kind == "browser" {
        let next = serde_json::from_value::<browser::Config>(config.clone()).unwrap_or_default();
        if !next.enabled || next.block_agent {
            connections.stop_kind(true);
        }
        let _ = browser::apply(next);
    } else {
        let next = serde_json::from_value::<ComputerSettings>(config.clone()).unwrap_or(
            ComputerSettings {
                enabled: false,
                ..Default::default()
            },
        );
        desktop::set_settings(next);
        if !next.enabled {
            connections.stop_kind(false);
            let _ = super::overlay::stop_computer_control(app.clone());
        } else if !next.show_cursor {
            super::overlay::clear_cursor(app);
        }
    }
}

pub fn apply_diagnostic(app: &AppHandle, info: &Value) {
    for kind in ["browser", "computer"] {
        apply(app, kind, &info["device_settings"][kind]);
    }
}

fn fetch(
    app: &AppHandle,
    kind: &str,
    action: &str,
    config: Option<Value>,
    notify: bool,
) -> Result<Value, String> {
    let _guard = REFRESH.lock().map_err(|e| e.to_string())?;
    let state = app.state::<KernelState>();
    let call = |action: &str, config: Option<Value>| {
        state.0.session(
            "device_settings",
            None,
            None,
            Some(json!({
                "kind":kind,"action":action,"config":config,
            })),
        )
    };
    let reply = call(action, config);
    let refreshed = if reply.is_err() && action != "get" {
        call("get", None).ok()
    } else {
        None
    };
    let snapshot = reply.as_ref().ok().or(refreshed.as_ref());
    let config = snapshot.map(|v| &v["config"]).unwrap_or(&Value::Null);
    apply(app, kind, config);
    if notify || action != "get" || snapshot.is_none() {
        let _ = app.emit_to(
            "main",
            "core://devices",
            json!({"kind":kind,"settings":snapshot}),
        );
    }
    reply
}

pub fn sync(app: &AppHandle, changed: Option<&str>) {
    for kind in ["browser", "computer"] {
        if changed.is_some_and(|name| name != kind) {
            continue;
        }
        match fetch(app, kind, "get", None, true) {
            Ok(_) => {}
            Err(error) => tracing::warn!(kind,%error,"device settings unavailable; disabled"),
        }
    }
}

pub(super) async fn invoke(
    app: AppHandle,
    kind: &'static str,
    action: String,
    config: Option<Value>,
) -> Result<Value, String> {
    tauri::async_runtime::spawn_blocking(move || fetch(&app, kind, &action, config, false))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn computer_settings(
    window: tauri::Webview,
    config: Option<Value>,
) -> Result<Value, String> {
    super::local_application(&window)?;
    let action = if config.is_some() { "save" } else { "get" };
    let mut response = invoke(
        window.app_handle().clone(),
        "computer",
        action.to_owned(),
        config,
    )
    .await?;
    Ok(response["config"].take())
}
