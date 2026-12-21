//! The computer-use overlay — two Tauri windows painted over the desktop
//! while the agent has synthetic-input permission:
//!
//! - `computer-glow` — a fullscreen, transparent, click-through frame
//!   rendering the colored edge gradient (Apple-Intelligence-style "this
//!   screen is being watched" cue). `set_ignore_cursor_events(true)` so
//!   the user's pointer passes straight through to whatever is under it.
//!
//! - `computer-hud` — a small always-on-top HUD in a screen corner. It
//!   tells the user *what* is happening ("AI is controlling your
//!   screen"), shows the live action, and carries the **stop** button
//!   that revokes the session whitelist.
//!
//! The host reserves the desktop for a turn. An action waits for its HUD
//! on the main thread, independently of approval events and the chat stream.

use husk_host::desktop::{OverlayEvent, StopHandle};
use tauri::{AppHandle, Manager, WebviewUrl, WebviewWindowBuilder};

/// Logical size of the HUD bubble — one line of text plus the stop
/// button. Height hugs the single-line content so there's no dead
/// padding above/below it.
const HUD_W: f64 = 300.0;
const HUD_H: f64 = 38.0;
/// Margin from the screen edge — matches the 12px breathing room the
/// glow frame itself uses.
const HUD_MARGIN: f64 = 12.0;

/// Spawn (or re-show) the two overlay windows. Idempotent — calling
/// `open_computer_overlay` on an already-open overlay repositions the
/// HUD to the current monitor instead of duplicating it.
pub fn open_computer_overlay(app: &AppHandle) -> Result<(), String> {
    // The fullscreen frame is decorative. Without a transparent native
    // window on macOS it would cover the very desktop we need to see.
    #[cfg(not(target_os = "macos"))]
    if let Err(error) = spawn_glow(app) {
        tracing::warn!(%error, "desktop frame unavailable");
        if let Some(window) = app.get_webview_window("computer-glow") {
            let _ = window.destroy();
        }
    }
    spawn_hud(app)?;
    Ok(())
}

/// Tear both windows down. Idempotent — closing a missing window is a
/// no-op so callers don't need to track whether the overlay is live.
pub fn close_computer_overlay(app: &AppHandle) {
    for label in ["computer-glow", "computer-hud"] {
        if let Some(w) = app.get_webview_window(label) {
            let _ = w.destroy();
        }
    }
}

/// The fullscreen click-through frame — owns the colored edge gradient.
/// Click-through is the whole point: a normal window would eat every
/// click the agent (and the user) tried to make.
#[cfg(not(target_os = "macos"))]
fn spawn_glow(app: &AppHandle) -> Result<(), String> {
    if let Some(w) = app.get_webview_window("computer-glow") {
        let _ = w.show();
        let _ = w.set_ignore_cursor_events(true);
        return Ok(());
    }

    // Wayland layer-shell covers the monitor by anchoring all four edges. A
    // `fullscreen()` request on the same window makes GTK treat it as a
    // toplevel and the layer surface stops covering the screen, so it is only
    // set on the toplevel path.
    #[cfg(target_os = "linux")]
    let layer = crate::ipc::layer_shell::available();
    #[cfg(not(target_os = "linux"))]
    let layer = false;

    let builder = WebviewWindowBuilder::new(
        app,
        "computer-glow",
        WebviewUrl::App("overlay-glow.html".into()),
    )
    .title("Husk — computer control")
    .focused(false)
    .focusable(false)
    .decorations(false)
    .always_on_top(true)
    .skip_taskbar(true)
    .resizable(false)
    .visible(false);
    let builder = if layer {
        builder
    } else {
        builder.fullscreen(true)
    };

    let builder = builder.transparent(true);

    let win = builder
        .build()
        .map_err(|e| format!("spawn glow window: {e}"))?;

    // Wayland: place it as a full-monitor layer surface. The window is built
    // `visible(false)`, so it is still unrealized — the one moment
    // `init_for_window` accepts (see layer_shell.rs).
    #[cfg(target_os = "linux")]
    if layer {
        let gtk_win = win
            .gtk_window()
            .map_err(|e| format!("glow gtk window: {e}"))?;
        crate::ipc::layer_shell::full_screen(&gtk_win);
    }

    // The entire surface must pass clicks through — this window exists
    // only to paint, not to interact.
    //
    // Order matters: the window is built `visible(false)`, so it has no GDK
    // window yet. On Linux, `set_ignore_cursor_events` reaches into
    // `window.window().unwrap()` (tao `CursorIgnoreEvents`) — calling it
    // BEFORE `show()` unwraps `None` and aborts. Show first, then mark it
    // click-through once it's realized.
    win.show().map_err(|e| e.to_string())?;
    win.set_ignore_cursor_events(true)
        .map_err(|e| format!("glow ignore_cursor_events: {e}"))?;
    Ok(())
}

/// The HUD bubble — bottom-right of the primary monitor. Interactive so
/// the "stop" button is clickable, always-on-top so the agent (or the
/// user) can't lose it under another window.
fn spawn_hud(app: &AppHandle) -> Result<(), String> {
    let win = match app.get_webview_window("computer-hud") {
        Some(w) => w,
        None => WebviewWindowBuilder::new(
            app,
            "computer-hud",
            WebviewUrl::App("overlay-hud.html".into()),
        )
        .title("Husk — controlling")
        .focused(false)
        .focusable(false)
        .decorations(false)
        // NOT transparent — the HUD is a solid card filling its window, so
        // alpha buys nothing (and `.transparent` doesn't even exist on macOS).
        // Opaque is the default anyway, so there's no call to make.
        .always_on_top(true)
        .skip_taskbar(true)
        .resizable(false)
        .visible(false)
        .inner_size(HUD_W, HUD_H)
        .build()
        .map_err(|e| format!("spawn hud window: {e}"))?,
    };

    // Wayland: a layer surface anchored bottom-right. The window is still
    // unrealized here (built `visible(false)`), which layer-shell requires.
    // The toplevel placement below is ignored on Wayland, so it is skipped.
    #[cfg(target_os = "linux")]
    if crate::ipc::layer_shell::available() {
        let gtk_win = win
            .gtk_window()
            .map_err(|e| format!("hud gtk window: {e}"))?;
        // The layer surface takes its size from the request, not from
        // `inner_size` alone — pin it to the logical HUD size.
        use gtk::prelude::WidgetExt as _;
        gtk_win.set_size_request(HUD_W as i32, HUD_H as i32);
        crate::ipc::layer_shell::corner_hud(&gtk_win, HUD_MARGIN as i32);
        win.show().map_err(|e| e.to_string())?;
        return Ok(());
    }

    // Position bottom-right on whichever monitor the main window is on
    // (falls back to primary). `outer_position` is physical px; the HUD
    // `inner_size` is logical — convert through the scale factor so the
    // frame lands where the math says it should.
    let main = app.get_window("main");
    let monitor = main
        .as_ref()
        .and_then(|w| w.current_monitor().ok().flatten())
        .or_else(|| {
            main.as_ref()
                .and_then(|w| w.primary_monitor().ok().flatten())
        });
    if let Some(monitor) = monitor {
        let scale = monitor.scale_factor();
        let work = monitor.work_area();
        let hud_w_px = (HUD_W * scale) as i32;
        let hud_h_px = (HUD_H * scale) as i32;
        let margin_px = (HUD_MARGIN * scale) as i32;
        let x = work.position.x + work.size.width as i32 - hud_w_px - margin_px;
        let y = work.position.y + work.size.height as i32 - hud_h_px - margin_px;
        let _ = win.set_position(tauri::PhysicalPosition::new(x, y));
    }

    win.show().map_err(|e| e.to_string())?;
    // Never focus the HUD. The application underneath receives keystrokes.
    win.set_always_on_top(true).map_err(|e| e.to_string())?;
    Ok(())
}

/// Map a `computer`/`screenshot` tool action to the Chinese status the
/// HUD shows under "控制中" — kept Rust-side so the label can be pushed
/// into the HUD webview with `eval` (no `__TAURI__` bridge required).
pub fn hud_action_label(tool: &str, action: &str) -> String {
    // `computer` previews read `<action> <detail>` (see `describe`): the verb
    // keys off the action alone, the detail is shown after it.
    let action = action.trim();
    let (action, detail) = match (tool, action.split_once(' ')) {
        ("computer", Some((a, d))) => (a, Some(d)),
        _ => (action, None),
    };
    let verb = match (tool, action) {
        ("screenshot", _) => "截图",
        ("computer", "left_click") => "点击",
        ("computer", "right_click") => "右键点击",
        ("computer", "middle_click") => "中键点击",
        ("computer", "double_click") => "双击",
        ("computer", "mouse_move") => "移动光标",
        ("computer", "left_click_drag") => "拖拽",
        ("computer", "type") => "输入",
        ("computer", "key") => "按键",
        ("computer", "hold_key") => "按住",
        ("computer", "scroll") => "滚动",
        ("computer", "wait") => "等待",
        ("computer", "cursor_position") => "读取光标",
        ("computer", "launch") => "启动应用",
        (_, other) if !other.is_empty() => other,
        _ => "操作",
    };
    match detail {
        Some(d) if d.chars().count() > 40 => {
            format!("正在{verb} {}…", d.chars().take(40).collect::<String>())
        }
        Some(d) => format!("正在{verb} {d}"),
        None => format!("正在{verb}"),
    }
}

/// Idle label the HUD falls back to between actions.
pub const HUD_IDLE: &str = "待命";

/// One self-contained DOM write — `eval`'d into the HUD webview so the
/// status lands even if the `__TAURI__` shim never injected into this
/// public-dir page (the failure mode that left the HUD stuck on idle).
pub fn hud_set_status_js(text: &str) -> String {
    let lit = serde_json::to_string(text).unwrap_or_else(|_| "\"待命\"".into());
    format!("(function(){{var e=document.getElementById('action');if(e)e.textContent={lit};}})();")
}

type Ack = tokio::sync::oneshot::Sender<Result<(), String>>;
struct Overlay {
    stop: StopHandle,
    ready: bool,
    pending: Option<(String, Ack)>,
}

#[derive(Default)]
pub struct OverlayState(std::sync::Mutex<Option<Overlay>>);

fn display(app: &AppHandle, text: &str) -> Result<(), String> {
    app.get_webview_window("computer-hud")
        .ok_or("desktop HUD was closed")?
        .eval(hud_set_status_js(text))
        .map_err(|e| e.to_string())
}

fn acknowledge(app: &AppHandle, overlay: &mut Overlay) {
    if overlay.ready {
        if let Some((text, tx)) = overlay.pending.take() {
            let _ = tx.send(display(app, &text));
        }
    }
}

/// Called by the HUD after its stop handler has been registered.
#[tauri::command]
pub fn computer_hud_ready(window: tauri::WebviewWindow) {
    if window.label() != "computer-hud" {
        return;
    }
    let app = window.app_handle();
    let state = app.state::<OverlayState>();
    let mut slot = state.0.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(overlay) = slot.as_mut() {
        overlay.ready = true;
        acknowledge(app, overlay);
    }
}

pub fn install(app: &AppHandle) {
    app.manage(OverlayState::default());
    let app = app.clone();
    husk_host::desktop::install_overlay(move |event| {
        let handle = app.clone();
        if let Err(error) = app.run_on_main_thread(move || handle_event(&handle, event)) {
            tracing::error!(%error, "desktop HUD dispatch failed");
        }
    });
}

fn handle_event(app: &AppHandle, event: OverlayEvent) {
    let state = app.state::<OverlayState>();
    match event {
        OverlayEvent::Show(stop, action, ack) => {
            if !stop.active() || ack.is_closed() {
                return;
            }
            let first = {
                let mut slot = state.0.lock().unwrap_or_else(|e| e.into_inner());
                let first = slot.as_ref().is_none_or(|o| !o.stop.same(&stop));
                if first {
                    *slot = Some(Overlay {
                        stop,
                        ready: false,
                        pending: None,
                    });
                }
                let overlay = slot.as_mut().unwrap();
                overlay.pending = Some((hud_action_label("computer", &action), ack));
                acknowledge(app, overlay);
                first
            };
            if first {
                // Never hold the state lock across native window creation.
                if let Err(error) = open_computer_overlay(app) {
                    let current = state.0.lock().unwrap_or_else(|e| e.into_inner()).take();
                    if let Some(mut overlay) = current {
                        if let Some((_, ack)) = overlay.pending.take() {
                            let _ = ack.send(Err(error));
                        }
                    }
                    close_computer_overlay(app);
                }
            }
        }
        OverlayEvent::Idle(stop) => {
            if state
                .0
                .lock()
                .is_ok_and(|s| s.as_ref().is_some_and(|o| o.stop.same(&stop)))
            {
                let _ = display(app, HUD_IDLE);
            }
        }
        OverlayEvent::Close(stop) => {
            let old = state
                .0
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .take_if(|o| o.stop.same(&stop));
            if old.is_some() {
                close_computer_overlay(app);
            }
        }
    }
}

#[tauri::command]
pub fn stop_computer_control(app: AppHandle) -> Result<(), String> {
    let current = app
        .state::<OverlayState>()
        .0
        .lock()
        .map_err(|e| e.to_string())?
        .take();
    if let Some(overlay) = current {
        overlay.stop.stop();
        close_computer_overlay(&app);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hud_label_uses_the_action_and_shows_the_detail() {
        assert_eq!(hud_action_label("screenshot", ""), "正在截图");
        assert_eq!(hud_action_label("computer", "left_click"), "正在点击");
        assert_eq!(
            hud_action_label("computer", "left_click (12, 34)"),
            "正在点击 (12, 34)"
        );
        assert_eq!(
            hud_action_label("computer", "launch \"kwrite a.txt\""),
            "正在启动应用 \"kwrite a.txt\""
        );
        let long = format!("type \"{}\"", "x".repeat(100));
        assert!(hud_action_label("computer", &long).ends_with('…'));
    }
}
