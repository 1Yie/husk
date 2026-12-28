//! A system administrator or session manager delegates a cgroup v2 subtree.
//! Never move the daemon, enable a controller, create a delegation or use
//! a workspace-provided launcher. The sandbox pins and rechecks the cgroup
//! and cgroup.kill for each worker.
use std::{
    fs,
    os::{
        fd::AsRawFd,
        unix::fs::{MetadataExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
};

const UNAVAILABLE: &str =
    "需要为非 root 用户委派可写的 cgroup v2 子树并设置 HUSK_CODE_MODE_CGROUP。";
const PRIVATE: &str = "Code Mode 私有目录或可执行文件不安全，请检查安装与目录权限。";

pub(super) fn delegated() -> Result<PathBuf, String> {
    let parent = std::env::var_os("HUSK_CODE_MODE_CGROUP")
        .map(PathBuf::from)
        .ok_or(UNAVAILABLE)?;
    validate(&parent).map_err(|_| UNAVAILABLE)?;
    Ok(parent)
}

fn validate(parent: &Path) -> Result<(), ()> {
    let base = Path::new("/sys/fs/cgroup");
    // SAFETY: getuid / geteuid take no arguments.
    let (uid, euid) = unsafe { (libc::getuid(), libc::geteuid()) };
    if uid == 0
        || uid != euid
        || !parent.starts_with(base)
        || parent == base
        || parent.canonicalize().map_err(|_| ())? != parent
    {
        return Err(());
    }
    let dir = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_DIRECTORY)
        .open(parent)
        .map_err(|_| ())?;
    let meta = dir.metadata().map_err(|_| ())?;
    if meta.uid() != uid || meta.mode() & 0o222 != 0o200 {
        return Err(());
    }
    let mut stat = std::mem::MaybeUninit::<libc::statfs>::uninit();
    // SAFETY: the descriptor remains open, successful fstatfs initializes stat.
    if unsafe { libc::fstatfs(dir.as_raw_fd(), stat.as_mut_ptr()) } != 0
        || unsafe { stat.assume_init() }.f_type != libc::CGROUP2_SUPER_MAGIC
    {
        return Err(());
    }
    if fs::read_to_string(parent.join("cgroup.type"))
        .map_err(|_| ())?
        .trim()
        != "domain"
    {
        return Err(());
    }
    // Opening has no migration side effects. The isolated child alone joins
    // a freshly minted subgroup, before exec.
    fs::OpenOptions::new()
        .write(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(parent.join("cgroup.procs"))
        .map_err(|_| ())?;
    Ok(())
}

pub(super) fn prepare(
    data: &Path,
    built: &Path,
) -> Result<(PathBuf, PathBuf, PathBuf, Vec<PathBuf>), String> {
    let launcher = built.with_file_name("agent-sandbox-launcher");
    if !launcher.is_file() {
        return Err("安装中缺少 agent-sandbox-launcher，请重新安装完整应用。".into());
    }
    let trusted = |p: &Path| {
        p.metadata()
            .is_ok_and(|m| m.uid() == 0 && m.mode() & 0o022 == 0)
    };
    let bwrap = Path::new("/usr/bin/bwrap");
    if !trusted(bwrap)
        || !bwrap.is_file()
        || bwrap.is_symlink()
        || !bwrap.metadata().is_ok_and(|m| m.mode() & 0o111 != 0)
    {
        return Err("需要系统安装的 Bubblewrap（/usr/bin/bwrap）。".into());
    }
    let libs: Vec<_> = ["/usr/lib", "/usr/lib64", "/lib", "/lib64"]
        .into_iter()
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
        .collect();
    if libs.is_empty() || libs.iter().any(|p| !trusted(p)) {
        return Err("无法验证系统动态库目录。".into());
    }
    let (workers, storage) = super::private_directories(data).map_err(|_| PRIVATE)?;
    let stage = |path: &Path, name: &str| {
        super::unix_stage::install(&workers, path, name).map_err(|_| PRIVATE)
    };
    Ok((
        stage(built, "husk-code-mode-worker")?,
        storage,
        stage(&launcher, "agent-sandbox-launcher")?,
        libs,
    ))
}

#[test]
fn arbitrary_directory_is_not_a_delegation() {
    let tmp = tempfile::tempdir().unwrap();
    assert!(validate(tmp.path()).is_err());
    assert!(validate(Path::new("/sys/fs/cgroup")).is_err());
    assert!(validate(Path::new("relative")).is_err());
}
