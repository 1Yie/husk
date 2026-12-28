//! Offline, copy-only transition. Never modify an old profile or replace a live data tree.
use anyhow::{ensure, Context, Result};
use husk_ipc::{locks, managed};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
};

type Inventory = BTreeMap<String, String>;
mod profile;

fn inventory(root: &Path, to: Option<&Path>) -> Result<Inventory> {
    let mut todo = Vec::new();
    for name in ["memory.db", "conversations"] {
        let path = root.join(name);
        if path.try_exists()? {
            todo.push((path, PathBuf::from(name)));
        }
    }
    let files = copy_files(todo, to)?;
    ensure!(!files.is_empty(), "No session or memory files found");
    Ok(files)
}

fn copy_files(mut todo: Vec<(PathBuf, PathBuf)>, to: Option<&Path>) -> Result<Inventory> {
    let mut files = Inventory::new();
    let mut directories = Vec::new();
    while let Some((path, relative)) = todo.pop() {
        let rel = relative.as_path();
        let meta = path.symlink_metadata()?;
        #[cfg(windows)]
        husk_ipc::windows::check_path(&path)?;
        ensure!(
            !meta.is_symlink(),
            "Refusing redirected storage: {}",
            path.display()
        );
        if meta.is_dir() {
            if let Some(to) = to {
                let target = to.join(rel);
                ensure!(
                    !target.try_exists()? && !target.is_symlink(),
                    "Duplicate snapshot directory"
                );
                managed::private_dir(&target)?;
                directories.push(target);
            }
            for entry in fs::read_dir(path)? {
                let entry = entry?;
                todo.push((entry.path(), rel.join(entry.file_name())));
            }
            continue;
        }
        ensure!(meta.is_file(), "Not a regular file");
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            ensure!(meta.nlink() == 1, "Refusing hard-linked storage");
        }
        #[cfg(windows)]
        let mut src = husk_ipc::windows::read_file(&path)?;
        #[cfg(unix)]
        let mut src = {
            use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
            let src = fs::OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
                .open(&path)?;
            let opened = src.metadata()?;
            ensure!(
                opened.nlink() == 1 && opened.dev() == meta.dev() && opened.ino() == meta.ino(),
                "Storage changed during copy"
            );
            src
        };
        ensure!(src.metadata()?.is_file(), "Invalid storage object");
        let mut out = to
            .map(|dir| fs::File::create_new(dir.join(rel)))
            .transpose()?;
        let mut digest = Sha256::new();
        let mut buffer = [0; 64 * 1024];
        loop {
            let n = src.read(&mut buffer)?;
            if n == 0 {
                break;
            }
            digest.update(&buffer[..n]);
            if let Some(file) = out.as_mut() {
                file.write_all(&buffer[..n])?;
            }
        }
        if let Some(file) = out {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                file.set_permissions(fs::Permissions::from_mode(
                    if meta.permissions().mode() & 0o100 != 0 {
                        0o700
                    } else {
                        0o600
                    },
                ))?;
            }
            file.sync_all()?;
        }
        let name = rel
            .to_str()
            .context("Non-UTF-8 state path")?
            .replace(std::path::MAIN_SEPARATOR, "/");
        files.insert(
            name,
            digest
                .finalize()
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect(),
        );
    }
    // Publish directory entries only after every child is durable.
    for path in directories.into_iter().rev() {
        crate::format::sync(&path)?;
    }
    Ok(files)
}

enum MemoryGuard {
    Verified { _reader: redb::ReadOnlyDatabase },
    Recoverable { _lock: redb::backends::FileBackend },
}

/// Keep the writer excluded while comparing and publishing the inventory.
/// Some embedded versions held a process-wide redb cache until process exit.
/// Those files can have a valid last commit but no clean-close allocator state.
/// Prove recovery on a private disposable copy, retaining the exact bytes in
/// both the snapshot and the restored tree until Core's first normal open.
fn check_memory(dir: &Path, scratch: &Path) -> Result<Option<MemoryGuard>> {
    use redb::{backends::FileBackend, DatabaseError, StorageBackend};
    use std::ops::Bound::Unbounded;
    let path = dir.join("memory.db");
    if !path.try_exists()? && !path.is_symlink() {
        return Ok(None);
    }
    let mut file = husk_private_fs::read_file(&path)?;
    let mut builder = redb::Builder::new();
    builder.set_check_integrity_on_open(true);
    match builder.open_read_only_with_backend(FileBackend::new(file.try_clone()?)) {
        Ok(db) => return Ok(Some(MemoryGuard::Verified { _reader: db })),
        Err(DatabaseError::RepairAborted) => {}
        Err(err) => return Err(err).context("Memory is occupied or corrupt"),
    }
    // Only this branch lacks redb's normal read guard. Lock the entire
    // original before copying. Never open the source for writing.
    let reader = FileBackend::new(file.try_clone()?);
    ensure!(
        reader.try_lock_shared_range(Unbounded, Unbounded)?,
        "Memory is occupied"
    );
    let mut copy = tempfile::NamedTempFile::new_in(scratch)?;
    std::io::copy(&mut file, copy.as_file_mut())?;
    copy.as_file().sync_all()?;
    drop(
        builder
            .open(copy.path())
            .context("Memory recovery failed on private copy")?,
    );
    builder
        .open_read_only(copy.path())
        .context("Recovered memory failed verification")?;
    Ok(Some(MemoryGuard::Recoverable { _lock: reader }))
}

fn transfer(source: &Path, destination: &Path, restore: bool) -> Result<()> {
    let source = source.canonicalize()?;
    let parent = destination.parent().context("Missing destination parent")?;
    let parent = if parent.as_os_str().is_empty() {
        std::env::current_dir()?
    } else {
        parent.canonicalize()?
    };
    let destination = parent.join(
        destination
            .file_name()
            .context("Missing destination name")?,
    );
    ensure!(
        !destination.starts_with(&source) && !source.starts_with(&destination),
        "Directories overlap"
    );
    ensure!(
        !destination.try_exists()? && !destination.is_symlink(),
        "Destination exists; restore only to a fresh profile"
    );
    let mut builder = tempfile::Builder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(fs::Permissions::from_mode(0o700));
    }
    let stage = builder.prefix(".husk-stage-").tempdir_in(&parent)?;
    managed::private_dir(stage.path())?;
    let _reader = check_memory(&source, stage.path())?;
    let files = inventory(&source, Some(stage.path()))?;
    ensure!(
        files == inventory(&source, None)?,
        "Source changed during copy"
    );
    ensure!(
        files == inventory(stage.path(), None)?,
        "Copied data mismatch"
    );
    check_memory(stage.path(), stage.path())?;
    if restore {
        let manifest: serde_json::Value =
            crate::format::read_json(&source.join("snapshot.json"), 64 * 1024 * 1024)?;
        ensure!(
            manifest["format"] == 1 && manifest["files"] == serde_json::to_value(&files)?,
            "Snapshot integrity check failed"
        );
    } else {
        let mut file = fs::File::create_new(stage.path().join("snapshot.json"))?;
        serde_json::to_writer(&mut file, &serde_json::json!({"format":1,"files":files}))?;
        file.sync_all()?;
    }
    ensure!(
        !destination.try_exists()?,
        "Destination changed during copy"
    );
    fs::rename(stage.path(), &destination)?;
    println!(
        "Verified {} files in {}",
        files.len(),
        destination.display()
    );
    Ok(())
}

/// The caller already holds the new profile's owner lock. Freeze the
/// previous installation for the entire copy, including final verification.
pub fn relocate(dir: &Path) -> Result<()> {
    let candidates = managed::previous_cores(dir)?;
    if candidates.is_empty() {
        return Ok(());
    }
    let snapshot = dir.join("home-snapshot");
    for previous in candidates {
        if snapshot.try_exists()? && dir.join("restore.pending").try_exists()? {
            // The committed inventory can resume even if the old install was removed.
            return profile::restore_legacy(&snapshot, dir, &profile::Source::managed(&previous));
        }
        managed::check_dir(&previous)?;
        let previous = previous.canonicalize()?;
        ensure!(
            !dir.starts_with(&previous) && !previous.starts_with(dir),
            "Overlapping Core profiles"
        );
        let _permit = locks::startup_permit(&previous)?;
        let owner = locks::owner_file(&previous)?;
        fs2::FileExt::try_lock_exclusive(&owner)
            .context("旧版 Husk Core 仍在使用资料，请先退出旧版后再启动")?;
        crate::format::validate(&previous)?;
        crate::format::validate(dir)?;
        let original = profile::Source::managed(&previous);
        if snapshot.try_exists()? {
            if !previous.join("format.json").try_exists()? && original.is_empty()? {
                continue;
            }
        } else if !profile::backup_if_present(&original, &snapshot)? {
            // An explicit blank start is durable. A log-only directory is
            // not a decision and must not hide the next source.
            if previous.join("format.json").try_exists()? {
                return crate::format::initialize(dir);
            }
            continue;
        }
        return profile::restore_legacy(&snapshot, dir, &original);
    }
    ensure!(
        !snapshot.try_exists()?,
        "Migration source no longer matches the snapshot"
    );
    Ok(())
}

pub fn run(args: &[std::ffi::OsString]) -> Result<()> {
    match args {
        [cmd] if cmd=="--migrate-home" => {
            let dir = managed::storage()?;
            let _permit = locks::startup_permit(&dir)?;
            let owner = locks::owner_file(&dir)?;
            fs2::FileExt::try_lock_exclusive(&owner).context("Core profile already in use")?;
            relocate(&dir)
        }
        [cmd] if cmd=="--migrate-legacy"||cmd=="--init-empty"=>{
            let dir=managed::storage()?;
            let _permit=locks::startup_permit(&dir)?;
            let owner=locks::owner_file(&dir)?;
            fs2::FileExt::try_lock_exclusive(&owner).context("请关闭所有客户端并等待 Core 退出")?;
            if cmd=="--init-empty" {
                crate::format::validate(&dir)?;
                for name in ["home-snapshot", "legacy-snapshot", "format.json", "data", "config"] {
                    let path = dir.join(name);
                    ensure!(!path.try_exists()? && !path.is_symlink(), "已有 Core 资料或迁移快照，请勿覆盖");
                }
                return crate::format::initialize(&dir);
            }
            relocate(&dir)?;
            let (data,config)=managed::legacy_sources(&dir)?.context("未找到可迁移的旧资料，或 Core 已初始化")?;
            let snapshot=dir.join("legacy-snapshot");
            if !snapshot.try_exists()? {
                crate::format::validate(&dir)?;
                for part in ["config","data","native"]{
                    let target=dir.join(part);
                    ensure!(!target.try_exists()?&&!target.is_symlink(),"已有 Core 资料，请勿覆盖");
                }
                profile::backup(profile::Source::detected(&data,&config)?,&snapshot)
                    .context("无法校验旧资料。请确保旧版本已经退出、存储可读且磁盘空间充足")?;
            }
            // Before the first rename an old application may still have
            // changed the source. After the marker, resume that exact snapshot.
            let original=profile::Source::detected(&data,&config)?;
            profile::restore_legacy(&snapshot,&dir,&original)
        }
        [cmd, data, config, output] if cmd=="--snapshot-legacy"=>{
            profile::backup(profile::Source::legacy(Path::new(data),Path::new(config))?,Path::new(output))
        }
        [cmd, old, output] if cmd == "--snapshot-legacy" => {
            transfer(Path::new(old), Path::new(output), false)
        }
        [cmd, path] if cmd == "--backup" || cmd == "--restore" => {
            let dir = managed::storage()?;
            let _maintenance=locks::startup_permit(&dir)?;
            let owner = locks::owner_file(&dir)?;
            fs2::FileExt::try_lock_exclusive(&owner)
                .context("Close all clients and wait for core shutdown")?;
            let data = dir.join("data");
            let path = PathBuf::from(path);
            if cmd == "--backup" {
                relocate(&dir)?;
                crate::format::validate(&dir)?;
                let _guard = locks::model_lock(&dir)?;
                crate::home::check_models(&dir)?;
                profile::backup(profile::Source::live(&dir),&path)
            } else if profile::legacy_snapshot(&path)? {
                crate::format::validate(&dir)?;
                transfer(&path,&data,true)
            } else {
                profile::restore(&path,&dir)
            }
        }
        _ => anyhow::bail!(
            "Usage: husk-core --migrate-legacy | --init-empty | --backup DIR | --snapshot-legacy OLD_DATA [OLD_CONFIG] DIR | --restore DIR"
        ),
    }
}

#[test]
fn restores_verified_data_once_and_rejects_tampering() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let source = root.join("source");
    fs::create_dir_all(source.join("conversations")).unwrap();
    let db = redb::Database::create(source.join("memory.db")).unwrap();
    let snapshot = root.join("snapshot");
    assert!(transfer(&source, &snapshot, false).is_err());
    drop(db);
    fs::write(source.join("conversations/row.jsonl"), b"{}").unwrap();
    transfer(&source, &snapshot, false).unwrap();
    let recovered = root.join("restored");
    transfer(&snapshot, &recovered, true).unwrap();
    assert!(transfer(&snapshot, &recovered, true).is_err());
    fs::write(snapshot.join("conversations/row.jsonl"), b"changed").unwrap();
    let invalid = root.join("invalid");
    assert!(transfer(&snapshot, &invalid, true).is_err());
    assert!(!invalid.exists());
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn legacy_combined_profile_round_trip_skips_tokens_and_resumes_interrupted_restore() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap().join(".husk");
        managed::private_dir(&root).unwrap();
        let old = root.join("old");
        fs::create_dir_all(old.join("office")).unwrap();
        drop(redb::Database::create(old.join("memory.db")).unwrap());
        fs::write(old.join("config.toml"), "model").unwrap();
        fs::write(old.join("desktop.ticket"), "must not move").unwrap();
        fs::write(old.join("computer.json"), "disabled").unwrap();
        fs::write(old.join("office/a"), "document").unwrap();
        let snapshot = root.join("backup");
        profile::backup(profile::Source::legacy(&old, &old).unwrap(), &snapshot).unwrap();
        assert!(snapshot.join("config/config.toml").exists());
        assert!(snapshot.join("native/computer.json").exists());
        assert!(snapshot.join("data/office/a").exists());
        assert!(!snapshot.join("config/desktop.ticket").exists());
        assert!(!snapshot.join("data/desktop.ticket").exists());
        let fresh = root.join("fresh");
        managed::private_dir(&fresh).unwrap();
        fs::copy(
            snapshot.join("snapshot.json"),
            fresh.join("restore.pending"),
        )
        .unwrap();
        managed::private_dir(&fresh.join("config")).unwrap();
        fs::copy(
            snapshot.join("config/config.toml"),
            fresh.join("config/config.toml"),
        )
        .unwrap();
        assert!(crate::format::validate(&fresh).is_err());
        fs::write(fresh.join("config/config.toml"), "changed").unwrap();
        assert!(profile::restore(&snapshot, &fresh).is_err());
        assert!(!fresh.join("config.toml").exists());
        fs::write(fresh.join("config/config.toml"), "model").unwrap();
        profile::restore(&snapshot, &fresh).unwrap();
        assert!(!fresh.join("config/config.toml").exists());
        assert_eq!(fs::read(fresh.join("config.toml")).unwrap(), b"model");
        crate::format::validate(&fresh).unwrap();
        assert_eq!(fs::read(fresh.join("data/office/a")).unwrap(), b"document");
        assert!(profile::restore(&snapshot, &fresh).is_err());
        assert_eq!(
            fs::read(old.join("desktop.ticket")).unwrap(),
            b"must not move"
        );
    }
}
