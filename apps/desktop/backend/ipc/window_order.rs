//! Shield an already focused chat during one background click. Never activate,
//! show or refocus an inactive chat.
use super::{visible_windows, OverlayState};
use objc2::{class, msg_send, runtime::AnyObject, MainThreadMarker};
use std::{
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};
use tauri::{AppHandle, Manager, WebviewWindow};

// One level above ordinary windows, below floating panels. Do not override
// a custom level, or reset one another feature chose during the click.
const NORMAL: isize = 0;
const PROTECTED: isize = NORMAL + 1;

pub(super) struct ClickOrder {
    chat: WebviewWindow,
    number: isize,
    target: u32,
    above: Vec<u32>,
    token: u64,
}

fn frontmost() -> bool {
    // SAFETY: both callers run on AppKit's main thread. A synthetic key
    // window alone is not evidence that the user is working in Husk.
    unsafe {
        let workspace: *mut AnyObject = msg_send![class!(NSWorkspace), sharedWorkspace];
        let app: *mut AnyObject = msg_send![workspace, frontmostApplication];
        if app.is_null() {
            return false;
        }
        let pid: i32 = msg_send![app, processIdentifier];
        pid == std::process::id() as i32
    }
}

fn directly_above(
    windows: &[u32],
    chat: u32,
    target: u32,
    glow: Option<u32>,
    above: &[u32],
) -> bool {
    windows
        .iter()
        .copied()
        .filter(|id| Some(*id) != glow && !above.contains(id))
        .skip_while(|id| *id != chat)
        .nth(1)
        == Some(target)
}

impl ClickOrder {
    pub(super) fn begin(app: &AppHandle, target: u32) -> Option<Self> {
        let _main = MainThreadMarker::new()?;
        let chat = app.get_webview_window("main")?;
        let ns = chat.ns_window().ok()?.cast::<AnyObject>();
        // SAFETY: chat owns the NSWindow throughout this AppKit main-thread call.
        let number: isize = unsafe {
            let key: bool = msg_send![ns, isKeyWindow];
            let visible: bool = msg_send![ns, isVisible];
            let minimized: bool = msg_send![ns, isMiniaturized];
            let level: isize = msg_send![ns, level];
            if !key || !visible || minimized || level != NORMAL || !frontmost() {
                return None;
            }
            msg_send![ns, windowNumber]
        };
        let windows = visible_windows();
        let id = u32::try_from(number).ok()?;
        let index = windows.iter().position(|&w| w == id)?;
        if !windows[index + 1..].contains(&target) {
            return None;
        }
        // SAFETY: only change the level of the existing key window, on the main thread.
        unsafe {
            let _: () = msg_send![ns, setLevel: PROTECTED];
        }
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let token = NEXT.fetch_add(1, Ordering::Relaxed);
        // Cancellation or a stalled driver may skip the matching after callback.
        let handle = app.clone();
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(Duration::from_secs(2)).await;
            let gui = handle.clone();
            let _ = handle.run_on_main_thread(move || release(&gui, Some(token)));
        });
        Some(Self {
            chat,
            number,
            target,
            token,
            above: windows[..index].to_vec(),
        })
    }
}

impl Drop for ClickOrder {
    fn drop(&mut self) {
        let chat = self.chat.clone();
        let number = self.number;
        let target = self.target;
        let above = std::mem::take(&mut self.above);
        let _ = self.chat.run_on_main_thread(move || {
            let Ok(ptr) = chat.ns_window() else { return };
            let ns = ptr.cast::<AnyObject>();
            // SAFETY: verify this is still the same live NSWindow, even when
            // hidden. Changing its level does not request keyboard focus.
            unsafe {
                let current: isize = msg_send![ns, windowNumber];
                let level: isize = msg_send![ns, level];
                if current == number && level == PROTECTED {
                    // Lowering the level alone can place the key window behind
                    // the target. Keep their current order in the same AppKit
                    // turn, only while this is still the user's visible chat.
                    let key: bool = msg_send![ns, isKeyWindow];
                    let visible: bool = msg_send![ns, isVisible];
                    let glow = chat
                        .app_handle()
                        .get_webview_window("computer-glow")
                        .and_then(|view| {
                            let ptr = view.ns_window().ok()?.cast::<AnyObject>();
                            let id: isize = msg_send![ptr, windowNumber];
                            u32::try_from(id).ok()
                        });
                    let keep_above = key
                        && visible
                        && frontmost()
                        && directly_above(&visible_windows(), number as u32, target, glow, &above);
                    let _: () = msg_send![ns, setLevel: NORMAL];
                    if keep_above {
                        let _: () = msg_send![ns, orderWindow: 1isize, relativeTo: target as isize];
                    }
                }
            }
        });
    }
}

fn release(app: &AppHandle, token: Option<u64>) {
    let state = app.state::<OverlayState>();
    let guard = state
        .0
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_mut()
        .and_then(|o| {
            o.click_order
                .take_if(|g| token.is_none_or(|t| t == g.token))
        });
    drop(guard);
}

pub(super) fn install(app: &AppHandle) {
    if let Some(chat) = app.get_webview_window("main") {
        let handle = app.clone();
        chat.on_window_event(move |event| {
            if matches!(event, tauri::WindowEvent::Focused(false)) {
                release(&handle, None);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::directly_above;

    #[test]
    fn preserve_only_the_existing_order_across_the_cursor() {
        assert!(directly_above(&[2, 1, 4, 3], 2, 3, Some(4), &[1]));
        assert!(directly_above(&[1, 2, 3], 2, 3, None, &[]));
        assert!(directly_above(&[1, 2, 4, 3], 2, 3, Some(4), &[]));
        assert!(!directly_above(&[2, 1, 3], 2, 3, Some(4), &[]));
        assert!(!directly_above(&[3, 2], 2, 3, None, &[]));
        assert!(!directly_above(&[2], 2, 3, None, &[]));
        assert!(!directly_above(&[3], 2, 3, None, &[]));
    }
}
