//! Opt-in AppKit regression. The test creates only its own empty windows,
//! sends the Dock's reopen Apple event to its own PID and never loads user data.
#[cfg(target_os = "macos")]
mod lifecycle;
#[cfg(target_os = "macos")]
mod macos_dock;
#[cfg(target_os = "macos")]
#[allow(unused_imports)]
mod macos_traffic_lights;

#[cfg(not(target_os = "macos"))]
fn main() {}

#[cfg(target_os = "macos")]
fn reopen() {
    use objc2::{class, msg_send, rc::Retained, runtime::AnyObject};
    // A self-addressed event is delivered synchronously. Schedule it
    // outside tao's event callback to avoid re-entering the event loop.
    let send = block2::RcBlock::new(|| unsafe {
        let target: Retained<AnyObject> = msg_send![class!(NSAppleEventDescriptor),
            descriptorWithProcessIdentifier: std::process::id() as i32];
        let event: Retained<AnyObject> = msg_send![class!(NSAppleEventDescriptor),
            appleEventWithEventClass: u32::from_be_bytes(*b"aevt"),
            eventID: u32::from_be_bytes(*b"rapp"), targetDescriptor: &*target,
            returnID: -1i16, transactionID: 0i32];
        let _: *mut AnyObject = msg_send![&*event, sendEventWithOptions: 1usize,
            timeout: 2.0f64, error: std::ptr::null_mut::<*mut AnyObject>()];
    });
    unsafe {
        let queue: Retained<AnyObject> = msg_send![class!(NSOperationQueue), mainQueue];
        let _: () = msg_send![&*queue, addOperationWithBlock: &*send];
    }
}

#[cfg(target_os = "macos")]
fn exercise(app: &tauri::AppHandle) {
    use std::{sync::mpsc, thread::sleep, time::Duration};
    use tauri::{Manager, WindowEvent};

    let main = app.get_window("main").unwrap();
    let (tx, rx) = mpsc::channel();
    main.on_window_event(move |event| {
        if matches!(event, WindowEvent::Focused(true)) {
            let _ = tx.send(());
        }
    });
    let settle = || sleep(Duration::from_millis(900));
    let assert_reopened = |scenario: &str| {
        // Focus can move on to another app immediately after restoration.
        // Require a new key-window event, not continued ownership of focus.
        while rx.try_recv().is_ok() {}
        reopen();
        let focused = rx.recv_timeout(Duration::from_secs(3)).is_ok();
        settle();
        assert!(main.is_visible().unwrap(), "{scenario}: main still hidden");
        assert!(
            !main.is_minimized().unwrap(),
            "{scenario}: main still minimized"
        );
        assert!(focused, "{scenario}: main never gained focus");
        println!("Dock restored main after {scenario}");
    };
    lifecycle::focus_main_window(app);
    settle();
    main.minimize().unwrap();
    settle();
    assert!(main.is_minimized().unwrap(), "window bounced back");
    main.request_user_attention(Some(tauri::UserAttentionType::Informational))
        .unwrap();
    settle();
    assert!(
        main.is_minimized().unwrap(),
        "background attention restored main"
    );
    assert_reopened("minimize");

    main.close().unwrap();
    settle();
    assert!(!main.is_visible().unwrap());
    assert_reopened("close to tray");

    app.hide().unwrap();
    settle();
    assert!(!main.is_visible().unwrap());
    assert_reopened("hide application");

    main.close().unwrap();
    let hud = app.get_window("hud").unwrap();
    hud.show().unwrap();
    settle();
    assert!(hud.is_visible().unwrap());
    assert!(!main.is_visible().unwrap());
    assert_reopened("close with another window visible");
    assert!(hud.is_visible().unwrap());
}

#[cfg(target_os = "macos")]
fn main() {
    if std::env::var_os("HUSK_TEST_MACOS_WINDOW").is_none() {
        return;
    }
    let mut context = tauri::generate_context!();
    context.config_mut().app.windows.clear();
    tauri::Builder::default()
        .manage(husk_terminal::TerminalState::default())
        .setup(|app| {
            // The Dock context menu must not displace Tao's existing reopen handler.
            macos_dock::install(app.handle(), tauri::menu::Menu::new(app)?)
                .map_err(std::io::Error::other)?;
            let main = tauri::WindowBuilder::new(app, "main")
                .title("Husk window regression")
                .inner_size(440., 260.)
                .title_bar_style(tauri::TitleBarStyle::Overlay)
                .build()?;
            unsafe { macos_traffic_lights::install(main.ns_window()?.cast()) }
                .map_err(std::io::Error::other)?;
            tauri::WindowBuilder::new(app, "hud")
                .inner_size(180., 60.)
                .title("Husk test HUD")
                .visible(false)
                .focusable(false)
                .build()?;
            let handle = app.handle().clone();
            std::thread::spawn(move || {
                let ok =
                    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| exercise(&handle)))
                        .is_ok();
                handle.exit(if ok { 0 } else { 1 });
            });
            Ok(())
        })
        .on_window_event(lifecycle::on_window_event)
        .build(context)
        .unwrap()
        .run(lifecycle::on_run_event);
}
