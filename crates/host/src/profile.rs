//! Model configuration is bound only by the owner of a managed profile.
use std::{io, path::Path, sync::OnceLock};

pub(crate) use husk_private_fs::profile::{headless, CORE_ID};
pub use husk_private_fs::profile::{install_client, install_core, workspace_dir_name};

static SHARED_MODELS: OnceLock<(std::path::PathBuf, std::path::PathBuf)> = OnceLock::new();

/// Bind only the authenticated managed Core. Explicit ACP configurations,
/// embedded hosts and the wire test harness keep their own model files.
pub fn install_shared_models(profile: &Path) -> io::Result<()> {
    let home = husk_private_fs::home_root().map_err(io::Error::other)?;
    husk_private_fs::check_dir(&home).map_err(io::Error::other)?;
    if !headless() || profile != home.canonicalize()? {
        return Err(io::Error::other("Invalid managed model root"));
    }
    SHARED_MODELS
        .set((profile.join("config"), profile.to_owned()))
        .map_err(|_| io::Error::other("Cannot switch model roots"))
}

/// Plugins, rules and editor grants continue to use the config subdirectory.
pub fn model_dir(config: &Path) -> &Path {
    match SHARED_MODELS.get() {
        Some((profile, shared)) if profile == config => shared,
        _ => config,
    }
}
