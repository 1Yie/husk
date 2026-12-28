//! Move executable and snapshot roots out of the project. Never update a
//! running executable in place, and never trust mtimes as a version check.
use anyhow::{ensure, Result};
use husk_private_fs::{
    read_file,
    windows::{private_file, protect_new},
};
use sha2::{Digest, Sha256};
use std::{
    io::{Read, Write},
    path::{Path, PathBuf},
};

pub(super) fn prepare(data: &Path, built: &Path) -> Result<(PathBuf, PathBuf)> {
    // canonicalize() returns verbatim drive paths. Convert only when ordinary
    // Win32 semantics are equivalent. Never accept UNC or device namespaces.
    let data = dunce::simplified(data);
    ensure!(
        matches!(data.components().next(), Some(std::path::Component::Prefix(p))
        if matches!(p.kind(), std::path::Prefix::Disk(_)))
            && data.is_absolute(),
        "Worker data must be on an absolute local drive"
    );
    let (workers, storage) = super::private_directories(data)?;
    let mut bytes = Vec::new();
    let mut file = read_file(built)?;
    file.read_to_end(&mut bytes)?;
    ensure!(!bytes.is_empty(), "Empty worker");
    let sha = Sha256::digest(&bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    let dest = workers.join(format!("husk-code-mode-worker-{sha}.exe"));
    if !dest.try_exists()? && !dest.is_symlink() {
        let mut stage = tempfile::NamedTempFile::new_in(&workers)?;
        stage.write_all(&bytes)?;
        stage.as_file().sync_all()?;
        protect_new(stage.path())?;
        if let Err(e) = stage.persist_noclobber(&dest) {
            if e.error.kind() != std::io::ErrorKind::AlreadyExists {
                return Err(e.error.into());
            }
        }
    }
    let mut copy = Vec::new();
    let mut actual = private_file(&dest)?;
    ensure!(
        actual.metadata()?.len() == bytes.len() as u64
            && actual.read_to_end(&mut copy)? == bytes.len()
            && bytes == copy,
        "Untrusted staged worker"
    );
    Ok((dest, storage))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    #[test]
    fn separate_versions_and_tamper_rejection() {
        let dir = tempfile::tempdir().unwrap();
        let built = dir.path().join("worker.exe");
        let data = dir.path().join("profile");
        husk_private_fs::private_dir(&data).unwrap();
        fs::write(&built, b"version1").unwrap();
        let (one, storage) = prepare(&data, &built).unwrap();
        assert!(!one.starts_with(&storage));
        fs::write(&built, b"version2").unwrap();
        let (two, canonical_storage) = prepare(&data.canonicalize().unwrap(), &built).unwrap();
        assert_eq!(
            canonical_storage.canonicalize().unwrap(),
            storage.canonicalize().unwrap()
        );
        drop(agent_sandbox::snapshot::WorkerScope::prepare(&canonical_storage).unwrap());
        assert_ne!(one, two);
        assert_eq!(fs::read(one).unwrap(), b"version1");
        fs::write(&two, b"tampered").unwrap();
        assert!(prepare(&data, &built).is_err());
    }
}
