//! HUSK_TEST_MACOS_MENU=1 runs AppKit's actual actions on a blank test window.
//! No WebView, project, Core, synthetic keystrokes or system Dock clicks.
#[cfg(target_os = "macos")]
#[allow(dead_code)]
mod lifecycle;
#[cfg(target_os = "macos")]
mod macos_dock;
#[cfg(target_os = "macos")]
#[allow(dead_code)]
mod macos_menu;

#[cfg(not(target_os = "macos"))]
fn main() {}

#[cfg(target_os = "macos")]
fn perform(app: &tauri::AppHandle, dock: bool) {
    use objc2::{class, msg_send, rc::Retained, runtime::AnyObject, MainThreadMarker};
    use objc2_foundation::NSString;

    let _main = MainThreadMarker::new().expect("AppKit actions require the main thread");
    // SAFETY: These are the documented NSApplication, NSApplicationDelegate,
    // NSMenu and NSMenuItem methods, on our own running app's main thread.
    let menu: Retained<AnyObject> = unsafe {
        let nsapp: Retained<AnyObject> = msg_send![class!(NSApplication), sharedApplication];
        if dock {
            let delegate: Retained<AnyObject> = msg_send![&*nsapp, delegate];
            msg_send![&*delegate, applicationDockMenu: &*nsapp]
        } else {
            let bar: Retained<AnyObject> = msg_send![&*nsapp, mainMenu];
            // The first menu is the app menu. AppKit can rename it to the
            // process name, which differs between the harness and Husk.app.
            let first: Retained<AnyObject> = msg_send![&*bar, itemAtIndex: 0isize];
            let application: Retained<AnyObject> = msg_send![&*first, submenu];
            let view_title = NSString::from_str("显示");
            let view: Retained<AnyObject> = msg_send![&*bar, itemWithTitle: &*view_title];
            let view: Retained<AnyObject> = msg_send![&*view, submenu];
            for (terminal_open, label) in [(true, "隐藏终端"), (false, "显示终端")] {
                macos_menu::sync(
                    app,
                    macos_menu::MenuState {
                        ready: true,
                        terminal_open,
                        shortcuts: [("settings".into(), "Cmd+Comma".into())].into(),
                        ..Default::default()
                    },
                )
                .unwrap();
                let settings = NSString::from_str("设置…");
                let item: Retained<AnyObject> = msg_send![&*application, itemWithTitle: &*settings];
                let key: Retained<NSString> = msg_send![&*item, keyEquivalent];
                assert_eq!(key.to_string(), ",");
                let title = NSString::from_str(label);
                let index: isize = msg_send![&*view, indexOfItemWithTitle: &*title];
                assert!(index >= 0, "missing terminal toggle: {label}");
            }
            let title = NSString::from_str("文件");
            let file: Retained<AnyObject> = msg_send![&*bar, itemWithTitle: &*title];
            msg_send![&*file, submenu]
        }
    };
    let title = NSString::from_str("新建会话");
    // SAFETY: The index is checked before use. Menu state changes must affect
    // the already installed menu instances, including the delegate's copy.
    unsafe {
        let index: isize = msg_send![&*menu, indexOfItemWithTitle: &*title];
        assert!(index >= 0, "missing new session, dock={dock}");
        let item: Retained<AnyObject> = msg_send![&*menu, itemAtIndex: index];
        for workspace in [false, true] {
            macos_menu::sync(
                app,
                macos_menu::MenuState {
                    ready: true,
                    workspace,
                    ..Default::default()
                },
            )
            .unwrap();
            let enabled: bool = msg_send![&*item, isEnabled];
            assert_eq!(enabled, workspace, "workspace availability, dock={dock}");
        }
        // Check the key equivalents that AppKit actually uses, including
        // replacement after a clear. Re-read by title after every change.
        for (shortcut, expected) in [(Some("Cmd+n"), "n"), (Some("Cmd+shift+k"), "k"), (None, "")] {
            let mut state = macos_menu::MenuState {
                ready: true,
                workspace: true,
                ..Default::default()
            };
            if let Some(key) = shortcut {
                state.shortcuts.insert("new-session".into(), key.into());
            }
            macos_menu::sync(app, state).unwrap();
            let item: Retained<AnyObject> = msg_send![&*menu, itemWithTitle: &*title];
            let key: Retained<NSString> = msg_send![&*item, keyEquivalent];
            assert_eq!(key.to_string(), if dock { "" } else { expected });
            let current: isize = msg_send![&*menu, indexOfItemWithTitle: &*title];
            assert_eq!(current, index);
        }
        let _: () = msg_send![&*menu, performActionForItemAtIndex: index];
    }
}

#[cfg(target_os = "macos")]
fn main() {
    use std::{
        sync::mpsc::{self, RecvTimeoutError},
        thread,
        time::Duration,
    };
    use tauri::Listener;

    if std::env::var("HUSK_TEST_MACOS_MENU").as_deref() != Ok("1") {
        return;
    }
    thread::spawn(|| {
        thread::sleep(Duration::from_secs(30));
        eprintln!("AppKit menu regression timed out");
        std::process::exit(1);
    });
    let (done, completed) = mpsc::channel();
    let mut context = tauri::generate_context!();
    context.config_mut().app.windows.clear();
    let code = tauri::Builder::default()
        .menu(macos_menu::build)
        .on_menu_event(macos_menu::on_event)
        .setup(move |app| {
            let main = tauri::WindowBuilder::new(app, "main")
                .visible(false)
                .build()?;
            let (tx, rx) = mpsc::channel();
            main.listen("husk://menu", move |event| {
                let _ = tx.send(event.payload().to_owned());
            });
            macos_menu::install_dock(app.handle()).map_err(std::io::Error::other)?;
            let handle = app.handle().clone();
            thread::spawn(move || {
                let test = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    for dock in [false, true] {
                        let app = handle.clone();
                        handle
                            .run_on_main_thread(move || perform(&app, dock))
                            .unwrap();
                        let payload = rx.recv_timeout(Duration::from_secs(5)).unwrap();
                        assert_eq!(payload, r#""new-session""#, "wrong command, dock={dock}");
                        assert_eq!(
                            rx.recv_timeout(Duration::from_millis(200)),
                            Err(RecvTimeoutError::Timeout),
                            "duplicate command, dock={dock}"
                        );
                    }
                }));
                if test.is_ok() {
                    let _ = done.send(());
                }
                handle.exit(i32::from(test.is_err()));
            });
            Ok(())
        })
        .build(context)
        .unwrap()
        .run_return(|_, _| {});
    assert_eq!(code, 0);
    completed.try_recv().expect("menu checks did not finish");
    println!("AppKit menu bar and Dock each delivered one new session action to main");
}
