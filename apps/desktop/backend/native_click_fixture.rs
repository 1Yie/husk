//! One borderless 320×160 WKWebView. No global mouse input or screen capture.
//! AppKit delivery exercises WebKit without TCC grants. The optional NativeTurn
//! path also exercises the production snapshot, preview and pointer backend.
use husk_device::NativeTurn;
use objc2::{class, msg_send, runtime::AnyObject};
use objc2_foundation::{NSPoint, NSString};
use serde_json::{json, Value};
use std::time::{Duration, Instant};
use tauri::WebviewWindow;
use tokio::{sync::oneshot, time::sleep};

#[link(name = "ApplicationServices", kind = "framework")]
extern "C" {
    fn AXIsProcessTrusted() -> bool;
    fn CGPreflightPostEventAccess() -> bool;
    fn CGPreflightScreenCaptureAccess() -> bool;
}

// Installs and observes controls only. Input must reach WebKit from AppKit.
// A second click at the old position or on the adjacent button is a miss.
const INSTALL: &str = r#"
(() => {
    if (document.readyState !== 'complete' || innerWidth !== 320 || innerHeight !== 160)
        return [document.readyState, innerWidth, innerHeight];
    if (Array.isArray(window.receipt)) return true;
    document.body.innerHTML = `
      <style>
        button { appearance:none; position:fixed; padding:0; border:0;
                 background:#dc2626; width:14px; height:14px; top:51px }
        #target { left:48px; background:#00cc00 }
      </style>
      <button style="left:48px" aria-label="Old location"></button>
      <button style="left:64px" aria-label="Neighbor"></button>
      <button style="left:242px;top:92px" aria-label="Second neighbor"></button>
      <button id="target" aria-label="Target"></button>`;
    const button = document.getElementById('target');
    window.receipt = [];
    const markReady = () => {
        window.targetPainted = false;
        requestAnimationFrame(() => requestAnimationFrame(() => {
            window.targetPainted = true;
        }));
    };
    markReady();
    for (const type of ['mousedown', 'mouseup', 'click']) {
        document.addEventListener(type, e => {
            receipt.push([type, e.isTrusted && e.target === button, e.clientX, e.clientY]);
            if (type === 'click' && e.target === button) {
                button.style.left = '258px';
                button.style.top = '92px';
                markReady();
            }
        }, true);
    }
    return true;
})()
"#;

async fn evaluate(win: &WebviewWindow, js: &str) -> String {
    let (tx, rx) = oneshot::channel();
    let tx = std::sync::Mutex::new(Some(tx));
    win.eval_with_callback(js, move |result| {
        if let Some(tx) = tx.lock().unwrap().take() {
            let _ = tx.send(result);
        }
    })
    .unwrap();
    // During the initial navigation Wry queues the script without retaining
    // its callback. Only the idempotent fixture installation may be retried.
    match rx.await {
        Ok(result) => result,
        Err(_) if js == INSTALL => String::new(),
        Err(err) => panic!("fixture observation lost its callback: {err}"),
    }
}

async fn window_identity(win: &WebviewWindow) -> (String, isize) {
    let (tx, rx) = oneshot::channel();
    let target = win.clone();
    win.run_on_main_thread(move || {
        let ns = target.ns_window().unwrap().cast::<AnyObject>();
        // SAFETY: Read getters on this process's live window on AppKit's thread.
        let (name, number) = unsafe {
            let app: *mut AnyObject = msg_send![class!(NSRunningApplication), currentApplication];
            let name: *const NSString = msg_send![app, localizedName];
            let number: isize = msg_send![ns, windowNumber];
            (name.as_ref().unwrap().to_string(), number)
        };
        tx.send((name, number)).unwrap();
    })
    .unwrap();
    let (name, number) = rx.await.unwrap();
    assert!(!name.trim().is_empty() && number > 0);
    (name, number)
}

async fn local_click(win: &WebviewWindow, [x, y]: [u32; 2], event_number: isize) {
    // Use the same move / settle / down / up cadence as the production sender.
    for kind in [5usize, 1, 2] {
        let (tx, rx) = oneshot::channel();
        let target = win.clone();
        win.run_on_main_thread(move || {
            let ns = target.ns_window().unwrap().cast::<AnyObject>();
            let point = NSPoint::new(f64::from(x), 160. - f64::from(y));
            // SAFETY: Events are created and synchronously dispatched to the
            // retained fixture's NSWindow on its main thread, never to the system.
            unsafe {
                let number: isize = msg_send![ns, windowNumber];
                let info: *mut AnyObject = msg_send![class!(NSProcessInfo), processInfo];
                let timestamp: f64 = msg_send![info, systemUptime];
                let event: *mut AnyObject = msg_send![class!(NSEvent),
                    mouseEventWithType: kind,
                    location: point,
                    modifierFlags: 0usize,
                    timestamp: timestamp,
                    windowNumber: number,
                    context: std::ptr::null_mut::<AnyObject>(),
                    eventNumber: event_number,
                    clickCount: if kind == 5 { 0isize } else { 1isize },
                    pressure: if kind == 1 { 1f32 } else { 0f32 }
                ];
                assert!(!event.is_null());
                let _: () = msg_send![ns, sendEvent: event];
            }
            tx.send(()).unwrap();
        })
        .unwrap();
        rx.await.unwrap();
        match kind {
            5 => sleep(Duration::from_millis(60)).await,
            1 => sleep(Duration::from_millis(15)).await,
            _ => (),
        }
    }
}

async fn native_click(turn: &NativeTurn, app: &str, number: isize, [x, y]: [u32; 2]) -> Value {
    // Check the actual screenshot's pixel grid and wait for WebKit's paint,
    // which can lag behind the DOM callback. Only observation can be retried.
    let deadline = Instant::now() + Duration::from_secs(3);
    let request = loop {
        let shot = turn
            .execute(
                "screenshot",
                json!({"app":app, "window_id":number.to_string()}),
            )
            .await
            .unwrap();
        let image = image::load_from_memory(&shot.image.unwrap())
            .unwrap()
            .to_rgb8();
        let at = [x * image.width() / 320, y * image.height() / 160];
        let [r, g, b] = image.get_pixel(at[0], at[1]).0;
        if g > 150 && r < 100 && b < 100 {
            let id: u64 = shot
                .text
                .split_once("snapshot_id=")
                .unwrap()
                .1
                .split_whitespace()
                .next()
                .unwrap()
                .parse()
                .unwrap();
            break json!({"app":app, "action":"left_click","snapshot_id":id,"coordinate":at});
        }
        assert!(
            Instant::now() < deadline,
            "target missing from test window screenshot"
        );
        sleep(Duration::from_millis(50)).await;
    };
    turn.execute("computer", request.clone()).await.unwrap();
    request
}

pub async fn exercise(win: WebviewWindow, mode: &str) {
    assert!(matches!(mode, "local" | "native"));
    if mode == "native" {
        // SAFETY: These are non-prompting preflights. Fail before capture or
        // posting if this executable lacks any required grant.
        let grants = unsafe {
            (
                AXIsProcessTrusted(),
                CGPreflightPostEventAccess(),
                CGPreflightScreenCaptureAccess(),
            )
        };
        assert_eq!(
            grants,
            (true, true, true),
            "macOS click permissions (AX, post event, capture)"
        );
    }
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        let state = evaluate(&win, INSTALL).await;
        if state == "true" {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "click fixture failed to load: {state}"
        );
        sleep(Duration::from_millis(25)).await;
    }
    let (app, number) = window_identity(&win).await;
    let tmp = tempfile::tempdir().unwrap();
    let turn = NativeTurn::new(&tmp.path().canonicalize().unwrap(), -1, false).unwrap();
    let mut expected = vec![];
    for [x, y] in [[55, 58], [265, 99]] {
        let ready =
            format!("window.targetPainted && document.elementFromPoint({x}, {y})?.id === 'target'");
        let deadline = Instant::now() + Duration::from_secs(3);
        while evaluate(&win, &ready).await != "true" {
            assert!(
                Instant::now() < deadline,
                "WebKit did not paint the expected target"
            );
            sleep(Duration::from_millis(20)).await;
        }
        let stale = if mode == "native" {
            native_click(&turn, &app, number, [x, y]).await
        } else {
            local_click(&win, [x, y], 1 + (expected.len() / 3) as isize).await;
            // The unprivileged run has no snapshot to dispatch against.
            json!({"app":app,"action":"left_click","snapshot_id":1,"coordinate":[x,y]})
        };
        for kind in ["mousedown", "mouseup", "click"] {
            expected.push(json!([kind, true, x, y]));
        }
        let deadline = Instant::now() + Duration::from_secs(3);
        let receipt = async || {
            serde_json::from_str::<Vec<Value>>(&evaluate(&win, "window.receipt").await).unwrap()
        };
        loop {
            let actual = receipt().await;
            assert!(expected.starts_with(&actual), "unexpected input {actual:?}");
            if actual == expected {
                break;
            }
            assert!(Instant::now() < deadline, "incomplete click {actual:?}");
            sleep(Duration::from_millis(25)).await;
        }
        let reason = turn
            .execute("computer", stale)
            .await
            .err()
            .expect("stale click accepted");
        assert!(reason.contains("stale"), "{reason}");
        sleep(Duration::from_millis(200)).await;
        assert_eq!(receipt().await, expected, "duplicate click or stale replay");
    }
    println!("Verified {mode} clicks on moving WKWebView target and stale rejection");
}
