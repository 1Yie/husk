//! Forward ordered events from the core. Rebind the window on transport loss,
//! then ask the webview to re-read state. Never resubmit a write.
use husk_ipc::window::{Events, Window};
use std::sync::{
    atomic::{AtomicU64, Ordering},
    Arc,
};
use tauri::{AppHandle, Emitter};

pub(super) static EMIT_RETRIES: AtomicU64 = AtomicU64::new(0);
pub(super) static EMIT_LOST: AtomicU64 = AtomicU64::new(0);

pub fn spawn(app: AppHandle, mut rx: Events, client: Arc<Window>) {
    std::thread::Builder::new()
        .name("tauri-event-fwd".into())
        .spawn(move || {
            let mut sequence = 0u64;
            let mut orderly_stop = false;
            loop {
                let mut envelope = match rx.receive() {
                    Ok(value) => value,
                    Err(_) => {
                        if !orderly_stop {
                            let _ = app.emit("core://connection", "disconnected");
                        }
                        orderly_stop = false;
                        app.state::<super::managed::Connections>().stop_device();
                        let previous = client.selection();
                        let mut delay = 150;
                        loop {
                            std::thread::sleep(std::time::Duration::from_millis(delay));
                            match client.reconnect() {
                                Ok(events) => {
                                    rx = events;
                                    break;
                                }
                                Err(_) => delay = (delay * 2).min(5000),
                            }
                        }
                        if app
                            .get_webview_window("main")
                            .is_some_and(|w| w.is_focused().unwrap_or(false))
                        {
                            let _ = client.session("window_focus", None, None, None);
                        }
                        super::computer_settings::sync(&app, None);
                        let _ = app.emit("appearance://changed", ());
                        let next = client.selection();
                        let removed = previous.active > 0 && next.active == 0
                            || !previous.root.as_os_str().is_empty()
                                && next.root.as_os_str().is_empty();
                        let _ = app.emit(
                            "core://connection",
                            if removed {
                                "selection_removed"
                            } else {
                                "reconnected"
                            },
                        );
                        continue;
                    }
                };
                if let Some(control) = envelope["control"].as_str() {
                    if control == "workspace" {
                        if let (Some(root), Some(id)) = (
                            envelope["root"].as_str(),
                            envelope["deleted"].as_i64().filter(|i| *i > 0),
                        ) {
                            husk_device::browser::remove(std::path::Path::new(root), Some(id));
                        }
                    }
                    if (control == "settings" && envelope["appearance"] == true)
                        || control == "resync"
                    {
                        let _ = app.emit("appearance://changed", ());
                    }
                    if control == "device_ready" {
                        // This private ticket is for the native driver only.
                        // Never forward it to the renderer or another window.
                        if let (Some(ticket), Some(browser)) =
                            (envelope["ticket"].as_str(), envelope["browser"].as_bool())
                        {
                            let client = client.clone();
                            let app = app.clone();
                            let ticket = ticket.to_owned();
                            tauri::async_runtime::spawn_blocking(move || {
                                let devices = app.state::<super::managed::Connections>();
                                if let Err(error) = devices.attach(&app, &client, &ticket, browser)
                                {
                                    tracing::warn!(%error, "native device unavailable");
                                }
                            });
                        }
                        continue;
                    }
                    if control == "device_settings" {
                        super::computer_settings::sync(&app, envelope["kind"].as_str());
                        continue;
                    }
                    if control == "resync" {
                        super::computer_settings::sync(&app, None);
                    }
                    if control == "shutdown" {
                        client.set_stopped(true);
                    }
                    orderly_stop = matches!(control, "shutdown" | "upgrading");
                    if control == "editor"
                        || control == "workspace"
                        || control == "settings"
                        || control == "plugins"
                        || control == "automations"
                    {
                        let _ = app.emit("core://change", &envelope);
                    } else {
                        let _ = app.emit("core://connection", control);
                    }
                    continue;
                }
                client.scope_interaction(&mut envelope);
                sequence += 1;
                envelope["seq"] = sequence.into();
                envelope["session_seq"] = envelope["sequence"].take();
                if app.emit("agent://event", &envelope).is_err() {
                    EMIT_RETRIES.fetch_add(1, Ordering::Relaxed);
                    std::thread::sleep(std::time::Duration::from_millis(10));
                    if app.emit("agent://event", &envelope).is_err() {
                        EMIT_LOST.fetch_add(1, Ordering::Relaxed);
                        let _ = app.emit("core://connection", "resync");
                    }
                }
            }
        })
        .expect("spawn event forwarder");
}

use tauri::Manager;
