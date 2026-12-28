//! Per-user service discovery. The directory lock is authoritative, not a
//! ticket, PID or socket. Only the owner publishes and retires credentials.
use super::*;
use crate::locks::{lock_file, locked, owner_file};
use anyhow::Context;
#[cfg(unix)]
use std::os::unix::process::CommandExt;
use std::{
    process::{Command, Stdio},
    time::Instant,
};

/// Protocol identity. Both desktop builds and ACP discover the same owner.
pub fn name() -> &'static str {
    husk_private_fs::profile::CORE_ID
}
pub use husk_private_fs::{check_dir, home_root, prepare_home, private_dir, read_file};

pub fn storage() -> Result<PathBuf> {
    ensure!(
        std::env::var_os("AGENT_SESSION_DB").is_none(),
        "Unset AGENT_SESSION_DB for managed cores"
    );
    prepare_home()
}

/// Read-only consumers must never initialize the home as a side effect.
fn existing_profile() -> Result<PathBuf> {
    let dir = home_root()?;
    check_dir(&dir)?;
    check_dir(&dir.join("config"))?;
    Ok(dir.canonicalize()?)
}

/// A workspace may contain the profile or be inside it. Validate the
/// directory and its project-local state independently of profile discovery.
pub fn workspace(path: &Path) -> Result<PathBuf> {
    let root = path.canonicalize()?;
    ensure!(
        root.is_dir() && root.parent().is_some() && root.to_str().is_some(),
        "请选择有效的工作区文件夹。"
    );
    let local = root.join(husk_private_fs::profile::workspace_dir_name());
    ensure!(!local.is_symlink(), "工作区数据目录不能是符号链接。");
    #[cfg(windows)]
    if local.try_exists()? {
        windows::check_path(&local)?;
    }
    Ok(root)
}

/// Resolve without creating the home or changing permissions.
pub fn stable_storage() -> Result<PathBuf> {
    ensure!(
        std::env::var_os("AGENT_SESSION_DB").is_none(),
        "Unset AGENT_SESSION_DB for managed cores"
    );
    existing_profile().context("Start Husk Core first")
}

/// Compatibility flag for attach-only clients. Never launch or migrate.
pub fn connect_stable(root: &Path, role: &str) -> Result<LocalStream> {
    ensure!(matches!(role, "editor" | "desktop"), "Unknown client role");
    let dir = stable_storage()?;
    let ticket = read_ticket(&dir.join("config").join(format!("{role}.ticket")))?;
    ensure!(
        ticket.profile.as_deref() == Some(name()),
        "Expected the managed core"
    );
    handshake(ticket, role, Some(&workspace(root)?))
}

pub fn open(root: &Path, role: &str) -> Result<LocalStream> {
    ensure!(matches!(role, "editor" | "desktop"), "Unknown client role");
    open_profile(Some(root), role, None, None)
}

pub(super) fn open_window(stable: bool) -> Result<LocalStream> {
    if stable {
        return window_ticket(None, true);
    }
    open_profile(None, "window", None, None)
}

pub fn open_editor(
    root: &Path,
    config: Option<&Path>,
    grants: Option<&Path>,
) -> Result<LocalStream> {
    let config = config.map(Path::canonicalize).transpose()?;
    let grants = grants.map(Path::canonicalize).transpose()?;
    if let Some(file) = grants.as_ref() {
        ensure!(
            file.is_file() && !file.starts_with(root),
            "Keep editor grants outside the workspace"
        );
    }
    open_profile(Some(root), "editor", config.as_deref(), grants.as_deref())
}

/// Explicit ACP profiles retain their existing config.toml / data layout.
/// Keep discovery credentials in a separate private directory even if the
/// supplied folder was created with the user's default umask.
pub fn custom_profile(config: &Path) -> Result<PathBuf> {
    ensure!(
        config.is_absolute() && config.is_dir() && !config.is_symlink(),
        "Invalid editor profile"
    );
    let config = config.canonicalize()?;
    for base in husk_private_fs::application_roots() {
        ensure!(
            !config.starts_with(&base) && !base.starts_with(&config),
            "Use the managed profile for Husk data"
        );
    }
    let dir = config.join(".core-owner");
    private_dir(&dir)?;
    Ok(dir)
}

fn startup_lock(dir: &Path, deadline: Instant) -> Result<fs::File> {
    let guard = lock_file(dir, "startup.lock")?;
    loop {
        match fs2::FileExt::try_lock_exclusive(&guard) {
            Ok(()) => return Ok(guard),
            Err(e) if locked(&e) && Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(60))
            }
            Err(e) => return Err(e).context("另一个客户端正在准备资料，请稍后再试"),
        }
    }
}

fn open_profile(
    root: Option<&Path>,
    role: &str,
    config: Option<&Path>,
    grants: Option<&Path>,
) -> Result<LocalStream> {
    let (dir, profile) = match config {
        Some(cfg) => (custom_profile(cfg)?, "custom"),
        None => (storage()?, name()),
    };
    let root = root.map(workspace).transpose()?;
    if config.is_none() && role == "editor" {
        prepare_migration(&dir)?;
    }
    let ticket_role = if role == "window" { "desktop" } else { role };
    let path = dir.join("config").join(format!("{ticket_role}.ticket"));
    let connect = || -> Result<LocalStream> {
        let ticket = read_ticket(&path)?;
        ensure!(
            ticket.profile.as_deref() == Some(profile),
            "Unexpected core profile"
        );
        if role == "editor" && grants.is_some() {
            ensure!(
                ticket.grants.as_deref() == grants,
                "Running core has different editor grants. Drain it before changing grants"
            );
        }
        handshake_with_grants(ticket, role, root.as_deref(), grants)
    };
    if let Ok(stream) = connect() {
        return Ok(stream);
    }
    // Serialize concurrent cold starts while the winner initializes storage.
    let deadline = Instant::now() + Duration::from_secs(15);
    let _guard = startup_lock(&dir, deadline)?;
    if let Ok(stream) = connect() {
        return Ok(stream);
    }
    let owner = owner_file(&dir)?;
    let (tx, exited) = std::sync::mpsc::channel();
    // A retiring owner removes its tickets before redb closes. Wait for
    // either a replacement ticket or the lock, under the startup guard.
    loop {
        match fs2::FileExt::try_lock_exclusive(&owner) {
            Ok(()) => break,
            Err(e) if locked(&e) => {
                if path.exists() {
                    return connect()
                        .context("Running core rejected connection; check version and workspace");
                }
                ensure!(Instant::now() < deadline, "Core profile is still busy");
                std::thread::sleep(Duration::from_millis(60));
            }
            Err(e) => return Err(e.into()),
        }
    }
    drop(owner);
    let mut command = core_command(root.as_deref())?;
    if let Some(config) = config {
        command.arg("--config-dir").arg(config);
    } else {
        command.arg("--managed");
    }
    if let Some(file) = grants {
        command
            .arg("--editor-grants")
            .arg(file)
            .arg(root.as_ref().context("Missing grant workspace")?);
    }
    let mut child = command
        .current_dir(&dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()?;
    std::thread::spawn(move || {
        let mut stderr = child.stderr.take().unwrap();
        let mut detail = Vec::new();
        let _ = stderr.by_ref().take(4096).read_to_end(&mut detail);
        let _ = std::io::copy(&mut stderr, &mut std::io::sink());
        let _ = tx.send((child.wait(), detail));
    });
    loop {
        std::thread::sleep(Duration::from_millis(80));
        if let Ok((status, detail)) = exited.try_recv() {
            anyhow::bail!(
                "Core exited during startup ({}): {}",
                status?,
                String::from_utf8_lossy(&detail).trim()
            );
        }
        if Instant::now() >= deadline {
            return connect().context("Core startup failed");
        }
        if let Ok(stream) = connect() {
            return Ok(stream);
        }
    }
}

/// A command may only reach its existing owner. It must never launch a new
/// generation and accidentally apply stale UI state after a connection loss.
pub(super) fn window_ticket(generation: Option<&str>, _stable: bool) -> Result<LocalStream> {
    let expected = name();
    let dir = existing_profile()?;
    let ticket = read_ticket(&dir.join("config/desktop.ticket"))?;
    ensure!(
        ticket.profile.as_deref() == Some(expected)
            && generation.is_none_or(|g| g == ticket.generation),
        "Core changed. Refresh before issuing another command."
    );
    handshake(ticket, "window", None)
}

fn core_command(root: Option<&Path>) -> Result<Command> {
    let binary = std::env::current_exe()?
        .with_file_name(format!("husk-core{}", std::env::consts::EXE_SUFFIX));
    let m = binary
        .symlink_metadata()
        .context("Install husk-core beside the client")?;
    #[cfg(windows)]
    {
        windows::check_path(&binary)?;
        ensure!(m.is_file(), "Missing core executable");
    }
    #[cfg(unix)]
    // SAFETY: geteuid has no preconditions.
    ensure!(
        m.is_file()
            && (m.uid() == 0 || m.uid() == unsafe { libc::geteuid() })
            && m.mode() & 0o022 == 0,
        "Untrusted core executable"
    );
    ensure!(
        root.is_none_or(|r| !binary.starts_with(r)) || cfg!(debug_assertions),
        "Core executable inside workspace"
    );
    let mut command = Command::new(binary);
    #[cfg(unix)]
    command.process_group(0);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    Ok(command)
}

/// Shared with the snapshot classifier so discovery cannot skip config-only users.
pub const LEGACY_CONFIG: &[&str] = &[
    "config.toml",
    "config.json",
    "AGENTS.md",
    "mcp",
    "plugins",
    "agents",
    "skills",
    "plugin-state.json",
    "plugin-trust.json",
    "editor-mcp.json",
    "rules",
    "commands",
    "prompts",
];
pub const LEGACY_NATIVE: &[&str] = &["browser.json", "computer.json", "settings.toml"];
const LEGACY_DATA: &[&str] = &[
    "memory.db",
    "conversations",
    "sessions.db",
    "office",
    "sessions",
    "recent_workspaces.json",
    "default_preferences.json",
    "appearance.json",
];
pub fn legacy_names() -> &'static [&'static str] {
    &["husk", "husk-dev", "agent-rs"]
}

pub const PREVIOUS_CORES: &[&str] = &["husk-core", "husk-core-dev"];

/// Both builds use the same discovery order. A model file, project-specific
/// state and lock files alone do not mean the home has been initialized.
pub fn previous_cores(dir: &Path) -> Result<Vec<PathBuf>> {
    let resuming = dir.join("home-snapshot").try_exists()?;
    if dir.join("format.json").try_exists()? && !dir.join("restore.pending").try_exists()? {
        return Ok(Vec::new());
    }
    if !resuming {
        for child in [
            "restore.pending",
            "legacy-snapshot",
            "config",
            "data",
            "native",
        ] {
            if dir.join(child).try_exists()? {
                return Ok(Vec::new());
            }
        }
    }
    let base = dirs::data_dir().context("Missing old data directory")?;
    let mut candidates = Vec::new();
    for name in PREVIOUS_CORES {
        let previous = base.join(name);
        if !previous.try_exists()? && !previous.is_symlink() {
            continue;
        }
        check_dir(&previous)?;
        if previous.canonicalize()? == dir {
            continue;
        }
        for part in ["format.json", "restore.pending", "data", "config", "native"] {
            if previous.join(part).try_exists()? {
                candidates.push(previous);
                break;
            }
        }
    }
    if resuming && candidates.is_empty() {
        candidates.push(base.join(PREVIOUS_CORES[0]));
    }
    Ok(candidates)
}

/// Both entry points use the same discovery order. The desktop calls this
/// before it creates logs. The default editor calls it before cold start.
pub fn prepare_migration(dir: &Path) -> Result<()> {
    relocate_previous(dir)?;
    import_legacy(dir)
}

/// Restore native preferences before Tauri opens its log or settings file.
/// The signed Core helper alone reads the previous profile's storage.
fn relocate_previous(dir: &Path) -> Result<()> {
    if previous_cores(dir)?.is_empty() {
        return Ok(());
    }
    let _startup = startup_lock(dir, Instant::now() + Duration::from_secs(15))?;
    if previous_cores(dir)?.is_empty() {
        return Ok(());
    }
    let output = core_command(None)?
        .current_dir(dir)
        .arg("--migrate-home")
        .stdin(Stdio::null())
        .output()?;
    ensure!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr).trim()
    );
    Ok(())
}

/// Only locate folders. The desktop never opens either database.
pub fn legacy_sources(dir: &Path) -> Result<Option<(PathBuf, PathBuf)>> {
    Ok(legacy_candidates(dir, 1)?.into_iter().next())
}

fn legacy_candidates(dir: &Path, limit: usize) -> Result<Vec<(PathBuf, PathBuf)>> {
    let mut candidates = Vec::new();
    if dir.join("format.json").try_exists()? && !dir.join("restore.pending").try_exists()? {
        return Ok(candidates);
    }
    if !dir.join("legacy-snapshot").try_exists()?
        && (dir.join("data").try_exists()? || dir.join("config").try_exists()?)
    {
        return Ok(candidates);
    }
    let mut first = None;
    for name in legacy_names() {
        let data = dirs::data_dir()
            .context("Missing user data directory")?
            .join(name);
        let config = dirs::config_dir()
            .context("Missing user config directory")?
            .join(name);
        first.get_or_insert_with(|| (data.clone(), config.clone()));
        let mut existing = false;
        for path in LEGACY_DATA.iter().map(|key| data.join(key)).chain(
            LEGACY_CONFIG
                .iter()
                .chain(LEGACY_NATIVE)
                .map(|key| config.join(key)),
        ) {
            existing |= path.try_exists()?;
        }
        if existing {
            candidates.push((data, config));
            if candidates.len() == limit {
                break;
            }
        }
    }
    if candidates.is_empty() && dir.join("legacy-snapshot").try_exists()? {
        candidates.extend(first);
    }
    Ok(candidates)
}

/// Use the same deterministic source as the migration helper. Preserve the
/// original data and recheck source identity before taking a snapshot.
fn import_legacy(dir: &Path) -> Result<()> {
    let candidates = legacy_candidates(dir, 2)?;
    let Some((data, config)) = candidates.first() else {
        return Ok(());
    };
    let _lock = startup_lock(dir, Instant::now() + Duration::from_secs(15))?;
    if dir.join("format.json").try_exists()? && !dir.join("restore.pending").try_exists()? {
        return Ok(());
    }
    ensure!(
        legacy_candidates(dir, 2)? == candidates,
        "Migration source changed"
    );
    for path in [data, config] {
        if !path.try_exists()? && !path.is_symlink() {
            continue;
        }
        let meta = path.symlink_metadata()?;
        ensure!(meta.is_dir(), "Invalid legacy directory");
        #[cfg(unix)]
        // SAFETY: geteuid takes no arguments.
        ensure!(
            meta.uid() == unsafe { libc::geteuid() } && meta.mode() & 0o022 == 0,
            "Unsafe legacy directory"
        );
        #[cfg(windows)]
        windows::check_path(path)?;
    }
    let output = core_command(None)?
        .current_dir(dir)
        .arg("--migrate-legacy")
        .stdin(Stdio::null())
        .output()?;
    ensure!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr).trim()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn legacy_source_order_is_stable_for_all_clients() {
        assert_eq!(super::legacy_names(), &["husk", "husk-dev", "agent-rs"]);
    }
}
