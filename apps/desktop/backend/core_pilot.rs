//! Isolated core client. No host initialization or secret-bearing webview state.
use crate::ipc;
use husk_ipc::{Action, Desktop};
use std::sync::{Arc, Mutex};
use tauri::Manager;

type Client = Arc<Mutex<Desktop>>;

#[tauri::command]
async fn core_request(
    window: tauri::Webview,
    action: Action,
    state: tauri::State<'_, Client>,
) -> Result<serde_json::Value, String> {
    ipc::local_application(&window)?;
    let client = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        client
            .lock()
            .map_err(|e| e.to_string())?
            .execute(action)
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

pub fn run() -> Result<(), String> {
    if tauri::is_dev() {
        return Err("Build with --features custom-protocol to use local assets".into());
    }
    let mut args = std::env::args_os().skip(1);
    let mut fixed = false;
    let mut client = match (args.next(), args.next(), args.next()) {
        (Some(opt), Some(root), None) if opt == "--core-diagnostics" && cfg!(debug_assertions) => {
            fixed = true;
            Desktop::managed(std::path::Path::new(&root))
        }
        (Some(opt), None, None) if opt == "--core-pilot" && cfg!(debug_assertions) => {
            Desktop::from_launcher(std::io::stdin().lock())
        }
        _ => return Err("Usage: debug husk --core-diagnostics DIR | --core-pilot".into()),
    }
    .map_err(|e| e.to_string())?;
    let mut context = crate::application_context();
    let config = context.config_mut();
    config.identifier.push_str(".core");
    config.app.windows.clear();
    let mut window = tauri::utils::config::WindowConfig::default();
    let info = client.execute(Action::Info).map_err(|e| e.to_string())?;
    window.title = format!("Husk · {}", info["workspace"].as_str().unwrap_or("Core"));
    window.url = tauri::WebviewUrl::App("core-pilot.html".into());
    window.width = 1030.;
    window.height = 720.;
    window.min_width = Some(660.);
    window.min_height = Some(460.);
    config.app.windows.push(window);
    let client = Arc::new(Mutex::new(client));
    let builder = tauri::Builder::default().manage(client.clone());
    if !fixed || info["managed"] != true {
        return builder
            .invoke_handler(tauri::generate_handler![
                core_request,
                ipc::sidebar_glass::sidebar_glass_update
            ])
            .run(context)
            .map_err(|e| e.to_string());
    };
    let root = std::path::PathBuf::from(info["workspace"].as_str().ok_or("Missing workspace")?);
    husk_device::profile::install_client().map_err(|e| e.to_string())?;
    // User-operated PTYs live in this process only. Neither the core wire
    // protocol nor editor capabilities include terminal commands.
    builder
        .manage(ipc::managed::Connections::diagnostic(root))
        .setup(move |app| {
            crate::install_browser(app);
            ipc::overlay::install(app.handle());
            ipc::computer_settings::apply_diagnostic(app.handle(), &info);
            Ok(())
        })
        .manage(crate::terminal::TerminalState::default())
        .on_window_event(|window, event| {
            if window.label() == "main"
                && matches!(
                    event,
                    tauri::WindowEvent::CloseRequested { .. } | tauri::WindowEvent::Destroyed
                )
            {
                window.state::<ipc::managed::Connections>().stop_device();
            }
            if matches!(event, tauri::WindowEvent::Destroyed) {
                window
                    .state::<crate::terminal::TerminalState>()
                    .destroy_owner(window.label());
            }
        })
        .invoke_handler(crate::restrict_web_content(tauri::generate_handler![
            core_request,
            ipc::sidebar_glass::sidebar_glass_update,
            ipc::managed::managed_device,
            ipc::browser::browser_settings,
            ipc::browser::browser_control,
            ipc::overlay::computer_cursor_ready,
            ipc::overlay::computer_cursor_settled,
            ipc::overlay::computer_cursor_hidden,
            ipc::overlay::stop_computer_control,
            ipc::terminal::terminal_open,
            ipc::terminal::terminal_write,
            ipc::terminal::terminal_resize,
            ipc::terminal::terminal_close,
            ipc::terminal::terminal_fonts,
        ]))
        .build(context)
        .map_err(|e| e.to_string())?
        .run(|app, event| {
            if matches!(event, tauri::RunEvent::ExitRequested { .. }) {
                app.state::<ipc::managed::Connections>().stop_device();
            }
            crate::lifecycle::on_run_event(app, event)
        });
    Ok(())
}
