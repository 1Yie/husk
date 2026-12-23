use husk_host::desktop::{self, ComputerSettings};
use std::path::Path;
use tauri::Manager;

fn load(path: &Path) -> Result<ComputerSettings, String> {
    match std::fs::read(path) {
        Ok(data) => serde_json::from_slice(&data).map_err(|e| e.to_string()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Default::default()),
        Err(e) => Err(e.to_string()),
    }
}

fn save(path: &Path, config: ComputerSettings) -> std::io::Result<()> {
    let dir = path.parent().expect("config file has a parent");
    std::fs::create_dir_all(dir)?;
    let file = tempfile::NamedTempFile::new_in(dir)?;
    serde_json::to_writer_pretty(&file, &config)?;
    file.persist(path)?;
    Ok(())
}

pub fn init() {
    let config =
        load(&crate::kernel::app_paths().config_file("computer.json")).unwrap_or_else(|error| {
            tracing::warn!(%error, "cannot load computer settings, disabling control");
            ComputerSettings {
                enabled: false,
                ..Default::default()
            }
        });
    desktop::set_settings(config);
}

#[tauri::command]
pub fn computer_settings(
    window: tauri::Webview,
    config: Option<ComputerSettings>,
) -> Result<ComputerSettings, String> {
    super::local_application(&window)?;
    if let Some(next) = config {
        save(
            &crate::kernel::app_paths().config_file("computer.json"),
            next,
        )
        .map_err(|e| e.to_string())?;
        desktop::set_settings(next);
        let app = window.app_handle();
        if !next.enabled {
            super::overlay::stop_computer_control(app.clone())?;
        } else if !next.show_cursor {
            super::overlay::clear_cursor(app);
        }
    }
    Ok(desktop::settings())
}

#[test]
fn computer_settings_round_trip() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("computer.json");
    assert_eq!(load(&path).unwrap(), ComputerSettings::default());
    let config = ComputerSettings {
        enabled: false,
        smooth: false,
        ..Default::default()
    };
    save(&path, config).unwrap();
    assert_eq!(load(&path).unwrap(), config);
    std::fs::write(&path, "{").unwrap();
    assert!(load(&path).is_err());
}
