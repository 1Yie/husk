//! Click-through cursor and keyboard feedback. The chat stop command remains independent of this window.
use husk_device::desktop::{settings, CursorPoint, OverlayEvent, ScrollDir, StopHandle};
use tauri::{AppHandle, Manager, WebviewUrl, WebviewWindowBuilder};

#[cfg(target_os = "macos")]
#[path = "window_order.rs"]
mod window_order;

fn close_cursor(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("computer-glow") {
        if let Err(error) = window.destroy() {
            tracing::warn!(%error, "could not destroy desktop cursor");
            let _ = window.hide();
        }
    }
}

/// The fullscreen click-through frame for cursor and key feedback.
/// Click-through is the whole point: a normal window would eat every
/// click the agent (and the user) tried to make.
fn spawn_glow(app: &AppHandle) -> Result<(), String> {
    if let Some(w) = app.get_webview_window("computer-glow") {
        #[cfg(not(target_os = "macos"))]
        w.show().map_err(|e| e.to_string())?;
        return w.set_ignore_cursor_events(true).map_err(|e| e.to_string());
    }

    // Wayland layer-shell covers the monitor by anchoring all four edges. A
    // `fullscreen()` request on the same window makes GTK treat it as a
    // toplevel and the layer surface stops covering the screen, so it is only
    // set on the toplevel path.
    #[cfg(target_os = "linux")]
    let layer = crate::ipc::layer_shell::available();
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    let layer = false;

    let builder = WebviewWindowBuilder::new(
        app,
        "computer-glow",
        WebviewUrl::App("overlay-glow.html".into()),
    )
    .initialization_script(format!(
        "window.__huskCreateCursor = {};",
        husk_device::browser::CURSOR_SCRIPT
    ))
    .title("Husk — computer control")
    .focused(false)
    .focusable(false)
    .decorations(false)
    .always_on_top(!cfg!(target_os = "macos"))
    .skip_taskbar(true)
    .resizable(false)
    .visible(false);
    // Virtual screen coordinates may start above or left of the primary display.
    #[cfg(not(target_os = "macos"))]
    let span = if cfg!(windows) || (!layer && std::env::var_os("WAYLAND_DISPLAY").is_none()) {
        app.available_monitors()
            .ok()
            .filter(|m| !m.is_empty())
            .map(|monitors| {
                let mut origin = tauri::PhysicalPosition::new(0i32, 0i32);
                let (mut right, mut bottom) = (0, 0);
                for m in monitors {
                    origin.x = origin.x.min(m.position().x);
                    origin.y = origin.y.min(m.position().y);
                    right = right.max(m.position().x + m.size().width as i32);
                    bottom = bottom.max(m.position().y + m.size().height as i32);
                }
                (
                    origin,
                    tauri::PhysicalSize::new((right - origin.x) as u32, (bottom - origin.y) as u32),
                )
            })
    } else {
        None
    };
    // Cocoa fullscreen creates a separate Space and takes focus.
    #[cfg(target_os = "macos")]
    let builder = builder.shadow(false);
    #[cfg(not(target_os = "macos"))]
    let builder = if layer || span.is_some() {
        builder
    } else {
        builder.fullscreen(true)
    };

    let builder = builder.transparent(true);

    let win = builder
        .build()
        .map_err(|e| format!("spawn glow window: {e}"))?;

    #[cfg(target_os = "macos")]
    {
        use objc2::{msg_send, runtime::AnyObject, MainThreadMarker};
        let _main = MainThreadMarker::new().ok_or("cursor creation requires the main thread")?;
        let window = win
            .ns_window()
            .map_err(|e| e.to_string())?
            .cast::<AnyObject>();
        // SAFETY: win owns this NSWindow and we're on the AppKit main thread.
        // Cmd+H and deactivation affect Husk, not the controlled application.
        unsafe {
            let _: () = msg_send![window, setCanHide: false];
            let _: () = msg_send![window, setHidesOnDeactivate: false];
            let _: () = msg_send![window, setIgnoresMouseEvents: true];
            // IgnoresCycle | FullScreenAuxiliary. Stay on the target Space.
            let _: () = msg_send![window, setCollectionBehavior: (1usize << 6) | (1 << 8)];
        }
    }

    #[cfg(not(target_os = "macos"))]
    if let Some((position, size)) = span {
        win.set_position(position).map_err(|e| e.to_string())?;
        win.set_size(size).map_err(|e| e.to_string())?;
    }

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
    #[cfg(not(target_os = "macos"))]
    win.show().map_err(|e| e.to_string())?;
    win.set_ignore_cursor_events(true)
        .map_err(|e| format!("glow ignore_cursor_events: {e}"))?;
    Ok(())
}

type Ack = tokio::sync::oneshot::Sender<Result<(), String>>;
struct Overlay {
    stop: StopHandle,
    cursor_ready: bool,
    #[cfg(target_os = "macos")]
    target: Option<u32>,
    #[cfg(target_os = "macos")]
    following: bool,
    #[cfg(target_os = "macos")]
    click_order: Option<window_order::ClickOrder>,
    pending_move: Option<(CursorPoint, Option<Ack>)>,
    pending_keys: Option<(Vec<String>, bool)>,
    moving: Option<(u32, Ack)>,
    hidden: Option<(u32, Ack)>,
}

#[derive(Default)]
pub struct OverlayState(std::sync::Mutex<Option<Overlay>>);

fn cursor(app: &AppHandle, script: String) -> Result<(), String> {
    let result = app
        .get_webview_window("computer-glow")
        .ok_or_else(|| "cursor window unavailable".to_string())
        .and_then(|window| {
            window.eval_with_callback(
                format!("(() => {{ try {{ {script}; return true }} catch(e) {{ console.error(e); return false }} }})()"),
                |ok| {
                    if ok != "true" {
                        tracing::warn!("desktop cursor drawing failed");
                    }
                },
            ).map_err(|e| e.to_string())
        });
    if let Err(error) = &result {
        tracing::warn!(%error, "desktop cursor dispatch failed");
    }
    result
}

// CGWindowListCreate returns raw window numbers (not CFNumber objects),
// front to back, without reading any window contents.
#[cfg(target_os = "macos")]
pub(super) fn visible_windows() -> Vec<u32> {
    use std::ffi::c_void;
    type Array = *const c_void;
    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGWindowListCreate(options: u32, relative: u32) -> Array;
        fn CFArrayGetCount(array: Array) -> isize;
        fn CFArrayGetValueAtIndex(array: Array, index: isize) -> *const c_void;
        fn CFRelease(object: Array);
    }
    // SAFETY: copy only in-bounds IDs before releasing the owned CFArray.
    unsafe {
        let list = CGWindowListCreate(1, 0);
        if list.is_null() {
            return Vec::new();
        }
        let ids = (0..CFArrayGetCount(list))
            .map(|i| CFArrayGetValueAtIndex(list, i) as usize as u32)
            .collect();
        CFRelease(list);
        ids
    }
}

// A target can raise itself after the preview (including on click). AppKit
// cannot parent an NSWindow to a window in another process. Follow only the
// selected window, never the foreground application or a global top level.
#[cfg(target_os = "macos")]
fn follow_window(app: AppHandle, stop: StopHandle) {
    tauri::async_runtime::spawn(async move {
        while stop.active() {
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            let handle = app.clone();
            let owner = stop.clone();
            let (tx, rx) = tokio::sync::oneshot::channel();
            let queued = app.run_on_main_thread(move || {
                let state = handle.state::<OverlayState>();
                let mut slot = state.0.lock().unwrap_or_else(|e| e.into_inner());
                let Some(o) = slot
                    .as_mut()
                    .filter(|o| o.stop.same(&owner) && owner.active())
                else {
                    return;
                };
                let Some(id) = o.target else {
                    o.following = false;
                    return;
                };
                if !place_above(&handle, id) {
                    o.target = None;
                    o.following = false;
                    let _ = cursor(&handle, "window.cursor.clear()".into());
                    return;
                }
                let _ = tx.send(());
            });
            // Never pile up callbacks behind a busy AppKit run loop.
            if queued.is_err() || rx.await.is_err() {
                break;
            }
        }
    });
}

#[cfg(target_os = "macos")]
fn place_above(app: &AppHandle, id: u32) -> bool {
    use objc2::{msg_send, runtime::AnyObject, MainThreadMarker};
    let Some(_main) = MainThreadMarker::new() else {
        return false;
    };
    let Some(webview) = app.get_webview_window("computer-glow") else {
        return false;
    };
    let Ok(ptr) = webview.ns_window() else {
        return false;
    };
    let window = ptr.cast::<AnyObject>();
    let windows = visible_windows();
    let Some(index) = windows.iter().position(|&n| n == id && id != 0) else {
        return false;
    };
    // SAFETY: the live webview owns this NSWindow on the AppKit main thread.
    unsafe {
        let own: isize = msg_send![window, windowNumber];
        if index == 0 || windows[index - 1] != own as u32 {
            let _: () = msg_send![window, orderWindow: 1isize, relativeTo: id as isize];
        }
    }
    true
}

#[cfg(target_os = "macos")]
fn normalized(app: &AppHandle, point: CursorPoint) -> Option<[f64; 2]> {
    use objc2::{class, msg_send, runtime::AnyObject, MainThreadMarker};
    use objc2_foundation::{NSPoint, NSRect, NSSize};
    let _main = MainThreadMarker::new()?;
    let webview = app.get_webview_window("computer-glow")?;
    let window = webview.ns_window().ok()?.cast::<AnyObject>();
    // SAFETY: the WebviewWindow owns the NSWindow. AppKit calls run on the
    // main thread. AX uses the top left of the first display as its origin.
    unsafe {
        let screens: *mut AnyObject = msg_send![class!(NSScreen), screens];
        let primary: *mut AnyObject = msg_send![screens, firstObject];
        if primary.is_null() {
            return None;
        }
        let screen: NSRect = msg_send![primary, frame];
        let (frame, p, target) = match point {
            CursorPoint::Normalized(p) => (screen, p, None),
            CursorPoint::Desktop(at) => {
                // NSEvent uses AppKit points with a bottom-left origin. The
                // desktop backend uses top-left points relative to display 0.
                let pos: NSPoint = match at {
                    Some([x, y]) => NSPoint::new(x.into(), screen.size.height - f64::from(y)),
                    None => msg_send![class!(NSEvent), mouseLocation],
                };
                let count: usize = msg_send![screens, count];
                let mut found = None;
                for i in 0..count {
                    let display: *mut AnyObject = msg_send![screens, objectAtIndex: i];
                    let frame: NSRect = msg_send![display, frame];
                    let x = (pos.x - frame.origin.x) / frame.size.width;
                    let y = 1. - (pos.y - frame.origin.y) / frame.size.height;
                    if (0.0..1.0).contains(&x) && (0.0..=1.0).contains(&y) {
                        found = Some((frame, [x, y], None));
                        break;
                    }
                }
                found?
            }
            CursorPoint::Screen(at) => {
                let id = u32::try_from(at.window?).ok()?;
                let [x, y, w, h] = at.bounds;
                if !at.bounds.iter().all(|v| v.is_finite()) || w <= 0. || h <= 0. {
                    return None;
                }
                let frame = NSRect::new(
                    NSPoint::new(x, screen.size.height - y - h),
                    NSSize::new(w, h),
                );
                (
                    frame,
                    [(at.position[0] - x) / w, (at.position[1] - y) / h],
                    Some(id),
                )
            }
        };
        if !p.iter().all(|v| (0.0..=1.0).contains(v)) {
            return None;
        }
        let current: NSRect = msg_send![window, frame];
        if current != frame {
            let _: () = msg_send![window, setFrame: frame, display: true];
        }
        if let Some(id) = target {
            if !place_above(app, id) {
                return None;
            }
        } else {
            // A desktop action addresses the visible screen itself.
            let _: () = msg_send![window, orderFrontRegardless];
        }
        Some(p)
    }
}

#[cfg(not(target_os = "macos"))]
fn normalized(app: &AppHandle, point: CursorPoint) -> Option<[f64; 2]> {
    let [x, y] = match point {
        CursorPoint::Normalized(p) => return Some(p),
        CursorPoint::Desktop(Some([x, y])) => [x.into(), y.into()],
        CursorPoint::Desktop(None) => {
            let pos = app.cursor_position().ok()?;
            [pos.x, pos.y]
        }
        CursorPoint::Screen(at) => {
            #[cfg(target_os = "windows")]
            {
                #[link(name = "user32")]
                unsafe extern "system" {
                    fn GetForegroundWindow() -> *mut std::ffi::c_void;
                }
                // SAFETY: GetForegroundWindow takes no parameters and returns a borrowed HWND.
                if at.window? != unsafe { GetForegroundWindow() } as usize as u64 {
                    return None;
                }
            }
            #[cfg(not(target_os = "windows"))]
            if !at.active {
                return None;
            }
            at.position
        }
    };
    let window = app.get_webview_window("computer-glow")?;
    let size = window.inner_size().ok()?;
    // UI Automation reports physical pixels. AT-SPI on Wayland reports
    // compositor coordinates; the layer is anchored to the origin monitor.
    #[cfg(target_os = "linux")]
    let scale = if crate::ipc::layer_shell::available() {
        window.scale_factor().ok()?
    } else {
        1.
    };
    #[cfg(not(target_os = "linux"))]
    let scale = 1.;
    let (ox, oy) = if cfg!(windows) || std::env::var_os("WAYLAND_DISPLAY").is_none() {
        let origin = window.inner_position().ok()?;
        (f64::from(origin.x), f64::from(origin.y))
    } else {
        (0., 0.)
    };
    let p = [
        (x * scale - ox) / f64::from(size.width),
        (y * scale - oy) / f64::from(size.height),
    ];
    p.iter().all(|v| (0.0..=1.0).contains(v)).then_some(p)
}

pub(super) fn clear_cursor(app: &AppHandle) {
    let state = app.state::<OverlayState>();
    let mut slot = state.0.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(o) = slot.as_mut() {
        o.pending_move = None;
        o.pending_keys = None;
        o.moving = None;
        #[cfg(target_os = "macos")]
        {
            o.target = None;
        }
        if o.cursor_ready {
            let _ = cursor(app, "window.cursor.clear()".into());
        }
    }
}

fn move_cursor(app: &AppHandle, overlay: &mut Overlay, point: CursorPoint, ack: Option<Ack>) {
    use std::sync::atomic::{AtomicU32, Ordering};
    static NEXT_MOVE: AtomicU32 = AtomicU32::new(1);
    if ack.as_ref().is_some_and(Ack::is_closed) {
        return;
    }
    let config = settings();
    if !config.enabled || !config.show_cursor {
        if let Some(tx) = ack {
            let _ = tx.send(Err("cursor disabled".into()));
        }
        return;
    }
    let move_id = ack
        .as_ref()
        .map(|_| NEXT_MOVE.fetch_add(1, Ordering::Relaxed));
    let call = match move_id {
        Some(id) => format!("window.cursor.move({{x}},{{y}},{},{id})", config.smooth),
        None => format!("window.cursor.move({{x}},{{y}},{})", config.smooth),
    };
    let result = normalized(app, point)
        .ok_or_else(|| "target window or cursor position unavailable".to_owned())
        .and_then(|[x, y]| {
            let script = call
                .replace("{x}", &x.to_string())
                .replace("{y}", &y.to_string());
            cursor(app, script)
        });
    #[cfg(target_os = "macos")]
    {
        let target = match point {
            CursorPoint::Screen(at) if result.is_ok() => {
                at.window.and_then(|id| u32::try_from(id).ok())
            }
            _ => None,
        };
        if !overlay.following && target.is_some() {
            overlay.following = true;
            follow_window(app.clone(), overlay.stop.clone());
        }
        overlay.target = target;
    }
    if result.is_err() {
        let _ = cursor(app, "window.cursor.clear()".into());
    }
    match (ack, move_id, result) {
        (Some(tx), Some(id), Ok(())) => {
            overlay.moving = Some((id, tx));
        }
        (Some(tx), _, res) => {
            overlay.moving = None;
            let _ = tx.send(res);
        }
        (None, _, _) => {}
    }
}

fn show_keys(app: &AppHandle, overlay: &mut Overlay, caps: Vec<String>) {
    let config = settings();
    if !config.enabled || !config.show_cursor || !overlay.stop.active() {
        return;
    }
    if !overlay.cursor_ready {
        overlay.pending_keys = Some((caps, false));
        return;
    }
    // A shortcut has no pointer target. Stop tracking an earlier background
    // window and use the display-sized, non-activating overlay.
    #[cfg(target_os = "macos")]
    {
        overlay.target = None;
        if normalized(app, CursorPoint::Normalized([0.5, 0.5])).is_none() {
            return;
        }
    }
    let _ = cursor(
        app,
        format!("window.cursor.keys({})", serde_json::json!(caps)),
    );
}

#[tauri::command]
pub fn computer_cursor_ready(window: tauri::WebviewWindow) {
    if window.label() != "computer-glow" {
        return;
    }
    let app = window.app_handle();
    let state = app.state::<OverlayState>();
    let mut slot = state.0.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(overlay) = slot.as_mut().filter(|o| o.stop.active()) {
        overlay.cursor_ready = true;
        if let Some((point, tx)) = overlay.pending_move.take() {
            move_cursor(app, overlay, point, tx);
        }
        if let Some((caps, released)) = overlay.pending_keys.take() {
            show_keys(app, overlay, caps);
            if released {
                let _ = cursor(app, "window.cursor.keysUp()".into());
            }
        }
    }
}

/// A late paint from a cancelled move cannot release a newer action.
#[tauri::command]
pub fn computer_cursor_settled(window: tauri::WebviewWindow, id: u32) {
    if window.label() != "computer-glow" {
        return;
    }
    let state = window.state::<OverlayState>();
    let mut slot = state.0.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, tx)) = slot
        .as_mut()
        .and_then(|o| o.moving.take_if(|(token, _)| *token == id))
    {
        let _ = tx.send(Ok(()));
    }
}

/// A late paint from a cancelled capture cannot release a newer screenshot.
#[tauri::command]
pub fn computer_cursor_hidden(window: tauri::WebviewWindow, id: u32) {
    if window.label() != "computer-glow" {
        return;
    }
    let state = window.state::<OverlayState>();
    let mut slot = state.0.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, tx)) = slot
        .as_mut()
        .and_then(|o| o.hidden.take_if(|(token, _)| *token == id))
    {
        let _ = tx.send(Ok(()));
    }
}

pub fn install(app: &AppHandle) {
    #[cfg(target_os = "macos")]
    {
        let gui = app.clone();
        husk_device::desktop::install_main_thread(move |job| {
            gui.run_on_main_thread(job).map_err(|e| e.to_string())
        });
    }
    app.manage(OverlayState::default());
    #[cfg(target_os = "macos")]
    window_order::install(app);
    let app = app.clone();
    husk_device::desktop::install_overlay(move |event| {
        let handle = app.clone();
        if let Err(error) = app.run_on_main_thread(move || handle_event(&handle, event)) {
            tracing::error!(%error, "desktop cursor dispatch failed");
        }
    });
}

pub(super) fn handle_event(app: &AppHandle, event: OverlayEvent) {
    let state = app.state::<OverlayState>();
    match event {
        #[cfg(target_os = "macos")]
        OverlayEvent::BeforeClick(stop, target, ack) => {
            let take = || {
                let mut slot = state.0.lock().unwrap_or_else(|e| e.into_inner());
                let o = slot.as_mut().filter(|o| o.stop.same(&stop))?;
                Some(o.click_order.take())
            };
            let Some(previous) = take() else { return };
            drop(previous);
            if !stop.active() || ack.is_closed() {
                return;
            }
            // AppKit can send focus notifications synchronously. Do not hold
            // the overlay lock when changing the window level.
            let order = window_order::ClickOrder::begin(app, target);
            let mut slot = state.0.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(o) = slot.as_mut().filter(|o| o.stop.same(&stop)) {
                if ack.send(Ok(())).is_ok() {
                    o.click_order = order;
                }
            }
        }
        #[cfg(target_os = "macos")]
        OverlayEvent::AfterClick(stop) => {
            let order = state
                .0
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .as_mut()
                .filter(|o| o.stop.same(&stop))
                .and_then(|o| o.click_order.take());
            drop(order);
        }
        OverlayEvent::Show(stop) => {
            if !stop.active() || !settings().enabled {
                return;
            }
            let mut slot = state.0.lock().unwrap_or_else(|e| e.into_inner());
            if slot.as_ref().is_some_and(|o| o.stop.same(&stop)) {
                return;
            }
            let previous = slot.replace(Overlay {
                stop,
                cursor_ready: false,
                #[cfg(target_os = "macos")]
                target: None,
                #[cfg(target_os = "macos")]
                following: false,
                #[cfg(target_os = "macos")]
                click_order: None,
                pending_move: None,
                pending_keys: None,
                moving: None,
                hidden: None,
            });
            drop(slot);
            if previous.is_some() {
                close_cursor(app);
            }
            if let Err(error) = spawn_glow(app) {
                tracing::warn!(%error, "desktop cursor unavailable");
                close_cursor(app);
            }
        }
        OverlayEvent::Keys(stop, caps) => {
            let mut slot = state.0.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(o) = slot.as_mut().filter(|o| o.stop.same(&stop)) {
                show_keys(app, o, caps);
            }
        }
        OverlayEvent::KeysUp(stop) => {
            let mut slot = state.0.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(o) = slot.as_mut().filter(|o| o.stop.same(&stop)) {
                if let Some((_, released)) = &mut o.pending_keys {
                    *released = true;
                } else if o.cursor_ready {
                    let _ = cursor(app, "window.cursor.keysUp()".into());
                }
            }
        }
        OverlayEvent::Move(stop, point, ack) => {
            let mut slot = state.0.lock().unwrap_or_else(|e| e.into_inner());
            let Some(o) = slot
                .as_mut()
                .filter(|o| o.stop.same(&stop) && stop.active())
            else {
                return;
            };
            o.pending_keys = None;
            if o.cursor_ready {
                move_cursor(app, o, point, ack);
            } else if app.get_webview_window("computer-glow").is_some() {
                o.pending_move = Some((point, ack));
            } else if let Some(tx) = ack {
                let _ = tx.send(Err("cursor window unavailable".into()));
            }
        }
        OverlayEvent::Hover(ref stop)
        | OverlayEvent::Click(ref stop)
        | OverlayEvent::Scroll(ref stop, _) => {
            let config = settings();
            if config.enabled
                && config.show_cursor
                && state.0.lock().is_ok_and(|slot| {
                    slot.as_ref()
                        .is_some_and(|o| o.stop.same(stop) && stop.active() && o.cursor_ready)
                })
            {
                let script = match event {
                    OverlayEvent::Hover(_) => "window.cursor.hover()",
                    OverlayEvent::Click(_) if config.click_feedback => "window.cursor.click()",
                    OverlayEvent::Scroll(_, ScrollDir::Down) => "window.cursor.scroll(0)",
                    OverlayEvent::Scroll(_, ScrollDir::Left) => "window.cursor.scroll(90)",
                    OverlayEvent::Scroll(_, ScrollDir::Up) => "window.cursor.scroll(180)",
                    OverlayEvent::Scroll(_, ScrollDir::Right) => "window.cursor.scroll(270)",
                    _ => return,
                };
                let _ = cursor(app, script.into());
            }
        }
        OverlayEvent::HideCursor(tx) => {
            use std::sync::atomic::{AtomicU32, Ordering};
            static NEXT: AtomicU32 = AtomicU32::new(1);
            let mut slot = state.0.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(o) = slot.as_mut().filter(|o| o.cursor_ready) {
                let id = NEXT.fetch_add(1, Ordering::Relaxed);
                match cursor(app, format!("window.cursor.hide({id})")) {
                    Ok(()) => o.hidden = Some((id, tx)),
                    Err(e) => {
                        let _ = tx.send(Err(e));
                    }
                }
            } else {
                let _ = tx.send(Ok(()));
            }
        }
        OverlayEvent::RestoreCursor => {
            let mut slot = state.0.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(o) = slot.as_mut().filter(|o| o.cursor_ready && o.stop.active()) {
                o.hidden = None;
                let _ = cursor(app, "window.cursor.restore()".into());
            }
        }
        OverlayEvent::Close(stop) => {
            let old = state
                .0
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .take_if(|o| o.stop.same(&stop));
            if old.is_some() {
                close_cursor(app);
            }
        }
    }
}

#[cfg(test)]
#[allow(dead_code)]
pub fn active(app: &AppHandle) -> Option<StopHandle> {
    app.state::<OverlayState>()
        .0
        .lock()
        .ok()?
        .as_ref()
        .map(|o| o.stop.clone())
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
        close_cursor(&app);
    }
    Ok(())
}
