//! Checks run on the opened file as well as the name. A regular file with
//! multiple links can expose a private file even if its final name is safe.
pub mod profile;
use anyhow::{ensure, Context, Result};
#[cfg(unix)]
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::{
    fs,
    path::{Path, PathBuf},
};

/// Resolve the per-user root without initializing a profile. In particular,
/// diagnostics and an explicit connection to a release Core must be read-only.
pub fn home_root() -> Result<PathBuf> {
    let home = dirs::home_dir().context("Cannot locate the Husk home directory")?;
    ensure!(
        home.is_absolute() && home.parent().is_some(),
        "Invalid Husk home directory"
    );
    Ok(home.join(".husk"))
}

/// Initialize the shared private parent before opening either build's files.
pub fn prepare_home() -> Result<PathBuf> {
    prepare_root(&home_root()?)
}

fn prepare_root(root: &Path) -> Result<PathBuf> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        match fs::DirBuilder::new().mode(0o700).create(root) {
            Err(e) if e.kind() != std::io::ErrorKind::AlreadyExists => return Err(e.into()),
            _ => {}
        }
        // Older versions may have used ~/.husk as a workspace directory.
        // Tighten only a user-owned, non-writable-by-others directory and
        // only on the descriptor we verified. Never chmod any of its entries.
        let dir = fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_DIRECTORY)
            .open(root)?;
        let opened = dir.metadata()?;
        // SAFETY: geteuid takes no arguments.
        ensure!(
            opened.uid() == unsafe { libc::geteuid() } && opened.mode() & 0o722 == 0o700,
            "Unsafe Husk home directory: {}",
            root.display()
        );
        if opened.mode() & 0o077 != 0 {
            dir.set_permissions(fs::Permissions::from_mode(0o700))?;
        }
        let named = root.symlink_metadata()?;
        ensure!(
            named.dev() == opened.dev() && named.ino() == opened.ino(),
            "Husk home directory changed"
        );
    }
    // Validates the owner and rejects junctions before tightening an
    // inherited ACL on an existing directory.
    #[cfg(windows)]
    private_dir(root)?;
    check_dir(root)?;
    Ok(root.canonicalize()?)
}

/// Current and historical profile locations used for storage ownership and
/// isolated runtime policy, including paths that do not yet exist.
pub fn application_roots() -> Vec<std::path::PathBuf> {
    let mut roots = std::collections::BTreeSet::new();
    let mut add = |path: std::path::PathBuf| {
        if let Ok(real) = path.canonicalize() {
            roots.insert(real);
        }
        roots.insert(path);
    };
    let bases = [dirs::config_dir(), dirs::data_dir(), dirs::data_local_dir()]
        .into_iter()
        .flatten()
        .collect::<std::collections::BTreeSet<_>>();
    for base in bases {
        let real = base.canonicalize().ok().filter(|p| p != &base);
        for name in [
            "agent-rs",
            "husk",
            "husk-dev",
            "husk-core",
            "husk-core-dev",
            "husk-runtime",
        ] {
            add(base.join(name));
            if let Some(real) = &real {
                add(real.join(name));
            }
        }
    }
    if let Some(home) = dirs::home_dir() {
        // Include the canonical parent even before the new root exists,
        // including Windows verbatim paths and symlinked Unix home directories.
        if let Ok(real) = home.canonicalize() {
            add(real.join(".husk"));
        }
        for name in [".husk", ".config/husk", ".config/agent-rs"] {
            add(home.join(name));
        }
    }
    roots.into_iter().collect()
}

#[cfg(windows)]
pub mod windows;
#[cfg(windows)]
pub use windows::{check_dir, private_dir};

#[cfg(unix)]
pub fn private_dir(dir: &Path) -> Result<()> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)?;
    check_dir(dir)
}

#[cfg(unix)]
pub fn check_dir(dir: &Path) -> Result<()> {
    let m = dir.symlink_metadata()?;
    // SAFETY: geteuid takes no arguments.
    ensure!(
        m.is_dir() && m.uid() == unsafe { libc::geteuid() } && m.mode() & 0o077 == 0,
        "Core directory must be private: {}",
        dir.display()
    );
    Ok(())
}

pub fn check_file(file: &fs::File) -> Result<fs::Metadata> {
    let meta = file.metadata()?;
    ensure!(meta.is_file(), "Expected a regular file");
    #[cfg(unix)]
    ensure!(meta.nlink() == 1, "Hard-linked file");
    #[cfg(windows)]
    windows::check_file(file)?;
    Ok(meta)
}

pub fn read_file(path: &Path) -> Result<fs::File> {
    let mut opts = fs::OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    opts.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        windows::check_path(path)?;
        opts.custom_flags(windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = opts.open(path)?;
    check_file(&file)?;
    Ok(file)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn private_home_creation_is_idempotent_and_refuses_files() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join(".husk");
        let real = prepare_root(&root).unwrap();
        assert_eq!(real, root.canonicalize().unwrap());
        check_dir(&root).unwrap();
        assert_eq!(prepare_root(&root).unwrap(), real);
        let file = root.join("not-a-directory");
        fs::write(&file, b"unchanged").unwrap();
        assert!(prepare_root(&file).is_err());
        assert_eq!(fs::read(file).unwrap(), b"unchanged");
    }

    #[cfg(unix)]
    #[test]
    fn legacy_home_tightens_only_the_verified_top_level_directory() {
        use std::os::unix::fs::{symlink, PermissionsExt};
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join(".husk");
        let child = root.join("attachments");
        fs::create_dir_all(&child).unwrap();
        let mode = |p: &Path| p.metadata().unwrap().mode() & 0o777;
        fs::set_permissions(&child, fs::Permissions::from_mode(0o755)).unwrap();
        fs::set_permissions(&root, fs::Permissions::from_mode(0o755)).unwrap();
        let alias = temp.path().join("alias");
        symlink(&root, &alias).unwrap();
        assert!(prepare_root(&alias).is_err());
        assert_eq!(mode(&root), 0o755);
        prepare_root(&root).unwrap();
        assert_eq!(mode(&root), 0o700);
        assert_eq!(mode(&child), 0o755);
        for bits in [0o775, 0o757] {
            fs::set_permissions(&root, fs::Permissions::from_mode(bits)).unwrap();
            assert!(prepare_root(&root).is_err());
            assert_eq!(mode(&root), bits);
        }
    }

    #[test]
    fn rejects_shared_files_and_non_directories() {
        let base = tempfile::tempdir().unwrap();
        let dir = base.path().join("private");
        private_dir(&dir).unwrap();
        check_dir(&dir).unwrap();
        let file = dir.join("a");
        fs::write(&file, b"hello").unwrap();
        read_file(&file).unwrap();
        assert!(check_dir(&file).is_err());
        assert!(read_file(&dir).is_err());
        fs::hard_link(&file, dir.join("b")).unwrap();
        assert!(read_file(&file).is_err());
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&file, dir.join("c")).unwrap();
            assert!(read_file(&dir.join("c")).is_err());
        }
    }
}
