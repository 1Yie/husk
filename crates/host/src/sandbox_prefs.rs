//! `sandbox_prefs` — process-wide sandbox overrides from the settings UI.
//!
//! Deliberately a process global: the settings page and the CLI flags change
//! the limits for every live session at once, so one process has exactly one
//! source. A host that needs per-session limits builds its sandbox with
//! [`SwitchableSandbox::with_limits`] instead of [`SwitchableSandbox::new`] —
//! that seam is the injection point, and the one place to widen if two
//! products ever share a process.
//!
//! Process tools (`bash`, `test_runner`) fold these into the per-run
//! `SandboxConfig` AFTER the audit plan fills its defaults — `None` fields
//! leave the plan's values untouched.

use std::path::PathBuf;
use std::sync::RwLock;

use agent_sandbox::SandboxConfig;

// The override type and its folding rules live in `agent-sandbox`; re-exported
// so existing `sandbox_prefs::SandboxLimits` paths keep working.
pub use agent_sandbox::{apply_limits, network_from_label, SandboxLimits};

static LIMITS: RwLock<SandboxLimits> = RwLock::new(SandboxLimits {
    enabled: None,
    network: None,
    max_memory_mb: None,
    max_processes: None,
    allowed_domains: Vec::new(),
    denied_domains: Vec::new(),
    extra_ro_mounts: Vec::new(),
    extra_rw_mounts: Vec::new(),
});

/// Sessions and settings must describe the same installed backend.
pub fn detected() -> std::sync::Arc<dyn agent_sandbox::SandboxBackend> {
    use std::sync::{Arc, OnceLock};
    static BACKEND: OnceLock<Arc<dyn agent_sandbox::SandboxBackend>> = OnceLock::new();
    BACKEND
        .get_or_init(|| Arc::from(agent_sandbox::detect_backend().0))
        .clone()
}

/// Current overrides — a poisoned read yields defaults rather than
/// panicking inside a tool call.
pub fn current() -> SandboxLimits {
    LIMITS.read().map(|l| l.clone()).unwrap_or_default()
}

/// Replace the overrides — seeded from persisted prefs at kernel boot and
/// updated by `set_default_prefs`.
pub fn set(limits: SandboxLimits) {
    if let Ok(mut w) = LIMITS.write() {
        *w = limits;
    }
}

/// Fold the overrides into a per-run `SandboxConfig` after the audit plan
/// filled its defaults.
pub fn apply_to(cfg: &mut SandboxConfig) {
    apply_limits(cfg, &current());
}
/// Install both halves of the live product sandbox policy. Installing only
/// SwitchableSandbox would honor the master switch but silently lose the
/// network/resource/mount preferences used by shell config derivation.
pub fn install<C: agent_capabilities::SandboxCtx>(
    ctx: &mut C,
    real: std::sync::Arc<dyn agent_sandbox::SandboxBackend>,
    paths: &agent_paths::AppPaths,
) {
    ctx.install_sandbox_limits_provider(current);
    ctx.install_sandbox(std::sync::Arc::new(
        SwitchableSandbox::new(real).with_private_roots(protected_paths(paths)),
    ));
}

/// Current and historical product configuration paths. The sandbox library
/// keeps generic secret defaults; the host supplies its own private state.
pub fn protected_paths(paths: &agent_paths::AppPaths) -> Vec<PathBuf> {
    let mut denied = husk_private_fs::application_roots();
    if !paths.config_dir.as_os_str().is_empty() && !denied.contains(&paths.config_dir) {
        denied.push(paths.config_dir.clone());
    }
    denied
}

/// The host's sandbox, honouring the live master switch.
///
/// The switch can flip mid-session (the settings page), so the choice is made
/// per call, not once at spawn: `enabled` reads the current overrides and
/// forwards to the real backend, or to `none` when isolation is off. `id` and
/// `tier` follow the same choice, so the UI never names a backend that is not
/// the one actually running the command.
pub struct SwitchableSandbox {
    real: std::sync::Arc<dyn agent_sandbox::SandboxBackend>,
    limits: std::sync::Arc<dyn Fn() -> SandboxLimits + Send + Sync>,
    private_roots: Vec<PathBuf>,
}

impl SwitchableSandbox {
    /// Reads the process-wide overrides on every call (product path).
    pub fn new(real: std::sync::Arc<dyn agent_sandbox::SandboxBackend>) -> Self {
        Self::with_limits(real, current)
    }

    /// Reads the switch from `limits` on every call — lets a host or test
    /// supply its own source instead of the process-global overrides.
    pub fn with_limits(
        real: std::sync::Arc<dyn agent_sandbox::SandboxBackend>,
        limits: impl Fn() -> SandboxLimits + Send + Sync + 'static,
    ) -> Self {
        Self {
            real,
            limits: std::sync::Arc::new(limits),
            private_roots: Vec::new(),
        }
    }

    /// Hide host state from ambient reads. Shell grants can select a workspace
    /// or mount inside it. Leased execution keeps the stricter isolation below.
    pub fn with_private_roots(mut self, paths: Vec<PathBuf>) -> Self {
        self.private_roots = paths;
        self
    }

    fn command_config(&self, cfg: &SandboxConfig) -> SandboxConfig {
        let mut cfg = cfg.clone();
        cfg.private_roots.extend(self.private_roots.iter().cloned());
        cfg
    }

    fn checked_backend(
        &self,
        cfg: &SandboxConfig,
    ) -> anyhow::Result<&dyn agent_sandbox::SandboxBackend> {
        let limits = (self.limits)();
        if !limits.enabled() {
            return Ok(&agent_sandbox::NoneBackend);
        }
        let backend = &*self.real;
        let caps = backend.capabilities();
        anyhow::ensure!(
            caps.filesystem && caps.network,
            "已启用沙盒，但 {} 无法同时隔离文件与网络，已拒绝执行",
            backend.id()
        );
        anyhow::ensure!(
            backend.supports_command_limits() || (cfg.max_memory_mb == 0 && cfg.max_processes == 0),
            "{} 不支持普通命令的资源上限，请在沙盒设置中恢复默认值",
            backend.id()
        );
        Ok(backend)
    }

    fn active(&self) -> &dyn agent_sandbox::SandboxBackend {
        static NONE: agent_sandbox::NoneBackend = agent_sandbox::NoneBackend;
        if (self.limits)().enabled() {
            &*self.real
        } else {
            &NONE
        }
    }
}

#[async_trait::async_trait]
impl agent_sandbox::SandboxBackend for SwitchableSandbox {
    fn id(&self) -> &'static str {
        self.active().id()
    }

    fn tier(&self) -> agent_sandbox::SandboxTier {
        self.active().tier()
    }
    fn capabilities(&self) -> agent_sandbox::SandboxCapabilities {
        self.active().capabilities()
    }

    fn supports_command_limits(&self) -> bool {
        self.active().supports_command_limits()
    }

    fn validate_config(&self, cfg: &SandboxConfig) -> anyhow::Result<()> {
        self.checked_backend(cfg)?.validate_config(cfg)
    }

    // Private views always require isolation, even when regular shell
    // sandboxing is off. Never fall back to an unleased host process.
    fn spawn_leased(
        &self,
        lease: std::sync::Arc<agent_sandbox::snapshot::SnapshotLease>,
        cfg: &SandboxConfig,
        cmd: &str,
        args: &[&str],
    ) -> anyhow::Result<agent_sandbox::spawn::SandboxedChild> {
        #[cfg(target_os = "macos")]
        let lease = {
            // Only the host's own storage deny precedes the private copies.
            // User policy and every other host deny retain final precedence.
            let (workspace, _) = lease.map_source(&cfg.workspace_dir)?;
            let working = lease.working_root(workspace)?;
            let guard = self.private_roots.iter().find(|path| {
                path.file_name() == Some(".husk".as_ref()) && working.starts_with(path)
            });
            match guard {
                Some(path) => std::sync::Arc::new(lease.for_guarded_launch(path)?),
                None => lease,
            }
        };
        // Private views never grant a direct mount of the user's source tree.
        let mut cfg = cfg.clone();
        cfg.deny_read.append(&mut cfg.private_roots);
        cfg.deny_read.extend(self.private_roots.iter().cloned());
        self.real.spawn_leased(lease, &cfg, cmd, args)
    }

    async fn run_command(
        &self,
        cmd: &str,
        args: &[&str],
        cfg: &SandboxConfig,
    ) -> anyhow::Result<agent_sandbox::CommandOutput> {
        let cfg = self.command_config(cfg);
        let backend = self.checked_backend(&cfg)?;
        backend.validate_config(&cfg)?;
        backend.run_command(cmd, args, &cfg).await
    }

    fn wrap_spawn(
        &self,
        cfg: &SandboxConfig,
        cmd: &str,
        args: &[&str],
    ) -> Option<tokio::process::Command> {
        let cfg = self.command_config(cfg);
        let backend = self.checked_backend(&cfg).ok()?;
        backend.validate_config(&cfg).ok()?;
        backend.wrap_spawn(&cfg, cmd, args)
    }

    fn wrap_spawn_sandboxed(
        &self,
        cfg: &SandboxConfig,
        cmd: &str,
        args: &[&str],
    ) -> anyhow::Result<tokio::process::Command> {
        // Select once: a live switch must not change the backend between
        // checking confinement and constructing the command.
        self.checked_backend(cfg)?
            .wrap_spawn_sandboxed(&self.command_config(cfg), cmd, args)
    }
}

/// Merge only supplied fields. Null clears a numeric override, invalid
/// values must never silently revert a restriction to automatic.
pub fn parse_patch(p: &serde_json::Value) -> Result<Option<SandboxLimits>, String> {
    let mut limits = current();
    let mut touched = false;
    for (key, value) in p.as_object().ok_or("设置必须是对象")? {
        let invalid = || format!("无效的沙盒设置 {key}");
        match key.as_str() {
            "sandbox_enabled" => limits.enabled = Some(value.as_bool().ok_or_else(invalid)?),
            "sandbox_network" => {
                let label = value.as_str().ok_or_else(invalid)?;
                limits.network = match label {
                    "auto" => None,
                    _ => Some(network_from_label(label).ok_or_else(invalid)?),
                };
            }
            "sandbox_max_memory_mb" => {
                limits.max_memory_mb = if value.is_null() {
                    None
                } else {
                    Some(
                        value
                            .as_u64()
                            .filter(|n| *n > 0 && *n <= u64::MAX / 1048576)
                            .ok_or_else(invalid)?,
                    )
                };
            }
            "sandbox_max_processes" => {
                limits.max_processes = if value.is_null() {
                    None
                } else {
                    Some(
                        value
                            .as_u64()
                            .and_then(|n| u32::try_from(n).ok())
                            .filter(|n| *n > 0)
                            .ok_or_else(invalid)?,
                    )
                };
            }
            "sandbox_allowed_domains" | "sandbox_denied_domains" => {
                let domains =
                    serde_json::from_value::<Vec<String>>(value.clone()).map_err(|_| invalid())?;
                if key == "sandbox_allowed_domains" {
                    limits.allowed_domains = domains;
                } else {
                    limits.denied_domains = domains;
                }
            }
            _ => continue,
        }
        touched = true;
    }
    Ok(touched.then_some(limits))
}

/// Restore persisted fields without replacing runtime-only mounts.
pub fn stored_limits(prefs: &crate::prefs::DefaultPreferences) -> SandboxLimits {
    SandboxLimits {
        enabled: prefs.sandbox_enabled,
        network: prefs
            .sandbox_network
            .as_deref()
            .and_then(network_from_label),
        max_memory_mb: prefs.sandbox_max_memory_mb,
        max_processes: prefs.sandbox_max_processes,
        allowed_domains: prefs.sandbox_allowed_domains.clone().unwrap_or_default(),
        denied_domains: prefs.sandbox_denied_domains.clone().unwrap_or_default(),
        ..current()
    }
}

/// Apply the validated subset in the same transaction as the rest of
/// a desktop patch. Preserve runtime mounts and all fields from other windows.
pub fn merge_patch(
    prefs: &mut crate::prefs::DefaultPreferences,
    patch: &serde_json::Value,
    lim: SandboxLimits,
) {
    if patch.get("sandbox_enabled").is_some() {
        prefs.sandbox_enabled = lim.enabled;
    }
    if patch.get("sandbox_network").is_some() {
        prefs.sandbox_network = Some(lim.network_label().into());
    }
    if patch.get("sandbox_max_memory_mb").is_some() {
        prefs.sandbox_max_memory_mb = lim.max_memory_mb;
    }
    if patch.get("sandbox_max_processes").is_some() {
        prefs.sandbox_max_processes = lim.max_processes;
    }
    if patch.get("sandbox_allowed_domains").is_some() {
        prefs.sandbox_allowed_domains = Some(lim.allowed_domains);
    }
    if patch.get("sandbox_denied_domains").is_some() {
        prefs.sandbox_denied_domains = Some(lim.denied_domains);
    }
}
