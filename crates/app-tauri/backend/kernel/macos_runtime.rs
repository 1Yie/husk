//! Keep the VM and its private data outside HOME, even for a home workspace.
//! DARWIN_USER_DIR is per-user persistent state, unlike TMPDIR or the cache.
use sha2::{Digest, Sha256};
use std::{
    ffi::OsStr,
    fs,
    io::{self, Write},
    os::unix::{
        ffi::OsStrExt,
        fs::{DirBuilderExt, MetadataExt, PermissionsExt},
    },
    path::{Path, PathBuf},
};

fn user_dir() -> io::Result<PathBuf> {
    let mut bytes = [0u8; libc::PATH_MAX as usize];
    // SAFETY: confstr writes at most the supplied buffer length, including NUL.
    let n = unsafe {
        libc::confstr(
            libc::_CS_DARWIN_USER_DIR,
            bytes.as_mut_ptr().cast(),
            bytes.len(),
        )
    };
    if n <= 1 || n > bytes.len() {
        return Err(io::Error::other("cannot resolve macOS user directory"));
    }
    let path = Path::new(OsStr::from_bytes(&bytes[..n - 1]));
    if !path.is_absolute() {
        return Err(io::Error::other("expected absolute macOS user directory"));
    }
    path.canonicalize()
}

fn check_dir(path: &Path, forbidden: u32) -> io::Result<()> {
    let meta = fs::symlink_metadata(path)?;
    // SAFETY: geteuid has no preconditions.
    if !meta.is_dir() || meta.uid() != unsafe { libc::geteuid() } || meta.mode() & forbidden != 0 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "unsafe Code Mode directory",
        ));
    }
    Ok(())
}

fn private_dir(parent: &Path, name: &str) -> io::Result<PathBuf> {
    let path = parent.join(name);
    match fs::DirBuilder::new().mode(0o700).create(&path) {
        Err(e) if e.kind() != io::ErrorKind::AlreadyExists => return Err(e),
        _ => {}
    }
    check_dir(&path, 0o077)?;
    Ok(path)
}

fn stage(base: &Path, built: &Path) -> io::Result<(PathBuf, PathBuf)> {
    check_dir(base, 0o022)?;
    let root = private_dir(base, "husk-code-mode")?;
    let storage = private_dir(&root, "storage")?;
    let workers = private_dir(&root, "workers")?;
    // Dev and installed builds may run concurrently. Never overwrite another
    // version, trust timestamps or follow a pre-existing destination symlink.
    let bytes = fs::read(built)?;
    let digest: String = Sha256::digest(&bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let dest = workers.join(format!("husk-code-mode-worker-{digest}"));
    let mut temp = tempfile::NamedTempFile::new_in(&workers)?;
    temp.write_all(&bytes)?;
    temp.as_file()
        .set_permissions(fs::Permissions::from_mode(0o500))?;
    temp.persist(&dest).map_err(|err| err.error)?;
    Ok((dest, storage))
}

pub(super) fn prepare(built: &Path) -> io::Result<(PathBuf, PathBuf)> {
    stage(&user_dir()?, built)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runtime_is_outside_home_and_versions_do_not_clobber_each_other() {
        let dir = user_dir().unwrap();
        check_dir(&dir, 0o022).unwrap();
        assert!(!dir.starts_with(dirs::home_dir().unwrap().canonicalize().unwrap()));
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().canonicalize().unwrap();
        let home = base.join("home");
        fs::create_dir(&home).unwrap();
        let built = home.join("worker");
        fs::write(&built, b"first").unwrap();
        let (worker, storage) = stage(&base, &built).unwrap();
        assert!(!worker.starts_with(&home) && !storage.starts_with(&home));
        assert!(!worker.starts_with(&storage));
        check_dir(&storage, 0o077).unwrap();
        fs::write(&built, b"second").unwrap();
        let (other, same) = stage(&base, &built).unwrap();
        assert_eq!(same, storage);
        assert_ne!(worker, other);
        assert_eq!(fs::read(worker).unwrap(), b"first");
        assert_eq!(fs::read(other).unwrap(), b"second");
    }

    #[test]
    fn rejects_redirected_or_public_storage() {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().canonicalize().unwrap();
        let root = private_dir(&base, "husk-code-mode").unwrap();
        let storage = root.join("storage");
        std::os::unix::fs::symlink(&base, &storage).unwrap();
        let built = std::env::current_exe().unwrap();
        assert_eq!(
            stage(&base, &built).unwrap_err().kind(),
            io::ErrorKind::PermissionDenied
        );
        fs::remove_file(&storage).unwrap();
        fs::create_dir(&storage).unwrap();
        fs::set_permissions(&storage, fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(
            stage(&base, &built).unwrap_err().kind(),
            io::ErrorKind::PermissionDenied
        );
    }
}
