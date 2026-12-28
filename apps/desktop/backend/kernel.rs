//! The desktop owns a window cursor and native-only configuration.
//! Session journals, memory, model credentials and agent actors live in husk-core.
use husk_ipc::window::{Events, Window};
use std::sync::Arc;

fn explicit_root() -> std::io::Result<Option<(std::path::PathBuf, bool)>> {
    let mut args = std::env::args_os().skip(1);
    let Some(option) = args.next() else {
        return Ok(None);
    };
    if option != "--connect-stable" && option != "--core-workspace" {
        return Ok(None);
    }
    let root = args
        .next()
        .map(std::path::PathBuf::from)
        .filter(|r| r.is_absolute() && r.is_dir());
    if args.next().is_some() || root.is_none() {
        return Err(std::io::Error::other(
            "Expected one absolute workspace directory",
        ));
    }
    Ok(root.map(|p| (p, option == "--connect-stable")))
}

// Display guidance for the operation that actually failed. Paths, process
// names and raw transport details are for the diagnostic log only.
#[derive(Debug, thiserror::Error)]
pub enum StartupError {
    #[error("Opening profile: {0}")]
    Profile(String),
    #[error("Restoring profile: {0}")]
    Restore(String),
    #[error("Starting window: {0}")]
    Window(#[from] std::io::Error),
}

impl StartupError {
    pub fn message(&self) -> &'static str {
        match self {
            Self::Profile(_) => "无法读取应用资料，请检查主目录的访问权限和磁盘空间。",
            Self::Restore(_) => "未能恢复资料。请保留原文件和备份，检查磁盘空间和文件权限后重试。",
            Self::Window(_) => "请稍后重新打开 Husk。如果问题持续，请保留现有资料并检查应用日志。",
        }
    }
}

/// Run before logging creates native/ or any device preference is loaded.
pub fn prepare_profile() -> Result<(), StartupError> {
    use husk_ipc::managed;
    if explicit_root()?.is_some_and(|(_, stable)| stable) {
        managed::stable_storage().map_err(|e| StartupError::Profile(format!("{e:#}")))?;
    } else {
        let dir = managed::storage().map_err(|e| StartupError::Profile(format!("{e:#}")))?;
        managed::prepare_migration(&dir).map_err(|e| StartupError::Restore(format!("{e:#}")))?;
    }
    native_paths().map(|_| ()).map_err(StartupError::Profile)
}

static PATHS: std::sync::OnceLock<Result<agent_paths::AppPaths, String>> =
    std::sync::OnceLock::new();

fn native_paths() -> Result<agent_paths::AppPaths, String> {
    use husk_ipc::managed;
    PATHS
        .get_or_init(|| {
            let name = husk_device::profile::install_client().map_err(|e| e.to_string())?;
            let native = managed::storage()
                .map_err(|e| e.to_string())?
                .join("native");
            managed::private_dir(&native).map_err(|e| e.to_string())?;
            Ok(agent_paths::AppPaths::new(native.clone(), native, name))
        })
        .clone()
}

pub fn app_paths() -> agent_paths::AppPaths {
    native_paths().expect("native paths checked before startup")
}

pub struct KernelState(pub Arc<Window>);

impl KernelState {
    pub fn connect() -> std::io::Result<(Self, Events)> {
        let new = std::env::args_os().any(|a| a == "--new-window");
        let explicit = explicit_root()?;
        let root = explicit.as_ref().map(|(p, _)| p.as_path());
        let stable = explicit.as_ref().is_some_and(|(_, stable)| *stable);
        let (client, events) =
            Window::connect_to(new, root, stable).map_err(std::io::Error::other)?;
        Ok((Self(client), events))
    }
}
#[cfg(test)]
mod tests {
    #[test]
    fn startup_errors_give_recovery_steps_without_showing_internal_details() {
        use super::StartupError;
        let detail = "Core /private/data: snapshot, permission denied, already in use";
        for (error, action) in [
            (StartupError::Profile(detail.into()), "访问权限"),
            (StartupError::Restore(detail.into()), "保留原文件"),
            (
                StartupError::Window(std::io::Error::other(detail)),
                "重新打开",
            ),
        ] {
            let message = error.message();
            assert!(message.contains(action));
            assert!(!message.to_ascii_lowercase().contains("core"));
            assert!(!message.contains("/private/data"));
            assert!(error.to_string().contains(detail));
        }
    }

    // Tauri signs the external executables before the main app on macOS.
    // Platform overlays replace arrays, so check each list independently.
    #[test]
    fn all_platforms_bundle_the_same_core_helpers() {
        let manifest: toml::Value = toml::from_str(include_str!("../Cargo.toml")).unwrap();
        let bins = manifest["bin"].as_array().unwrap();
        assert_eq!(bins.len(), 1);
        assert_eq!(bins[0]["name"].as_str(), Some("husk"));
        assert_eq!(manifest["package"]["default-run"].as_str(), Some("husk"));
        for config in [
            include_str!("../tauri.conf.json"),
            include_str!("../tauri.linux.conf.json"),
            include_str!("../tauri.macos.conf.json"),
        ] {
            let config: serde_json::Value = serde_json::from_str(config).unwrap();
            let helpers = config["bundle"]["externalBin"].as_array().unwrap();
            for name in ["husk-core", "husk-acp", "husk-code-mode-worker"] {
                let path = format!("binaries/{name}");
                assert_eq!(
                    helpers.iter().filter(|item| **item == path).count(),
                    1,
                    "{path}"
                );
            }
        }
    }
}
