//! Opt-in native regressions. Only the explicit macOS click fixture receives
//! input. Its optional capture path targets its own test window exclusively.
#[cfg(target_os = "macos")]
mod native_click_fixture;

#[cfg(target_os = "linux")]
mod ipc {
    pub mod layer_shell;
}

#[path = "ipc/overlay.rs"]
#[allow(dead_code, unused_imports)]
mod overlay;

#[path = "ipc/computer_settings.rs"]
#[allow(dead_code, unused_imports)]
mod computer_settings;
#[allow(dead_code, unused_imports)]
mod kernel;
#[allow(dead_code)]
mod lifecycle;
#[path = "ipc/managed.rs"]
#[allow(dead_code, unused_imports)]
mod managed;

// The blank test window never receives application IPC privileges.
fn local_application(_: &tauri::Webview) -> Result<(), String> {
    Err("No renderer IPC in native fixture".into())
}

// Launched by windows_ui.py --native-wait with a disposable, already running
// Core and a loopback-only provider. No JS timers, screen capture or input.
fn exercise_window(app: tauri::AppHandle, root: std::path::PathBuf) {
    use husk_ipc::window::Window;
    use serde_json::json;
    use std::{
        thread::sleep,
        time::{Duration, Instant},
    };
    use tauri::Manager;

    let main = app.get_webview_window("main").unwrap();
    let (owner, mut events) = Window::connect_to(true, Some(&root), true).unwrap();
    let id = owner.selection().active;
    let driver = app.state::<managed::Connections>();
    let until = |state: &str, condition: &dyn Fn() -> bool| {
        let deadline = Instant::now() + Duration::from_secs(3);
        while !condition() {
            assert!(Instant::now() < deadline, "timed out waiting for {state}");
            sleep(Duration::from_millis(25));
        }
    };
    owner
        .call(json!({"op":"command","path":root,"id":id,
        "payload":{"SetPermissionMode":{"mode":"bypassPermissions"}}}))
        .unwrap();
    // The command receipt confirms admission. Wait for the session actor
    // to apply the mode before submitting the first device prompt.
    let info = owner
        .call(json!({"op":"model_info","path":root,"id":id,
        "payload":{"after_changes":true}}))
        .unwrap();
    assert_eq!(info["active_permission_mode"], "bypassPermissions");
    // AppKit can take longer than a fixed sleep to finish a transition.
    // Distinguish a missed minimize from a later unwanted restore. Submit
    // each state change once, then only read the window state.
    let restored = || !main.is_minimized().unwrap() && main.is_visible().unwrap();
    let minimize = || {
        main.minimize().unwrap();
        until("window minimization", &|| main.is_minimized().unwrap());
    };
    until("a restored window", &restored);
    owner
        .call_command(json!({"op":"command","path":root,"id":id,
        "payload":{"Prompt":{"text":"auto-proof-wait"}},"request_id":"wait-auto",
        "native":{"computer":true,"browser":false}}))
        .unwrap();
    let wait_for = |events: &mut husk_ipc::window::Events, duration| loop {
        let event = events.receive().unwrap();
        let done = &event["event"]["ToolCallFinished"];
        if done["name"] == "computer" {
            assert_eq!(done["ok"], true, "{done}");
            assert!(
                done["content"]
                    .as_str()
                    .unwrap()
                    .contains(&format!("waited {duration}ms")),
                "{done}"
            );
            break;
        }
    };
    loop {
        let event = events.receive().unwrap();
        if event["control"] == "device_ready" {
            assert_eq!(event["browser"], false);
            minimize();
            driver
                .attach(&app, &owner, event["ticket"].as_str().unwrap(), false)
                .unwrap();
            break;
        }
    }
    wait_for(&mut events, 20);
    assert!(
        main.is_minimized().unwrap(),
        "auto wait restored the window"
    );
    main.unminimize().unwrap();
    until("a restored window", &restored);
    let start = |text: &str, key: &str| {
        until("previous turn to finish", &|| {
            overlay::active(&app).is_none()
        });
        let receipt = driver
            .submit(
                Some(owner.clone()),
                root.clone(),
                id,
                text,
                key,
                None,
                false,
            )
            .unwrap();
        assert!(
            receipt.get("device").is_none(),
            "renderer should not own the desktop"
        );
        until("active turn", &|| overlay::active(&app).is_some());
    };
    start("/computer native-long-wait", "wait-explicit");
    minimize();
    wait_for(&mut events, 5500);
    assert!(
        main.is_minimized().unwrap(),
        "long wait restored the window"
    );
    wait_for(&mut events, 25);
    assert!(
        main.is_minimized().unwrap(),
        "next wait restored the window"
    );
    main.unminimize().unwrap();
    until("a restored window", &restored);
    start("/computer native-stop-wait", "wait-stop");
    main.close().unwrap();
    until("window to be parked", &|| !main.is_visible().unwrap());
    sleep(Duration::from_millis(350));
    assert!(overlay::active(&app).is_some(), "parking stopped the turn");
    let stopped = Instant::now();
    overlay::stop_computer_control(app.clone()).unwrap();
    loop {
        let event = events.receive().unwrap();
        let done = &event["event"]["ToolCallFinished"];
        if done["name"] == "computer" {
            assert_eq!(done["ok"], false, "{done}");
            assert!(stopped.elapsed() < Duration::from_secs(2));
            break;
        }
    }
    println!("Native waits completed without renderer polling");
}

async fn exercise(app: tauri::AppHandle) {
    use agent_llm_core::types::StreamChunk;
    use husk_host::{
        command::UiCommand,
        session::{SessionActor, SessionConfig},
    };
    use std::{
        sync::{atomic::Ordering, Arc},
        time::Duration,
    };
    use tauri::Manager;
    #[cfg(target_os = "macos")]
    if let Ok(mode) = std::env::var("HUSK_TEST_CLICK_FIXTURE") {
        native_click_fixture::exercise(app.get_webview_window("fixture").unwrap(), &mode).await;
        return;
    }
    if let Some(root) = std::env::var_os("HUSK_TEST_DEVICE_WORKSPACE") {
        tauri::async_runtime::spawn_blocking(move || exercise_window(app, root.into()))
            .await
            .unwrap();
        return;
    }
    if std::env::var_os("HUSK_TEST_MANAGED_WAIT").is_some() {
        // Test native stop propagation with a cancellable wait only. No input,
        // screen capture, app enumeration or external model is required.
        let root = tempfile::tempdir().unwrap();
        let device = Arc::new(husk_device::NativeTurn::new(root.path(), -1, false).unwrap());
        assert!(device
            .execute("browser_snapshot", serde_json::json!({}))
            .await
            .is_err());
        let task = device.clone();
        let wait = tokio::spawn(async move {
            task.execute(
                "computer",
                serde_json::json!({"action":"wait","duration_ms":10000}),
            )
            .await
        });
        tokio::time::timeout(Duration::from_secs(4), async {
            while overlay::active(&app).is_none() {
                assert!(!wait.is_finished(), "native wait finished before stop");
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await
        .unwrap();
        #[cfg(target_os = "macos")]
        if std::env::var_os("HUSK_TEST_CLICK_ORDER").is_some() {
            exercise_click_order(&app).await;
        }
        overlay::stop_computer_control(app.clone()).unwrap();
        assert!(device.stopped());
        assert!(tokio::time::timeout(Duration::from_secs(2), wait)
            .await
            .unwrap()
            .unwrap()
            .is_err());
        assert!(device
            .execute("ui_snapshot", serde_json::json!({}))
            .await
            .is_err());
        println!("Managed wait stopped and later device calls rejected");
        return;
    }
    let fixture = app.get_webview_window("fixture").unwrap();
    fixture.set_focus().unwrap();
    tokio::time::timeout(Duration::from_secs(3), async {
        while !fixture.is_focused().unwrap() {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .expect("a focused WebView is required to exercise in-process AX callbacks");
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path();
    let provider = Arc::new(agent_testkit::ScriptedProvider::new());
    provider.push_script(vec![
        StreamChunk::ToolCallDelta {
            slot: 0,
            id: Some("apps".into()),
            name: Some("ui_snapshot".into()),
            args_delta: "{}".into(),
        },
        StreamChunk::Done {
            prompt_tokens: None,
            completion_tokens: None,
            cached_tokens: None,
        },
    ]);
    provider.push_script(vec![
        StreamChunk::ToolCallDelta {
            slot: 0,
            id: Some("wait".into()),
            name: Some("computer".into()),
            args_delta: r#"{"action":"wait","duration_ms":10000}"#.into(),
        },
        StreamChunk::Done {
            prompt_tokens: None,
            completion_tokens: None,
            cached_tokens: None,
        },
    ]);
    provider.script_text("done");
    let (mut actor, mut channels) = SessionActor::spawn(SessionConfig {
        workspace_root: path.into(),
        paths: agent_paths::AppPaths::new(path.join("cfg"), path.join("data"), ".husk"),
        provider,
        provider_name: "test".into(),
        model: "test".into(),
        temperature: 0.0,
        permission_mode: "bypassPermissions".into(),
        agent_mode: "build".into(),
        track_dirty: false,
        thinking_level: None,
        thinking_level_map: None,
        context_window: None,
        compact_at: None,
        approval_timeout: None,
        question_timeout: None,
        model_input: vec![],
        model_params: None,
        plugins: None,
        queued_prompts: vec![],
        memory_enabled: false,
        memory_distill: false,
    });
    let cancel = actor.cancel_writer();
    let run = tokio::spawn(async move {
        actor
            .handle(UiCommand::Prompt {
                text: "wait".into(),
            })
            .await;
    });
    tokio::time::timeout(Duration::from_secs(5), async {
        while overlay::active(&app).is_none() || app.get_webview_window("computer-glow").is_none() {
            assert!(!run.is_finished());
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .unwrap();
    assert!(
        std::iter::from_fn(|| channels.event_rx.try_recv()).any(|event| {
            matches!(event, agent_ipc::UiEvent::ToolCallFinished { name, ok: true, content, .. }
            if name == "ui_snapshot" && content.contains("Running applications"))
        })
    );
    println!("ui_snapshot listed apps in a live Tauri process");
    assert!(app.get_webview_window("computer-hud").is_none());
    let stole_focus = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let focused = stole_focus.clone();
    app.get_webview_window("computer-glow")
        .unwrap()
        .on_window_event(move |event| {
            if matches!(event, tauri::WindowEvent::Focused(true)) {
                focused.store(true, Ordering::Release);
            }
        });
    exercise_cursor(&app, fixture).await;
    assert!(!stole_focus.load(Ordering::Acquire));
    overlay::stop_computer_control(app.clone()).unwrap();
    tokio::time::timeout(Duration::from_secs(3), run)
        .await
        .unwrap()
        .unwrap();
    assert!(cancel.load(Ordering::Acquire));
    assert!(overlay::active(&app).is_none());
    assert!(app.get_webview_window("computer-glow").is_none());
    println!("Desktop control stopped without a status panel");
}

// A real second process raises its own window between the two feedback events.
// No Accessibility permission, screen capture or global input is required.
#[cfg(target_os = "macos")]
async fn exercise_click_order(app: &tauri::AppHandle) {
    use husk_device::desktop::OverlayEvent;
    use objc2::{msg_send, runtime::AnyObject};
    use std::{process::Stdio, time::Duration};
    use tauri::Manager;
    use tokio::{
        io::{AsyncBufReadExt, AsyncWriteExt},
        sync::oneshot,
    };

    let mut child = tokio::process::Command::new(std::env::current_exe().unwrap())
        .env("HUSK_CURSOR_TARGET", "1")
        .kill_on_drop(true)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut output = tokio::io::BufReader::new(child.stdout.take().unwrap()).lines();
    let target: u32 = output.next_line().await.unwrap().unwrap().parse().unwrap();
    tokio::time::sleep(Duration::from_millis(350)).await;
    let chat = app.get_webview_window("main").unwrap();
    chat.set_focus().unwrap();
    let inspect = async || {
        let chat = chat.clone();
        let (tx, rx) = oneshot::channel();
        app.run_on_main_thread(move || {
            let ns = chat.ns_window().unwrap().cast::<AnyObject>();
            // SAFETY: the test owns the live chat window on the main thread.
            unsafe {
                let id: isize = msg_send![ns, windowNumber];
                let level: isize = msg_send![ns, level];
                let key: bool = msg_send![ns, isKeyWindow];
                tx.send((id as u32, level, key)).unwrap();
            }
        })
        .unwrap();
        rx.await.unwrap()
    };
    tokio::time::sleep(Duration::from_millis(200)).await;
    let initial = inspect().await;
    let front = initial.0;
    assert!(initial.2, "test requires the chat to start focused");
    let above = |a, b| {
        let list = overlay::visible_windows();
        let index = |id| list.iter().position(|&n| n == id).unwrap();
        index(a) < index(b)
    };
    let stop = overlay::active(app).unwrap();
    let send = |event| {
        let handle = app.clone();
        app.run_on_main_thread(move || overlay::handle_event(&handle, event))
            .unwrap();
    };
    assert!(above(front, target));
    let move_to = async |x| {
        let (tx, rx) = oneshot::channel();
        let start = std::time::Instant::now();
        send(OverlayEvent::Move(
            stop.clone(),
            husk_device::desktop::CursorPoint::Normalized([x, 0.5]),
            Some(tx),
        ));
        tokio::time::timeout(Duration::from_millis(1500), rx)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        start.elapsed()
    };
    move_to(0.2).await;
    tokio::time::sleep(Duration::from_millis(250)).await;
    let long = move_to(0.8).await;
    let same = move_to(0.8).await;
    let short = move_to(0.81).await;
    println!("Cursor acknowledgements: long {long:?}, same {same:?}, short {short:?}");
    assert_eq!(inspect().await, initial);
    let begin = async || {
        let (tx, rx) = oneshot::channel();
        send(OverlayEvent::BeforeClick(stop.clone(), target, tx));
        rx.await.unwrap().unwrap();
        assert_eq!(inspect().await, (front, initial.1 + 1, true));
    };
    begin().await;
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"raise\n")
        .await
        .unwrap();
    assert_eq!(output.next_line().await.unwrap().as_deref(), Some("raised"));
    // A post-click repair would pass a final-only assertion despite flashing.
    for _ in 0..15 {
        tokio::time::sleep(Duration::from_millis(8)).await;
        assert!(
            above(front, target),
            "target flashed above chat during click"
        );
    }
    send(OverlayEvent::AfterClick(stop.clone()));
    for _ in 0..25 {
        assert!(above(front, target), "target flashed on release");
        tokio::time::sleep(Duration::from_millis(3)).await;
    }
    assert_eq!(inspect().await, initial);
    assert!(
        above(front, target),
        "background target covered chat after click"
    );
    // A cancelled operation may omit AfterClick. Its timeout must not affect
    // a subsequent click, and loss of focus must immediately yield to the user.
    begin().await;
    tokio::time::sleep(Duration::from_millis(2200)).await;
    assert_eq!(inspect().await, initial);
    begin().await;
    let other = app.get_webview_window("behind").unwrap();
    other.set_focus().unwrap();
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert_eq!(inspect().await, (front, initial.1, false));
    send(OverlayEvent::AfterClick(stop.clone()));
    assert!(other.is_focused().unwrap());
    println!("Chat stayed above external target throughout click without changing focus");
}

async fn exercise_cursor(app: &tauri::AppHandle, fixture: tauri::WebviewWindow) {
    use husk_device::desktop::{CursorPoint, OverlayEvent};
    #[cfg(target_os = "macos")]
    use objc2::{msg_send, runtime::AnyObject};
    use std::time::Duration;
    use tauri::Manager;
    use tokio::sync::oneshot;

    let send = |event| {
        let handle = app.clone();
        app.run_on_main_thread(move || overlay::handle_event(&handle, event))
            .unwrap();
    };
    let stop = overlay::active(app).unwrap();
    let (tx, rx) = oneshot::channel();
    send(OverlayEvent::Move(
        stop.clone(),
        CursorPoint::Normalized([0.5, 0.5]),
        Some(tx),
    ));
    tokio::time::timeout(Duration::from_millis(1200), rx)
        .await
        .expect("cursor ready timeout")
        .unwrap()
        .unwrap();
    let window = app.get_webview_window("computer-glow").unwrap();
    let check = async |script: &'static str| {
        let (tx, rx) = oneshot::channel();
        let tx = std::sync::Mutex::new(Some(tx));
        window
            .eval_with_callback(script, move |value| {
                if let Some(tx) = tx.lock().unwrap().take() {
                    let _ = tx.send(value);
                }
            })
            .unwrap();
        assert_eq!(rx.await.unwrap(), "true", "{script}");
    };
    tokio::time::sleep(Duration::from_millis(200)).await;
    check("!pointer.hidden && Math.abs(pointer.getBoundingClientRect().x - innerWidth/2) < 1")
        .await;
    assert!(window.is_visible().unwrap());
    send(OverlayEvent::Keys(stop.clone(), vec!["Page Down".into()]));
    tokio::time::sleep(Duration::from_millis(200)).await;
    check("pointer.hidden && !keys.hidden && keys.textContent === 'Page Down' && keys.getBoundingClientRect().top > innerHeight * .7 && Math.abs(keys.getBoundingClientRect().x + keys.offsetWidth/2 - innerWidth/2) < 1").await;
    send(OverlayEvent::Keys(
        stop.clone(),
        vec!["⌘".into(), "T".into()],
    ));
    tokio::time::sleep(Duration::from_millis(160)).await;
    check("!keys.hidden && keys.querySelectorAll('kbd').length === 2 && !keys.querySelector('svg') && pointer.hidden && keys.classList.contains('down') && keys.textContent === '⌘T'").await;
    send(OverlayEvent::KeysUp(stop.clone()));
    tokio::time::sleep(Duration::from_millis(300)).await;
    check("!keys.hidden && !keys.classList.contains('down') && pointer.hidden").await;
    tokio::time::sleep(Duration::from_millis(1050)).await;
    check("keys.hidden && !keys.childElementCount").await;
    println!("Verified bottom-center key feedback, replacement and dismissal");
    let (tx, rx) = oneshot::channel();
    send(OverlayEvent::Move(
        stop.clone(),
        CursorPoint::Normalized([0.5, 0.5]),
        Some(tx),
    ));
    rx.await.unwrap().unwrap();
    #[cfg(target_os = "macos")]
    {
        let (tx, rx) = oneshot::channel();
        let win = window.clone();
        app.run_on_main_thread(move || {
            let ns = win.ns_window().unwrap().cast::<AnyObject>();
            // SAFETY: NSWindow getters on the main thread while the webview is alive.
            let ignores: bool = unsafe { msg_send![ns, ignoresMouseEvents] };
            let opaque: bool = unsafe { msg_send![ns, isOpaque] };
            let key: bool = unsafe { msg_send![ns, isKeyWindow] };
            let _ = tx.send((ignores, opaque, key));
        })
        .unwrap();
        assert_eq!(rx.await.unwrap(), (true, false, false));
    }
    #[cfg(not(target_os = "macos"))]
    assert!(fixture.is_focused().unwrap());
    send(OverlayEvent::Click(stop.clone()));
    tokio::time::sleep(Duration::from_millis(60)).await;
    let (tx, rx) = oneshot::channel();
    send(OverlayEvent::Move(
        stop.clone(),
        CursorPoint::Normalized([0.1, 0.15]),
        Some(tx),
    ));
    tokio::time::sleep(Duration::from_millis(130)).await;
    check("reduced.matches || (pointer.getBoundingClientRect().x > innerWidth * 0.1 && pointer.getBoundingClientRect().x < innerWidth / 2)").await;
    tokio::time::timeout(Duration::from_millis(1200), rx)
        .await
        .expect("cursor settle timeout")
        .unwrap()
        .unwrap();
    send(OverlayEvent::Hover(stop.clone()));
    check("!pointer.hidden && pointer.classList.contains('hovering')").await;
    send(OverlayEvent::Click(stop.clone()));
    check("Math.abs(pointer.getBoundingClientRect().x - innerWidth * 0.1) < 1 && Math.abs(pointer.getBoundingClientRect().y - innerHeight * 0.15) < 1 && !pointer.classList.contains('hovering') && (reduced.matches || pointer.classList.contains('pressed'))").await;
    let (tx, rx) = oneshot::channel();
    send(OverlayEvent::HideCursor(tx));
    tokio::time::timeout(Duration::from_millis(500), rx)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    check("getComputedStyle(pointer).visibility === 'hidden'").await;
    send(OverlayEvent::RestoreCursor);
    check("getComputedStyle(pointer).visibility === 'visible'").await;
    #[cfg(target_os = "macos")]
    {
        let (tx, rx) = oneshot::channel();
        send(OverlayEvent::Move(
            stop.clone(),
            CursorPoint::Desktop(None),
            Some(tx),
        ));
        rx.await.unwrap().unwrap();
        send(OverlayEvent::Scroll(
            stop.clone(),
            husk_device::desktop::ScrollDir::Down,
        ));
        tokio::time::sleep(Duration::from_millis(60)).await;
        check("!pointer.hidden && pointer.classList.contains('scrolling') && getComputedStyle(pointer, '::after').opacity > 0").await;
        let (tx, rx) = oneshot::channel();
        send(OverlayEvent::Move(
            stop.clone(),
            CursorPoint::Desktop(Some([160, 120])),
            Some(tx),
        ));
        rx.await.unwrap().unwrap();
        tokio::time::sleep(Duration::from_millis(500)).await;
        check("!pointer.hidden && !pointer.classList.contains('scrolling') && Math.abs(pointer.getBoundingClientRect().x - 160) < 1").await;
        let (tx, rx) = oneshot::channel();
        let handle = app.clone();
        app.run_on_main_thread(move || {
            let id = |label| {
                let win = handle.get_webview_window(label).unwrap();
                let ns = win.ns_window().unwrap().cast::<AnyObject>();
                // SAFETY: query a live NSWindow on the main thread.
                // Model an external target that does not hide with the host.
                if label == "behind" {
                    unsafe {
                        let _: () = msg_send![ns, setCanHide: false];
                    }
                }
                let id: isize = unsafe { msg_send![ns, windowNumber] };
                id as u32
            };
            tx.send((id("behind"), id("fixture"), id("computer-glow")))
                .unwrap();
        })
        .unwrap();
        let (behind, front, overlay) = rx.await.unwrap();
        let move_on_target = async |target: u32, position, active| {
            let (tx, rx) = oneshot::channel();
            let point = CursorPoint::Screen(husk_device::desktop::ScreenPoint {
                position,
                window: Some(target.into()),
                bounds: [100., 100., 320., 160.],
                active,
            });
            send(OverlayEvent::Move(stop.clone(), point, Some(tx)));
            rx.await.unwrap().unwrap();
        };
        move_on_target(behind, [260., 180.], false).await;
        tokio::time::sleep(Duration::from_millis(100)).await;
        let windows = overlay::visible_windows();
        let index = |id| windows.iter().position(|&n| n == id).unwrap();
        assert!(index(front) < index(overlay) && index(overlay) < index(behind));
        println!("Verified foreground > cursor > background window");
        println!("Cursor moved, clicked, hid and restored without taking input");
        let (tx, rx) = tokio::sync::oneshot::channel();
        app.run_on_main_thread(move || {
            use objc2::{class, msg_send, runtime::AnyObject};
            // SAFETY: query AppKit on the main thread. Another app may have
            // become active while the test was running.
            unsafe {
                let ns: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication];
                let active: bool = msg_send![ns, isActive];
                let key: *mut AnyObject = msg_send![ns, keyWindow];
                tx.send(if active {
                    fixture.is_focused().unwrap()
                } else {
                    key.is_null()
                })
                .unwrap();
            }
        })
        .unwrap();
        assert!(rx.await.unwrap());

        // Wait past the Cmd+H animation. The WindowServer can still list a
        // disappearing cursor for several frames after the host starts hiding.
        app.hide().unwrap();
        tokio::time::sleep(Duration::from_millis(750)).await;
        let windows = overlay::visible_windows();
        assert!(!windows.contains(&front));
        assert!(
            window.is_visible().unwrap(),
            "Cmd+H hid the cursor with Husk"
        );
        let index = |id| windows.iter().position(|&n| n == id).unwrap();
        assert!(index(overlay) < index(behind));
        move_on_target(behind, [180., 140.], true).await;
        tokio::time::sleep(Duration::from_millis(500)).await;
        check(
            "!pointer.hidden && Math.abs(pointer.getBoundingClientRect().x - innerWidth / 4) < 1",
        )
        .await;
        assert!(!overlay::visible_windows().contains(&front));
        println!("Hiding the host left the cursor visible and moving");

        // A separate app may promote its own window after an action. Ask it
        // to do so only after the cursor is in place, without another Move.
        use std::process::Stdio;
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
        let mut child = tokio::process::Command::new(std::env::current_exe().unwrap())
            .env("HUSK_CURSOR_TARGET", "1")
            .kill_on_drop(true)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut output = tokio::io::BufReader::new(child.stdout.take().unwrap()).lines();
        let target: u32 = output.next_line().await.unwrap().unwrap().parse().unwrap();
        tokio::time::timeout(Duration::from_secs(2), async {
            while !overlay::visible_windows().contains(&target) {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap();
        move_on_target(target, [260., 180.], true).await;
        tokio::time::sleep(Duration::from_millis(500)).await;
        child
            .stdin
            .take()
            .unwrap()
            .write_all(b"raise\n")
            .await
            .unwrap();
        assert_eq!(output.next_line().await.unwrap().as_deref(), Some("raised"));
        tokio::time::sleep(Duration::from_millis(350)).await;
        let windows = overlay::visible_windows();
        let index = |id| windows.iter().position(|&n| n == id).unwrap();
        assert!(index(overlay) < index(target));
        assert!(!windows.contains(&front));
        check(
            "!pointer.hidden && Math.abs(pointer.getBoundingClientRect().x - innerWidth / 2) < 1",
        )
        .await;
        println!("Cursor followed a raised external window while the host stayed hidden");
    }
    #[cfg(not(target_os = "macos"))]
    {
        send(OverlayEvent::Scroll(
            stop,
            husk_device::desktop::ScrollDir::Down,
        ));
        tokio::time::sleep(Duration::from_millis(60)).await;
        check("pointer.classList.contains('scrolling')").await;
    }
}

fn main() {
    if std::env::var_os("HUSK_TEST_NATIVE_DESKTOP").is_none() {
        return;
    }
    let mut context = tauri::generate_context!();
    context.config_mut().app.windows.clear();
    tauri::Builder::default()
        .register_uri_scheme_protocol("click-fixture", |_, _| {
            tauri::http::Response::builder()
                .header("Content-Type", "text/html")
                .body(b"<!doctype html><body></body>".to_vec())
                .unwrap()
        })
        .manage(managed::Connections::default())
        .manage(husk_terminal::TerminalState::default())
        .on_window_event(|window, event| {
            use tauri::Manager;
            if window.label() == "main" {
                window
                    .state::<managed::Connections>()
                    .on_main_window_event(event);
                lifecycle::on_window_event(window, event);
            }
        })
        .invoke_handler(tauri::generate_handler![
            overlay::stop_computer_control,
            overlay::computer_cursor_ready,
            overlay::computer_cursor_settled,
            overlay::computer_cursor_hidden
        ])
        .setup(move |app| {
            #[cfg(target_os = "macos")]
            if std::env::var_os("HUSK_CURSOR_TARGET").is_some() {
                use objc2::{msg_send, runtime::AnyObject};
                let win = tauri::WebviewWindowBuilder::new(
                    app,
                    "target",
                    tauri::WebviewUrl::External("about:blank".parse()?),
                )
                .title("Cursor target")
                .focused(std::env::var_os("HUSK_TEST_CLICK_ORDER").is_none())
                .decorations(false)
                .position(100., 100.)
                .inner_size(320., 160.)
                .build()?;
                if std::env::var_os("HUSK_TEST_CLICK_ORDER").is_none() {
                    win.set_focus()?;
                }
                let ns = win.ns_window()?.cast::<AnyObject>();
                // SAFETY: both NSWindow calls run on the main thread with a live webview.
                let id: isize = unsafe { msg_send![ns, windowNumber] };
                std::thread::spawn(move || {
                    let mut command = String::new();
                    std::io::stdin().read_line(&mut command).unwrap();
                    if command.trim() != "raise" {
                        return;
                    }
                    let target = win.clone();
                    win.run_on_main_thread(move || {
                        let ns = target.ns_window().unwrap().cast::<AnyObject>();
                        unsafe {
                            let _: () = msg_send![ns, orderFrontRegardless];
                        }
                        println!("raised");
                    })
                    .unwrap();
                });
                println!("{id}");
                return Ok(());
            }
            let managed = std::env::var_os("HUSK_TEST_DEVICE_WORKSPACE").is_some();
            let click =
                cfg!(target_os = "macos") && std::env::var_os("HUSK_TEST_CLICK_FIXTURE").is_some();
            assert!(!(managed && click), "use one fixture per process");
            if !managed && !click {
                tauri::WebviewWindowBuilder::new(
                    app,
                    "behind",
                    tauri::WebviewUrl::External("about:blank".parse()?),
                )
                .title("Background target")
                .position(100., 100.)
                .inner_size(320., 160.)
                .build()?;
            }
            // AXFocusedApplication can call back into the foreground WKWebView.
            tauri::WebviewWindowBuilder::new(
                app,
                if managed || std::env::var_os("HUSK_TEST_CLICK_ORDER").is_some() {
                    "main"
                } else {
                    "fixture"
                },
                if click {
                    tauri::WebviewUrl::CustomProtocol("click-fixture://localhost/".parse()?)
                } else {
                    tauri::WebviewUrl::External("about:blank".parse()?)
                },
            )
            .title("Husk accessibility test")
            .focused(!managed && !click)
            .decorations(!click)
            .position(100., 100.)
            .inner_size(320., 160.)
            .build()?;
            let handle = app.handle().clone();
            overlay::install(&handle);
            tauri::async_runtime::spawn(async move {
                let run = tauri::async_runtime::spawn(exercise(handle.clone()));
                let result = tokio::time::timeout(std::time::Duration::from_secs(25), run).await;
                handle.exit(if matches!(result, Ok(Ok(()))) {
                    0
                } else {
                    eprintln!("native desktop test failed {result:?}");
                    1
                });
            });
            Ok(())
        })
        .run(context)
        .unwrap();
}
