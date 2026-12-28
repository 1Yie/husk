//! All builds share the same home and project layout. A process chooses its
//! role before accessing the model configuration or installing native drivers.
use std::{
    io,
    path::{Path, PathBuf},
    sync::OnceLock,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Role {
    Core,
    Client,
}

pub const CORE_ID: &str = "husk-core";
static ROLE: OnceLock<Role> = OnceLock::new();

pub const fn workspace_dir_name() -> &'static str {
    ".husk"
}

// The embedded client's files ended in a bare content hash. Its history may
// still live in a different store. Never collect those as managed orphans.
pub fn staged_name(stem: &str, hash: u64, ext: &str) -> String {
    format!("{stem}-{hash:016x}-husk{ext}")
}

pub fn staged_hash(name: &str) -> Option<u64> {
    let (base, ext) = name.rsplit_once("-husk")?;
    if !ext.is_empty() && !ext.starts_with('.') {
        return None;
    }
    let (_, hash) = base.rsplit_once('-')?;
    if hash.len() != 16 {
        return None;
    }
    u64::from_str_radix(hash, 16).ok()
}

/// Search existing project files in place. Older Core builds stored absolute
/// paths in history and plugin grants, so moving these trees would break them.
/// A host with its own workspace namespace never inherits Husk projects.
pub fn workspace_read_dirs(root: &Path, current: &str, child: &str) -> Vec<PathBuf> {
    fn plain_dir(path: &Path) -> bool {
        #[cfg(windows)]
        if crate::windows::check_path(path).is_err() {
            return false;
        }
        path.symlink_metadata().is_ok_and(|m| m.is_dir())
    }

    let legacy = [".husk-core", ".husk-core-dev"];
    std::iter::once(current)
        .chain(
            legacy
                .into_iter()
                .filter(|_| current == workspace_dir_name()),
        )
        .map(|name| root.join(name))
        .filter(|path| plain_dir(path))
        .map(|path| path.join(child))
        .filter(|path| plain_dir(path))
        .collect()
}

pub fn headless() -> bool {
    ROLE.get() == Some(&Role::Core)
}

/// The native client shares the daemon's project namespace, but never
/// initializes session storage. Native drivers are only installed in this role.
pub fn install_client() -> io::Result<&'static str> {
    install(Role::Client)
}

pub fn install_core() -> io::Result<&'static str> {
    install(Role::Core)
}

fn install(role: Role) -> io::Result<&'static str> {
    if std::env::var_os("AGENT_SESSION_DB").is_some() {
        return Err(io::Error::other("Unset AGENT_SESSION_DB for managed roles"));
    }
    if *ROLE.get_or_init(|| role) != role {
        return Err(io::Error::other("Cannot switch process roles"));
    }
    Ok(workspace_dir_name())
}
