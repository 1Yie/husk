//! Use the same user-private staging layout as Linux and Windows.
//! The executable is verified by content even when another process won the install.
use std::path::{Path, PathBuf};

pub(super) fn prepare(data: &Path, built: &Path) -> anyhow::Result<(PathBuf, PathBuf)> {
    let (workers, storage) = super::private_directories(data)?;
    let dest = super::unix_stage::install(&workers, built, "husk-code-mode-worker")?;
    Ok((dest, storage))
}

#[cfg(test)]
mod tests {
    use super::*;
    use husk_private_fs::{check_dir, private_dir};
    use std::{fs, os::unix::fs::PermissionsExt};

    #[test]
    fn private_runtime_follows_the_profile_without_clobbering_other_versions() {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().canonicalize().unwrap();
        let data = home.join(".husk/data");
        let project = home.join("workspace");
        private_dir(&data).unwrap();
        fs::create_dir(&project).unwrap();
        let built = project.join("worker");
        fs::write(&built, b"first").unwrap();
        let (worker, storage) = prepare(&data, &built).unwrap();
        assert!(worker.starts_with(data.join("code-mode-worker")));
        assert_eq!(storage, data.join("code-mode"));
        assert!(!worker.starts_with(&project) && !storage.starts_with(&project));
        assert!(!worker.starts_with(&storage));
        check_dir(&storage).unwrap();
        let (same_worker, same_storage) = prepare(&data, &built).unwrap();
        assert_eq!(worker, same_worker);
        assert_eq!(storage, same_storage);
        fs::write(&built, b"second").unwrap();
        let (other, same) = prepare(&data, &built).unwrap();
        assert_eq!(same, storage);
        assert_ne!(worker, other);
        assert_eq!(fs::read(worker).unwrap(), b"first");
        assert_eq!(fs::read(other).unwrap(), b"second");
    }

    #[test]
    fn rejects_redirected_worker_and_corrupt_reuse() {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().canonicalize().unwrap();
        let data = base.join("data");
        private_dir(&data).unwrap();
        let source = base.join("built");
        let redirected = base.join("alias");
        fs::write(&source, b"worker").unwrap();
        std::os::unix::fs::symlink(&source, &redirected).unwrap();
        assert!(prepare(&data, &redirected).is_err());
        fs::set_permissions(&source, fs::Permissions::from_mode(0o666)).unwrap();
        assert!(prepare(&data, &source).is_err());
        fs::set_permissions(&source, fs::Permissions::from_mode(0o500)).unwrap();
        let (dest, _) = prepare(&data, &source).unwrap();
        fs::set_permissions(&dest, fs::Permissions::from_mode(0o700)).unwrap();
        fs::write(&dest, b"tampered").unwrap();
        assert!(prepare(&data, &source).is_err());
    }

    #[test]
    fn rejects_redirected_or_public_storage() {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().canonicalize().unwrap();
        let data = base.join("data");
        private_dir(&data).unwrap();
        let storage = data.join("code-mode");
        std::os::unix::fs::symlink(&base, &storage).unwrap();
        assert!(super::super::private_directories(&data).is_err());
        fs::remove_file(&storage).unwrap();
        fs::create_dir(&storage).unwrap();
        fs::set_permissions(&storage, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(super::super::private_directories(&data).is_err());
    }
}
