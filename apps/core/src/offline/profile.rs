//! Offline profile snapshots never include endpoint secrets, logs, executable
//! caches or the installer's locks. No live directory is overwritten.
use super::*;
use crate::format;
use husk_ipc::protocol::FORMAT;
use serde_json::{json, Value};

const PARTS: [&str; 3] = ["config", "data", "native"];
pub(super) struct Source {
    data: PathBuf,
    config: PathBuf,
    native: PathBuf,
    legacy: bool,
    shared: Option<PathBuf>,
}
impl Source {
    pub(super) fn managed(dir: &Path) -> Self {
        Self {
            data: dir.join("data"),
            config: dir.join("config"),
            native: dir.join("native"),
            legacy: false,
            shared: None,
        }
    }
    pub(super) fn live(dir: &Path) -> Self {
        Self {
            shared: Some(dir.to_owned()),
            ..Self::managed(dir)
        }
    }
    pub(super) fn legacy(data: &Path, config: &Path) -> Result<Self> {
        ensure!(
            !data.is_symlink() && !config.is_symlink(),
            "Redirected legacy profile"
        );
        let data = data.canonicalize()?;
        let config = config.canonicalize()?;
        ensure!(data.is_dir() && config.is_dir(), "Missing legacy directory");
        Ok(Self {
            data,
            config: config.clone(),
            native: config,
            legacy: true,
            shared: None,
        })
    }
    pub(super) fn detected(data: &Path, config: &Path) -> Result<Self> {
        let resolve = |path: &Path| -> Result<PathBuf> {
            ensure!(
                path.is_absolute() && !path.is_symlink(),
                "Invalid legacy location"
            );
            if !path.try_exists()? {
                return Ok(path.to_path_buf());
            }
            #[cfg(windows)]
            husk_ipc::windows::check_path(path)?;
            ensure!(path.is_dir(), "Invalid legacy directory");
            Ok(path.canonicalize()?)
        };
        let data = resolve(data)?;
        let config = resolve(config)?;
        Ok(Self {
            data,
            config: config.clone(),
            native: config,
            legacy: true,
            shared: None,
        })
    }
    pub(super) fn is_empty(&self) -> Result<bool> {
        Ok(self.inventory_allow_empty(None)?.is_empty())
    }
    fn inventory(&self, dest: Option<&Path>) -> Result<Inventory> {
        let files = self.inventory_allow_empty(dest)?;
        ensure!(!files.is_empty(), "No profile files found");
        Ok(files)
    }
    fn inventory_allow_empty(&self, dest: Option<&Path>) -> Result<Inventory> {
        let mut paths = Vec::new();
        if let Some(home) = &self.shared {
            for name in crate::home::MODELS {
                let file = home.join(name);
                if file.try_exists()? || file.is_symlink() {
                    paths.push((file, Path::new("config").join(name)));
                }
            }
        }
        for (part, dir) in [
            ("data", &self.data),
            ("config", &self.config),
            ("native", &self.native),
        ] {
            if let Some(stage) = dest {
                managed::private_dir(&stage.join(part))?;
            }
            if !dir.try_exists()? && !dir.is_symlink() {
                continue;
            }
            #[cfg(windows)]
            husk_ipc::windows::check_path(dir)?;
            ensure!(
                dir.symlink_metadata()?.is_dir(),
                "Redirected storage directory"
            );
            for item in fs::read_dir(dir)? {
                let item = item?;
                let name = item.file_name();
                let name = name.to_str().context("Non-UTF-8 filename")?;
                if self.shared.is_some() && part == "config" && crate::home::MODELS.contains(&name)
                {
                    continue;
                }
                if matches!(
                    name,
                    "desktop.ticket"
                        | "editor.ticket"
                        | "retired.json"
                        | "logs"
                        | "code-mode-worker"
                        | "code-mode"
                        | "device-observations"
                        | "startup.lock"
                        | "maintenance.lock"
                        | "owner.lock"
                        | ".core-owner"
                        | "updates"
                        | "cache"
                ) {
                    continue;
                }
                if self.legacy {
                    let native = managed::LEGACY_NATIVE.contains(&name);
                    if (part == "native") != native {
                        continue;
                    }
                    if self.data == self.config && !native {
                        let is_config = managed::LEGACY_CONFIG.contains(&name);
                        if (part == "config") != is_config {
                            continue;
                        }
                    }
                }
                paths.push((item.path(), Path::new(part).join(name)));
            }
        }
        if paths.is_empty() {
            return Ok(Inventory::new());
        }
        copy_files(paths, dest)
    }
}
fn manifest(root: &Path) -> Result<Value> {
    let file = root.join("snapshot.json");
    format::read_json(&file, 64 * 1024 * 1024).context("Invalid snapshot manifest")
}
pub(super) fn legacy_snapshot(path: &Path) -> Result<bool> {
    Ok(manifest(path)?["format"] == 1)
}
fn private_stage(parent: &Path, prefix: &str) -> Result<tempfile::TempDir> {
    let mut builder = tempfile::Builder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(fs::Permissions::from_mode(0o700));
    }
    let stage = builder.prefix(prefix).tempdir_in(parent)?;
    managed::private_dir(stage.path())?;
    Ok(stage)
}

pub(super) fn backup(source: Source, path: &Path) -> Result<()> {
    ensure!(backup_if_present(&source, path)?, "No profile files found");
    Ok(())
}

pub(super) fn backup_if_present(source: &Source, path: &Path) -> Result<bool> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
        .canonicalize()?;
    let out = parent.join(path.file_name().context("Missing snapshot name")?);
    ensure!(
        !out.try_exists()? && !out.is_symlink(),
        "Snapshot already exists"
    );
    for root in [&source.config, &source.data, &source.native] {
        ensure!(
            !out.starts_with(root) && !root.starts_with(&out),
            "Snapshot path overlaps the profile"
        );
    }
    let stage = private_stage(&parent, ".husk-snapshot-")?;
    let _reader = check_memory(&source.data, stage.path())?;
    let files = source.inventory_allow_empty(Some(stage.path()))?;
    ensure!(
        files == source.inventory_allow_empty(None)?,
        "Source changed during copy"
    );
    if files.is_empty() {
        return Ok(false);
    }
    ensure!(
        files == Source::managed(stage.path()).inventory(None)?,
        "Snapshot verification failed"
    );
    check_memory(&stage.path().join("data"), stage.path())?;
    let mut file = fs::File::create_new(stage.path().join("snapshot.json"))?;
    serde_json::to_writer(
        &mut file,
        &json!({"format":2,"storage":FORMAT,"files":files}),
    )?;
    file.sync_all()?;
    drop(file);
    for part in PARTS {
        format::sync(&stage.path().join(part))?;
    }
    format::sync(stage.path())?;
    ensure!(!out.try_exists()?, "Destination changed during copy");
    fs::rename(stage.path(), &out)?;
    format::sync(&parent)?;
    eprintln!(
        "Verified {} profile files in {}",
        files.len(),
        out.display()
    );
    Ok(true)
}
pub(super) fn restore(snapshot: &Path, dir: &Path) -> Result<()> {
    restore_checked(snapshot, dir, None)
}
pub(super) fn restore_legacy(snapshot: &Path, dir: &Path, original: &Source) -> Result<()> {
    restore_checked(snapshot, dir, Some(original))
}
fn restore_checked(snapshot: &Path, dir: &Path, original: Option<&Source>) -> Result<()> {
    ensure!(!snapshot.is_symlink(), "Redirected snapshot");
    #[cfg(windows)]
    husk_ipc::windows::check_path(snapshot)?;
    let source = snapshot.canonicalize()?;
    if let Some(original) = original {
        ensure!(
            source
                == dir.join(if original.legacy {
                    "legacy-snapshot"
                } else {
                    "home-snapshot"
                }),
            "Invalid migration snapshot"
        );
        managed::check_dir(&source)?;
    } else {
        ensure!(
            !dir.starts_with(&source) && !source.starts_with(dir),
            "Snapshot overlaps profile"
        );
    }
    let expected = manifest(&source)?;
    ensure!(
        expected["format"] == 2 && expected["storage"] == FORMAT,
        "Unsupported snapshot format"
    );
    let pending = dir.join("restore.pending");
    let resume = pending.try_exists()?;
    ensure!(!pending.is_symlink(), "Redirected restore marker");
    if resume {
        ensure!(
            format::read_json::<Value>(&pending, 64 * 1024 * 1024)? == expected,
            "Different snapshot was being restored"
        );
    } else {
        format::validate(dir)?;
        for part in PARTS {
            let path = dir.join(part);
            ensure!(
                !path.try_exists()? && !path.is_symlink(),
                "Restore only into a fresh profile"
            );
        }
    }
    // Retain the read lock through publication to exclude an old database
    // writer. A partial restore always resumes from the committed inventory.
    let migrating = original.is_some();
    let original = original.filter(|_| !resume);
    let input = Source::managed(&source);
    let stage = private_stage(dir, ".restore-")?;
    let _source_reader = original
        .map(|old| check_memory(&old.data, stage.path()))
        .transpose()?;
    let _reader = check_memory(&input.data, stage.path())?;
    let files = input.inventory(Some(stage.path()))?;
    ensure!(
        expected["files"] == serde_json::to_value(&files)?
            && files == input.inventory(None)?
            && files == Source::managed(stage.path()).inventory(None)?,
        "Snapshot integrity check failed"
    );
    check_memory(&stage.path().join("data"), stage.path())?;
    if let Some(old) = original {
        ensure!(files==old.inventory(None)?,"Migration source changed. Preserve the previous migration snapshot in a different folder and repeat the migration.");
    }
    if !resume {
        let mut marker = tempfile::NamedTempFile::new_in(dir)?;
        serde_json::to_writer(marker.as_file_mut(), &expected)?;
        marker.as_file().sync_all()?;
        marker.persist_noclobber(&pending)?;
        format::sync(dir)?;
    }
    // Publish the selected model file at the root of the managed home. Extract
    // only verified staged files, never move files out of the source.
    let models = stage.path().join("models");
    managed::private_dir(&models)?;
    let mut installed = files.clone();
    for name in crate::home::MODELS {
        let key = format!("config/{name}");
        if installed.remove(&key).is_some() {
            fs::rename(stage.path().join(&key), models.join(name))?;
        }
    }
    // If power is lost after any one rename the marker fences startup. A
    // retry with this exact inventory installs only the remaining pieces.
    for part in PARTS {
        let target = dir.join(part);
        ensure!(!target.is_symlink(), "Redirected restore target");
        if !target.try_exists()? {
            format::sync(&stage.path().join(part))?;
            fs::rename(stage.path().join(part), target)?;
            format::sync(dir)?;
        } else {
            ensure!(resume, "Destination changed during restore");
            managed::check_dir(&target)?;
        }
    }
    let mut actual = Source::managed(dir).inventory_allow_empty(None)?;
    // Older versions could be interrupted after installing a profile-local
    // model file. Only retire exact snapshot copies after shared publication.
    let mut duplicates = Vec::new();
    if resume {
        for name in crate::home::MODELS {
            let key = format!("config/{name}");
            if let Some(digest) = actual.remove(&key) {
                ensure!(files.get(&key) == Some(&digest), "Restored model mismatch");
                duplicates.push(dir.join(key));
            }
        }
    }
    ensure!(installed == actual, "Restored state mismatch");
    check_memory(&dir.join("data"), stage.path())?;
    crate::home::adopt(dir, &models, migrating)?;
    for path in duplicates {
        fs::remove_file(path)?;
        format::sync(&dir.join("config"))?;
    }
    format::initialize(dir)?;
    fs::remove_file(pending)?;
    format::sync(dir)?;
    eprintln!("Restored {} verified profile files", files.len());
    Ok(())
}
