//! Coordination shared by the owner, its clients and offline maintenance.
//! Keep file validation and lock identities identical across all three.
use anyhow::{Context, Result};
use husk_private_fs::check_dir;
#[cfg(windows)]
use husk_private_fs::windows;
#[cfg(unix)]
use std::os::unix::fs::OpenOptionsExt;
use std::{
    fs,
    path::Path,
    time::{Duration, Instant},
};

pub(super) fn lock_file(dir: &Path, name: &str) -> Result<fs::File> {
    open_lock(dir, name, false)
}

/// On Windows an exclusive share mode survives a handoff to the installer.
/// Byte-range locks on their own would disappear when the GUI exits.
pub(super) fn installation_file(dir: &Path) -> Result<fs::File> {
    open_lock(dir, "maintenance.lock", true)
}

fn open_lock(dir: &Path, name: &str, _exclusive: bool) -> Result<fs::File> {
    let mut opts = fs::OpenOptions::new();
    opts.write(true).create(true).truncate(false);
    #[cfg(unix)]
    opts.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .mode(0o600);
    let path = dir.join(name);
    #[cfg(windows)]
    if path.exists() {
        windows::check_path(&path)?;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        opts.custom_flags(0x00200000); // FILE_FLAG_OPEN_REPARSE_POINT
        if _exclusive {
            opts.share_mode(0);
        }
    }
    let file = opts.open(path)?;
    husk_private_fs::check_file(&file)?;
    Ok(file)
}
/// Direct invocations use the same installation barrier as auto-launch.
pub fn startup_permit(dir: &Path) -> Result<fs::File> {
    let guard = lock_file(dir, "maintenance.lock")?;
    fs2::FileExt::try_lock_shared(&guard).context("Core update in progress")?;
    Ok(guard)
}

pub fn owner_file(dir: &Path) -> Result<fs::File> {
    #[cfg(unix)]
    return Ok(fs::File::open(dir)?);
    #[cfg(windows)]
    return lock_file(dir, "owner.lock");
}

pub(super) fn locked(e: &std::io::Error) -> bool {
    e.kind() == std::io::ErrorKind::WouldBlock
        || e.raw_os_error() == fs2::lock_contended_error().raw_os_error()
}

/// Serialize model publication with offline import and backup.
pub fn model_lock(home: &Path) -> Result<fs::File> {
    check_dir(home)?;
    let file = lock_file(home, "config.lock")?;
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match fs2::FileExt::try_lock_exclusive(&file) {
            Ok(()) => return Ok(file),
            Err(e) if locked(&e) && Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(e) => return Err(e).context("模型配置正在被其他进程使用，请稍后再试"),
        }
    }
}
