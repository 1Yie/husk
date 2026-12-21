//! Kernel handle — the `SessionManager` held in Tauri state.
//!
//! `SessionManager` isn't `Sync`; Tauri state wants `Send`, so it's wrapped
//! in a `Mutex` here. Session actors keep their own threads — this state
//! only touches the command / steer / decision / cancel handles.

use std::sync::{Arc, Mutex};

use husk_host::session_manager::SessionManager;

/// The host's own directories — the product names itself here, and nowhere
/// below the frontend does.
///
/// Also carries the `agent-rs` → `husk` rename: a one-time `fs::rename` moves
/// the whole legacy config/data tree over when the new dir is absent, so an
/// existing install keeps its providers, plugins and sessions.
pub fn app_paths() -> agent_paths::AppPaths {
    let paths = agent_paths::AppPaths::from_app_name("husk", ".husk")
        .unwrap_or_else(|| agent_paths::AppPaths::new("", "", ".husk"));
    if let Some(base) = dirs::config_dir() {
        migrate_legacy_dir(&base.join("agent-rs"), &paths.config_dir);
    }
    if let Some(base) = dirs::data_dir() {
        migrate_legacy_dir(&base.join("agent-rs"), &paths.data_dir);
    }
    paths
}

fn migrate_legacy_dir(legacy: &std::path::Path, dir: &std::path::Path) {
    if !dir.exists() && legacy.is_dir() {
        let _ = std::fs::rename(legacy, dir);
    }
}

/// The shared kernel state — one `SessionManager` for the app lifetime.
/// `Arc` so the event forwarder can share it: it needs `handle_mut` to
/// keep sidebar `running`/`preview` truthful as events stream past.
pub struct KernelState(pub Arc<Mutex<SessionManager>>);

fn stage_worker(
    data_dir: &std::path::Path,
    built: &std::path::Path,
) -> Result<std::path::PathBuf, String> {
    let dir = data_dir.join("code-mode-worker");
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&dir)
            .map_err(|error| format!("Code Mode worker directory: {error}"))?;
    }
    #[cfg(not(unix))]
    std::fs::create_dir_all(&dir)
        .map_err(|error| format!("Code Mode worker directory: {error}"))?;
    let name = built
        .file_name()
        .ok_or("Code Mode worker has no file name")?;
    let dest = dir.join(name);
    let refresh = match (built.metadata(), dest.metadata()) {
        (Ok(source), Ok(staged)) => source
            .modified()
            .ok()
            .zip(staged.modified().ok())
            .is_none_or(|(source, staged)| source > staged),
        _ => true,
    };
    if refresh {
        std::fs::copy(built, &dest).map_err(|error| format!("Code Mode worker copy: {error}"))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut permissions = std::fs::metadata(&dest)
                .map_err(|error| error.to_string())?
                .permissions();
            permissions.set_mode(0o755);
            std::fs::set_permissions(&dest, permissions).map_err(|error| error.to_string())?;
        }
    }
    Ok(dest)
}

fn installed_code_mode_runtime(
    paths: &agent_paths::AppPaths,
) -> Result<husk_host::code_mode::HostCodeModeConfig, String> {
    #[cfg(target_os = "linux")]
    return Err(
        "Linux Code Mode unavailable: this app bundle has no trusted isolated launcher \
         or delegated cgroup v2 subtree; no unconfined worker will be started."
            .into(),
    );

    #[cfg(not(target_os = "linux"))]
    {
        use agent_sandbox::{
            snapshot::{SnapshotBudget, SnapshotPreference},
            spawn::{ExecutionKind, IsolatedSpawn, MemoryEnforcement},
        };
        let executable = std::env::current_exe().map_err(|error| error.to_string())?;
        let built = executable
            .parent()
            .ok_or("application executable has no parent")?
            .join(if cfg!(windows) {
                "husk-code-mode-worker.exe"
            } else {
                "husk-code-mode-worker"
            });
        if !built.is_file() {
            return Err(format!(
                "Code Mode worker is missing beside the app executable: {}",
                built.display()
            ));
        }
        // The built file sits in target/ during `cargo tauri dev`, which is
        // inside this repo when that repo is the open workspace. Isolation
        // refuses an executable inside a workspace, so the process that
        // actually runs is a copy outside every workspace and outside the
        // private snapshot directory.
        let worker = stage_worker(&paths.data_dir, &built)?;
        let storage_root = paths.data_dir.join("code-mode");
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            std::fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(&storage_root)
                .map_err(|error| format!("Code Mode private storage: {error}"))?;
        }
        #[cfg(not(unix))]
        std::fs::create_dir_all(&storage_root)
            .map_err(|error| format!("Code Mode private storage: {error}"))?;
        Ok(husk_host::code_mode::HostCodeModeConfig {
            worker: IsolatedSpawn {
                executable: worker,
                linux_launcher: None,
                linux_cgroup_parent: None,
                args: Vec::new(),
                root: None,
                kind: ExecutionKind::Worker,
                read_only: if cfg!(target_os = "macos") {
                    vec!["/usr/lib".into(), "/System/Library".into()]
                } else {
                    Vec::new()
                },
                deny_read: Vec::new(),
                deny_write: Vec::new(),
                env: Vec::new(),
                max_memory_bytes: 256 * 1024 * 1024,
                max_processes: 1,
                memory_enforcement: if cfg!(target_os = "macos") {
                    MemoryEnforcement::MonitoredRss
                } else {
                    MemoryEnforcement::OsHard
                },
                tool_policy: None,
            },
            storage_root,
            snapshot_budget: SnapshotBudget {
                max_bytes: 256 * 1024 * 1024,
                max_entries: 65536,
                max_depth: 64,
            },
            snapshot_preference: SnapshotPreference::NativePreferred,
            limits: agent_code_mode::CodeModeLimits {
                deadline_ms: 30_000,
                ..Default::default()
            },
            audit_limits: Default::default(),
            drain_timeout: std::time::Duration::from_secs(5),
        })
    }
}

impl KernelState {
    /// Boot the manager (resumes the latest session or creates one) and
    /// return it together with its `event_rx` — the receiver is moved out
    /// to the forwarder, the manager itself stays behind the mutex.
    /// Each event is tagged `(workspace_root, session_id)` — session ids
    /// are per-workspace, the root keeps a parked workspace's still-running
    /// actors from colliding with the active one's.
    pub fn spawn() -> std::io::Result<(
        Self,
        husk_host::session_manager::SessionEvents,
    )> {
        let paths = app_paths();
        let (mut mgr, rx) = match installed_code_mode_runtime(&paths) {
            Ok(runtime) => SessionManager::spawn_with_code_mode_runtime(paths, runtime),
            Err(error) => {
                tracing::warn!("{error}");
                SessionManager::spawn(paths)
            }
        }?;
        husk_host::prefs::set_reply_display(husk_host::prefs::load_appearance_settings().reply_display);
        if std::env::args().any(|arg| arg == "--new-window") && mgr.workspace_active {
            mgr.new_session()?;
        }
        Ok((Self(Arc::new(Mutex::new(mgr))), rx))
    }
}

#[cfg(test)]
mod tests {
    /// `tauri-bundler` signs macOS `[[bin]]` targets in `Cargo.toml` order.
    /// Because signing `CFBundleExecutable` (`husk`) signs the whole `.app`
    /// bundle, every sibling binary in `Contents/MacOS/` must be declared
    /// (and therefore signed) before `husk` — otherwise `codesign` fails on
    /// `x86_64-apple-darwin`, where `ld` leaves binaries unsigned by default.
    #[test]
    fn helper_bins_precede_main_bin_for_macos_inside_out_codesign() {
        let manifest: toml::Value =
            toml::from_str(include_str!("../Cargo.toml")).expect("parse app-tauri Cargo.toml");
        let default_run = manifest
            .get("package")
            .and_then(|p| p.get("default-run"))
            .and_then(toml::Value::as_str)
            .expect("package.default-run");
        let bins: Vec<&str> = manifest
            .get("bin")
            .and_then(toml::Value::as_array)
            .expect("[[bin]] array")
            .iter()
            .map(|b| b.get("name").and_then(toml::Value::as_str).expect("bin name"))
            .collect();
        let main_idx = bins
            .iter()
            .position(|&name| name == default_run)
            .expect("main bin present");
        let worker_idx = bins
            .iter()
            .position(|&name| name == "husk-code-mode-worker")
            .expect("husk-code-mode-worker bin present");
        assert_eq!(default_run, "husk");
        assert!(
            worker_idx < main_idx && main_idx == bins.len() - 1,
            "main bin `{default_run}` must be last in [[bin]] so tauri-bundler signs helper binaries before the bundle executable; got {bins:?}"
        );
    }
}
