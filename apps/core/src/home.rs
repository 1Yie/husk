//! The managed home owns the model configuration. Explicit ACP profiles
//! retain their separate configuration paths.
use anyhow::{ensure, Context, Result};
use husk_ipc::{locks, managed};
use std::{fs, path::Path};

pub const MODELS: [&str; 2] = ["config.toml", "config.json"];

fn model_file(dir: &Path, name: &str) -> Result<Option<fs::File>> {
    let path = dir.join(name);
    if !path.try_exists()? && !path.is_symlink() {
        return Ok(None);
    }
    ensure!(
        dir.symlink_metadata()?.is_dir(),
        "Redirected model directory"
    );
    let file = husk_private_fs::read_file(&path).context("Invalid model configuration file")?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let meta = file.metadata()?;
        // SAFETY: geteuid has no preconditions.
        ensure!(
            meta.uid() == unsafe { libc::geteuid() } && meta.mode() & 0o022 == 0,
            "Model configuration must be owned by this user and not writable by others"
        );
    }
    Ok(Some(file))
}

pub fn check_models(home: &Path) -> Result<bool> {
    let mut found = false;
    for name in MODELS {
        found |= model_file(home, name)?.is_some();
    }
    Ok(found)
}

/// Called only with the shared configuration lock held. A user's existing
/// file wins even over an explicitly restored snapshot. Never write through
/// a symlink and never replace a file that appeared after the initial check.
fn import(home: &Path, from: &Path) -> Result<bool> {
    for name in MODELS {
        let Some(mut file) = model_file(from, name)? else {
            continue;
        };
        let mut copy = tempfile::NamedTempFile::new_in(home)?;
        std::io::copy(&mut file, copy.as_file_mut())?;
        copy.as_file().sync_all()?;
        #[cfg(windows)]
        husk_ipc::windows::protect_new(copy.path())?;
        copy.persist_noclobber(home.join(name))?;
        crate::format::sync(home)?;
        return Ok(true);
    }
    Ok(false)
}

/// An older managed install may have no provider even though a previous
/// embedded installation had one. Never overwrite an existing home file.
fn previous(home: &Path) -> Result<()> {
    if let Some(base) = dirs::config_dir() {
        for name in managed::legacy_names() {
            if import(home, &base.join(name))? {
                break;
            }
        }
    }
    Ok(())
}

/// `models` is a verified, private staging directory. Restoring a backup
/// never consults unrelated installations.
pub fn adopt(home: &Path, models: &Path, migrating: bool) -> Result<()> {
    let _guard = locks::model_lock(home)?;
    if !check_models(home)? && !import(home, models)? && migrating {
        previous(home)?;
    }
    Ok(())
}

pub fn initialize_models(dir: &Path) -> Result<()> {
    if dir.join("format.json").try_exists()? {
        check_models(dir)?;
        return Ok(());
    }
    adopt(dir, &dir.join("config"), false)
}
