//! Resolve project sources to a directory the local workspace runtime can use.
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

#[derive(Default, serde::Deserialize)]
#[serde(tag = "source", rename_all = "lowercase")]
pub(super) enum Source {
    #[default]
    Local,
    Remote,
    Ssh {
        #[serde(default)]
        address: String,
    },
    Git {
        #[serde(default)]
        address: String,
    },
}

fn smb_share(address: &str) -> Result<tauri::Url, String> {
    let invalid = "请输入 smb://服务器/共享名，登录信息请在系统窗口中填写";
    let address = address.trim();
    let url = tauri::Url::parse(address).map_err(|_| invalid)?;
    if url.scheme() != "smb"
        || url.host_str().is_none()
        || url.host_str().is_some_and(|host| host.contains('%'))
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || url.port().is_some()
        || url.path().trim_matches('/').is_empty()
        || address.contains('\\')
        || address.chars().any(char::is_control)
    {
        return Err(invalid.into());
    }
    Ok(url)
}

/// Hand off authentication to the system. Opening a share does not imply the
/// user accepted the login or granted Husk access to any directory.
pub(super) fn open_share(address: &str) -> Result<(), String> {
    let url = smb_share(address)?;
    #[cfg(target_os = "macos")]
    let mut command = Command::new("/usr/bin/open");
    #[cfg(target_os = "linux")]
    let mut command = Command::new("xdg-open");
    #[cfg(not(target_os = "windows"))]
    {
        let status = command
            .arg(url.as_str())
            .status()
            .map_err(|e| e.to_string())?;
        if !status.success() {
            return Err("无法打开网络共享，请检查系统的 SMB 支持".into());
        }
    }
    #[cfg(target_os = "windows")]
    {
        let share = address.trim().split_once("://").ok_or("无效的 SMB 地址")?.1;
        if share.contains(['"', '%', '@', ':']) || share.starts_with('/') {
            return Err("请输入 smb://服务器/共享名 格式的地址".into());
        }
        let _ = url;
        Command::new("explorer.exe")
            .arg(format!(r"\\{}", share.replace('/', "\\")))
            .spawn()
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn ssh_target(address: &str) -> bool {
    husk_terminal::ssh_destination(address).is_ok()
}

fn clone_target(parent: &Path, address: &str) -> Result<PathBuf, String> {
    if !git_target(address) {
        return Err("请输入 HTTPS 或 SSH 仓库地址，勿在地址中填写密码".into());
    }
    let path = address
        .split(['?', '#'])
        .next()
        .unwrap_or_default()
        .trim_end_matches('/');
    let last = path.rsplit(['/', ':']).next().unwrap_or_default();
    let name = last.strip_suffix(".git").unwrap_or(last);
    if name.is_empty()
        || name == "."
        || name == ".."
        || name.contains(['\\', ':'])
        || name.eq_ignore_ascii_case(".git")
    {
        return Err("无法从地址确定仓库文件夹名称".into());
    }
    let target = parent.join(name);
    if target.try_exists().map_err(|e| e.to_string())? || target.is_symlink() {
        return Err(format!(
            "{} 已存在，请选择其他父目录或直接打开已有文件夹",
            target.display()
        ));
    }
    Ok(target)
}

fn git_target(address: &str) -> bool {
    if address.chars().any(char::is_whitespace) || address.chars().any(char::is_control) {
        return false;
    }
    if let Ok(url) = tauri::Url::parse(address) {
        let host_ok = url
            .host_str()
            .is_some_and(|host| !host.is_empty() && !host.starts_with('-'));
        let user_ok = if url.scheme() == "ssh" {
            !url.username().starts_with('-')
        } else {
            url.username().is_empty()
        };
        return matches!(url.scheme(), "https" | "ssh")
            && host_ok
            && url.password().is_none()
            && user_ok
            && url.path().len() > 1;
    }
    // Git's scp-style SSH shorthand.
    address.split_once(':').is_some_and(|(host, path)| {
        host.contains('@')
            && !path.is_empty()
            && !path.starts_with(':')
            && ssh_target(&format!("{host}:/{path}"))
    })
}

fn require_empty(path: &Path) -> Result<(), String> {
    if std::fs::read_dir(path)
        .map_err(|e| e.to_string())?
        .next()
        .is_some()
    {
        return Err("请选择空文件夹".into());
    }
    Ok(())
}

impl Source {
    // A prepare request can only use the location selected through the native picker.
    fn destination(&self) -> Option<&'static Mutex<Option<PathBuf>>> {
        static GIT: Mutex<Option<PathBuf>> = Mutex::new(None);
        static SSH: Mutex<Option<PathBuf>> = Mutex::new(None);
        match self {
            Self::Ssh { .. } => Some(&SSH),
            Self::Git { .. } => Some(&GIT),
            _ => None,
        }
    }

    pub(super) fn select(&self, path: PathBuf) -> Result<Option<PathBuf>, String> {
        let Some(slot) = self.destination() else {
            return Ok(None);
        };
        let path = path.canonicalize().map_err(|e| e.to_string())?;
        if matches!(self, Self::Ssh { .. }) {
            require_empty(&path)?;
        }
        *slot.lock().map_err(|e| e.to_string())? = Some(path.clone());
        Ok(Some(path))
    }

    pub(super) fn picker(&self) -> rfd::FileDialog {
        let picker = rfd::FileDialog::new();
        match self {
            Self::Local => picker.set_title("选择主目录"),
            Self::Remote => {
                let picker = picker.set_title("选择已挂载的网络文件夹");
                #[cfg(target_os = "macos")]
                let picker = picker.set_directory("/Volumes");
                picker
            }
            Self::Ssh { .. } => picker.set_title("选择空文件夹作为 SSHFS 挂载点"),
            Self::Git { .. } => picker.set_title("选择克隆仓库的父目录"),
        }
    }

    pub(super) fn prepare(&self, path: &Path) -> Result<PathBuf, String> {
        let slot = self.destination().ok_or("请选择 Git 或 SSH")?;
        // Validate and consume the selected directory under the lock, then
        // release it BEFORE running a potentially 600s `git clone` / 30s `sshfs`
        // so concurrent picker calls never deadlock on the static mutex.
        let verified = {
            let mut selected = slot.lock().map_err(|e| e.to_string())?;
            if selected.as_deref() != Some(path)
                || path.canonicalize().ok().as_deref() != Some(path)
            {
                return Err("请重新选择本地文件夹".into());
            }
            selected.take().unwrap()
        };
        let target = match self {
            Self::Git { address } => match clone_target(&verified, address) {
                Ok(t) => t,
                Err(e) => {
                    if let Ok(mut selected) = slot.lock() {
                        if selected.is_none() {
                            *selected = Some(verified);
                        }
                    }
                    return Err(e);
                }
            },
            _ => {
                if let Err(e) = require_empty(&verified) {
                    if let Ok(mut selected) = slot.lock() {
                        if selected.is_none() {
                            *selected = Some(verified);
                        }
                    }
                    return Err(e);
                }
                verified.clone()
            }
        };
        let is_git = matches!(self, Self::Git { .. });
        if let Err(e) = self.run(&target) {
            // Reclaim half-cloned directory created by an aborted/timed-out git
            // clone so a retry isn't permanently blocked by "已存在".
            if is_git && target != verified && target.exists() {
                let _ = std::fs::remove_dir_all(&target);
            }
            if let Ok(mut selected) = slot.lock() {
                if selected.is_none() {
                    *selected = Some(verified);
                }
            }
            return Err(e);
        }
        Ok(target)
    }

    fn run(&self, path: &Path) -> Result<(), String> {
        let (mut command, failure, timeout) = match self {
            Self::Local | Self::Remote => return Ok(()),
            Self::Ssh { address } => {
                if !ssh_target(address) {
                    return Err("请输入 user@host:/path 格式的 SSH 地址".into());
                }
                let mut cmd = Command::new(sshfs());
                cmd.args([
                    "-o",
                    "BatchMode=yes,ConnectTimeout=15,StrictHostKeyChecking=yes",
                    address,
                ])
                .arg(path);
                (cmd, "SSH 挂载失败，请检查 SSHFS、主机信任和密钥", 30)
            }
            Self::Git { address } => {
                let mut cmd = Command::new("git");
                let cli_target = external_path(path);
                cmd.env("GIT_TERMINAL_PROMPT", "0")
                    .env("GIT_ALLOW_PROTOCOL", "https:ssh")
                    .env(
                        "GIT_SSH_COMMAND",
                        "ssh -o BatchMode=yes -o StrictHostKeyChecking=yes -o ConnectTimeout=15",
                    )
                    .args(["clone", "--", address])
                    .arg(&cli_target);
                (cmd, "Git 克隆失败，请检查仓库地址、网络和凭据", 600)
            }
        };
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            command.process_group(0);
        }
        let mut child = command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| match self {
                Self::Ssh { .. } if e.kind() == std::io::ErrorKind::NotFound => {
                    "未找到 SSHFS，请安装 SSHFS 或通过 Remote 选择已挂载的目录".to_string()
                }
                _ => format!("{failure}：{e}"),
            })?;
        let start = Instant::now();
        loop {
            if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
                return if status.success() {
                    Ok(())
                } else {
                    Err(failure.into())
                };
            }
            if start.elapsed() > Duration::from_secs(timeout) {
                #[cfg(unix)]
                // The child owns a dedicated process group including its transport.
                unsafe {
                    libc::kill(-(child.id() as i32), libc::SIGKILL);
                }
                let _ = child.kill();
                let _ = child.wait();
                return Err("连接超时，请检查网络后重试".into());
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

/// Strip Windows `\\?\` verbatim prefixes produced by `canonicalize()` before
/// handing a path to MSYS2/MinGW `git.exe`, which fails on verbatim paths.
fn external_path(path: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        if let Some(s) = path.to_str() {
            if let Some(unc) = s.strip_prefix(r"\\?\UNC\") {
                return PathBuf::from(format!(r"\\{unc}"));
            }
            if let Some(rest) = s.strip_prefix(r"\\?\") {
                return PathBuf::from(rest);
            }
        }
    }
    path.to_path_buf()
}

fn sshfs() -> PathBuf {
    #[cfg(target_os = "macos")]
    for file in ["/opt/homebrew/bin/sshfs", "/usr/local/bin/sshfs"] {
        if Path::new(file).is_file() {
            return file.into();
        }
    }
    "sshfs".into()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn share_handoff_only_accepts_smb_locations_without_credentials() {
        assert!(smb_share("smb://nas/team files").is_ok());
        assert!(smb_share("smb://192.168.1.8/研发").is_ok());
        for address in [
            "smb://nas",
            "smb://name:pass@host/share",
            "smb://user@host/share",
            "smb://host/share?token=value",
            "https://host/share",
            "file:///tmp",
            "smb://host/path\\test",
        ] {
            assert!(smb_share(address).is_err());
        }
    }

    #[test]
    fn source_addresses() {
        assert!(git_target("https://example.org/team/repo.git"));
        assert!(git_target("git@example.org:team/repo.git"));
        assert!(git_target("ssh://git@example.org:2222/team/repo"));
        for value in [
            "-x",
            "file:///tmp/repo",
            "ext::cmd",
            "https://token@example.org/r",
            "user@-host:repo",
            "ssh://-oProxyCommand=id@example.org/team/repo.git",
            "ssh://git@-example.org/team/repo.git",
        ] {
            assert!(!git_target(value), "{value}");
        }
        assert!(ssh_target("dev@build:/work/app"));
        assert!(!ssh_target("-o:/work"));
        assert!(!ssh_target("dev@build:relative"));
    }
    #[test]
    fn git_uses_a_new_child_inside_an_existing_parent() {
        let dir = tempfile::tempdir().unwrap();
        let parent = dir.path().canonicalize().unwrap();
        std::fs::write(parent.join("keep"), "data").unwrap();
        let source = Source::Git {
            address: "git@example.org:team/demo.git".into(),
        };
        assert_eq!(source.select(parent.clone()).unwrap(), Some(parent.clone()));
        let target = parent.join("demo");
        for address in [
            "https://example.org/team/demo.git",
            "git@example.org:team/demo.git",
            "ssh://git@example.org/team/demo/",
        ] {
            assert_eq!(clone_target(&parent, address).unwrap(), target);
        }
        for address in [
            "https://example.org/team/...git",
            "git@example.org:team/..",
            "git@example.org:team/.git",
        ] {
            assert!(clone_target(&parent, address).is_err());
        }
        std::fs::create_dir(&target).unwrap();
        assert!(source.prepare(&parent).unwrap_err().contains("已存在"));
        assert_eq!(
            std::fs::read_to_string(parent.join("keep")).unwrap(),
            "data"
        );
    }
    #[test]
    fn ssh_mount_still_requires_empty_selected_directory() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().canonicalize().unwrap();
        let source = Source::Ssh {
            address: "dev@build:/work".into(),
        };
        source.select(target.clone()).unwrap();
        assert!(source.prepare(target.parent().unwrap()).is_err());
        std::fs::write(target.join("keep"), "data").unwrap();
        assert_eq!(source.prepare(&target).unwrap_err(), "请选择空文件夹");
        assert_eq!(source.select(target).unwrap_err(), "请选择空文件夹");
    }
}
