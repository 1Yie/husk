//! Locate and stage the installed Code Mode worker for embedded and standalone hosts.
#[cfg(target_os = "macos")]
mod macos_runtime;

#[cfg(windows)]
mod windows_runtime;

#[cfg(any(target_os = "macos", target_os = "linux"))]
mod unix_stage;

#[cfg(target_os = "linux")]
mod linux_runtime;

/// Only the installer can attest to the exact files it staged. A workspace
/// cannot opt in by imitating the profile's directory or executable names.
#[derive(Clone, Debug)]
pub struct InstalledRuntime {
    data: std::path::PathBuf,
    worker: std::path::PathBuf,
    launcher: Option<std::path::PathBuf>,
}

impl InstalledRuntime {
    pub(crate) fn verify_paths(
        &self,
        config: &crate::code_mode::HostCodeModeConfig,
    ) -> anyhow::Result<()> {
        use anyhow::ensure;
        ensure!(
            config.storage_root == self.data.join("code-mode")
                && config.worker.executable == self.worker
                && config.worker.linux_launcher == self.launcher,
            "installed runtime paths changed"
        );
        husk_private_fs::check_dir(&self.data)?;
        husk_private_fs::check_dir(&self.data.join("code-mode-worker"))?;
        husk_private_fs::check_dir(&config.storage_root)?;
        Ok(())
    }

    pub(crate) fn verify_executables(&self) -> anyhow::Result<()> {
        verify_staged(&self.worker, "husk-code-mode-worker")?;
        if let Some(launcher) = &self.launcher {
            verify_staged(launcher, "agent-sandbox-launcher")?;
        }
        Ok(())
    }
}

/// A host tool can edit files beneath HOME. Check against the digest pinned
/// at installation, including on subsequent script launches.
fn verify_staged(path: &std::path::Path, name: &str) -> anyhow::Result<()> {
    #[cfg(windows)]
    let mut file = husk_private_fs::windows::private_file(path)?;
    #[cfg(not(windows))]
    let mut file = husk_private_fs::read_file(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let meta = file.metadata()?;
        // SAFETY: geteuid takes no arguments.
        anyhow::ensure!(
            meta.uid() == unsafe { libc::geteuid() } && meta.mode() & 0o7777 == 0o500,
            "untrusted installed executable"
        );
    }
    let hash = digest(&mut file)?;
    let expected = format!("{name}-{hash}{}", std::env::consts::EXE_SUFFIX);
    anyhow::ensure!(
        path.file_name() == Some(expected.as_ref()),
        "installed executable changed"
    );
    Ok(())
}

fn digest(file: &mut std::fs::File) -> std::io::Result<String> {
    use sha2::{Digest, Sha256};
    use std::io::Read;
    let mut sha = Sha256::new();
    let mut buf = [0; 32768];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        sha.update(&buf[..n]);
    }
    Ok(sha.finalize().iter().map(|v| format!("{v:02x}")).collect())
}

/// Executables and snapshots live in separate private directories.
#[cfg(any(target_os = "macos", windows, target_os = "linux"))]
fn private_directories(
    data: &std::path::Path,
) -> anyhow::Result<(std::path::PathBuf, std::path::PathBuf)> {
    husk_private_fs::check_dir(data)?;
    let workers = data.join("code-mode-worker");
    let storage = data.join("code-mode");
    for path in [&workers, &storage] {
        husk_private_fs::private_dir(path)?;
    }
    Ok((workers, storage))
}

pub fn installed_code_mode_runtime(
    _paths: &agent_paths::AppPaths,
) -> Result<crate::code_mode::HostCodeModeConfig, String> {
    #[cfg(not(any(target_os = "macos", windows, target_os = "linux")))]
    return Err("No isolated Worker runtime available".into());
    #[cfg(target_os = "linux")]
    let cgroup = linux_runtime::delegated()?;

    #[cfg(any(target_os = "macos", windows, target_os = "linux"))]
    {
        use agent_sandbox::{
            snapshot::{SnapshotBudget, SnapshotPreference},
            spawn::{ExecutionKind, IsolatedSpawn, MemoryEnforcement},
        };
        let executable = std::env::current_exe().map_err(|_| "无法定位核心可执行文件。")?;
        let built = executable
            .parent()
            .ok_or("application executable has no parent")?
            .join(if cfg!(windows) {
                "husk-code-mode-worker.exe"
            } else {
                "husk-code-mode-worker"
            });
        if !built.is_file() {
            return Err("安装目录中缺少 husk-code-mode-worker，请重新安装完整应用。".into());
        }
        #[cfg(target_os = "macos")]
        let (worker, storage_root) = macos_runtime::prepare(&_paths.data_dir, &built)
            .map_err(|_| "无法验证 Worker 或其私有目录，请检查应用和目录权限。")?;
        #[cfg(windows)]
        let (worker, storage_root) = windows_runtime::prepare(&_paths.data_dir, &built)
            .map_err(|_| "无法验证 Worker 或其私有目录，请检查安装和用户访问权限。")?;
        #[cfg(target_os = "linux")]
        let (worker, storage_root, launcher, read_only) =
            linux_runtime::prepare(&_paths.data_dir, &built)?;
        #[cfg(target_os = "linux")]
        let (linux_launcher, linux_cgroup_parent) = (Some(launcher), Some(cgroup));
        #[cfg(not(target_os = "linux"))]
        let (linux_launcher, linux_cgroup_parent, read_only) = (
            None,
            None,
            if cfg!(target_os = "macos") {
                vec!["/usr/lib".into(), "/System/Library".into()]
            } else {
                Vec::new()
            },
        );
        Ok(crate::code_mode::HostCodeModeConfig {
            installation: Some(InstalledRuntime {
                data: _paths.data_dir.clone(),
                worker: worker.clone(),
                launcher: linux_launcher.clone(),
            }),
            worker: IsolatedSpawn {
                executable: worker,
                linux_launcher,
                linux_cgroup_parent,
                args: Vec::new(),
                root: None,
                kind: ExecutionKind::Worker,
                read_only,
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
