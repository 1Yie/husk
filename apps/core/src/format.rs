//! A small profile header belongs to the owner. Inspect before opening redb
//! or doing any migration. A missing header denotes a compatible old profile.
use anyhow::{ensure, Context, Result};
use husk_ipc::protocol::FORMAT;
use std::{io::Read, path::Path};

pub fn sync(dir: &Path) -> Result<()> {
    #[cfg(unix)]
    std::fs::File::open(dir)?.sync_all()?;
    #[cfg(not(unix))]
    let _ = dir;
    Ok(())
}
/// Validate the opened object, not a different path stat. Reject changes
/// that would otherwise turn a valid prefix into a truncated JSON document.
pub fn read_json<T: serde::de::DeserializeOwned>(path: &Path, limit: u64) -> Result<T> {
    let file = husk_private_fs::read_file(path)?;
    ensure!(file.metadata()?.len() <= limit, "JSON file too large");
    let mut data = Vec::new();
    file.take(limit + 1).read_to_end(&mut data)?;
    ensure!(data.len() as u64 <= limit, "JSON file too large");
    Ok(serde_json::from_slice(&data)?)
}
pub fn validate(dir: &Path) -> Result<()> {
    let pending = dir.join("restore.pending");
    ensure!(
        !pending.try_exists()? && !pending.is_symlink(),
        "Interrupted restore. Repeat --restore with the original snapshot"
    );
    let path = dir.join("format.json");
    if !path.try_exists()? && !path.is_symlink() {
        return Ok(());
    }
    let header: serde_json::Value = read_json(&path, 4096).context("Invalid storage format")?;
    ensure!(
        header["format"] == FORMAT,
        "Unsupported Husk Core storage format"
    );
    Ok(())
}
pub fn initialize(dir: &Path) -> Result<()> {
    let path = dir.join("format.json");
    if path.try_exists()? {
        return Ok(());
    }
    let mut file = tempfile::NamedTempFile::new_in(dir)?;
    serde_json::to_writer(file.as_file_mut(), &serde_json::json!({"format":FORMAT}))?;
    file.as_file_mut().sync_all()?;
    file.persist_noclobber(path)?;
    sync(dir)
}
