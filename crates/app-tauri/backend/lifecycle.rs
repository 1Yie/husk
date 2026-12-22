use tauri::{Manager, WindowEvent};

/// Explicit user requests only: Dock, tray, notification click or relaunch.
/// A focus change or a background reminder must leave minimization alone.
pub fn focus_main_window(app: &tauri::AppHandle) {
    if let Some(win) = app.get_window("main") {
        // Cmd+H hides the application independently of window visibility.
        #[cfg(target_os = "macos")]
        let _ = app.show();
        let _ = win.unminimize();
        let _ = win.show();
        let _ = win.set_focus();
    }
}

// Closing parks only the main window. The computer-control HUD must
// stay visible so the user can stop a running desktop action.
pub fn on_window_event(window: &tauri::Window, event: &WindowEvent) {
    if matches!(event, WindowEvent::Destroyed) {
        window
            .state::<husk_terminal::TerminalState>()
            .destroy_owner(window.label());
    }
    if let WindowEvent::CloseRequested { api, .. } = event {
        if window.label() == "main" {
            api.prevent_close();
            let _ = window.hide();
        }
    }
}

pub fn on_run_event(app: &tauri::AppHandle, event: tauri::RunEvent) {
    // Dock clicks reach an already-running app here, not through the
    // single-instance plugin. AppKit can report visible windows even when
    // main is minimized or only the computer-control HUD is visible.
    #[cfg(target_os = "macos")]
    if let tauri::RunEvent::Reopen { .. } = event {
        focus_main_window(app);
    }
    if let tauri::RunEvent::ExitRequested { api, code, .. } = event {
        let state = app.state::<husk_terminal::TerminalState>();
        if !state.shutdown_complete() {
            api.prevent_exit();
            if state.start_shutdown() {
                let state = state.inner().clone();
                let app = app.clone();
                tauri::async_runtime::spawn_blocking(move || {
                    state.shutdown();
                    tauri::async_runtime::block_on(async {
                        let _ = tokio::time::timeout(
                            std::time::Duration::from_secs(4),
                            husk_host::browser::shutdown(),
                        )
                        .await;
                    });
                    app.exit(code.unwrap_or(0));
                });
            }
        }
    }
}
