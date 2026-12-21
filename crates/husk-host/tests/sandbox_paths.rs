//! Product configuration protection follows the host's actual paths and is
//! applied to both command execution and persistent process wrapping.

use std::sync::{Arc, Mutex};

use agent_paths::AppPaths;
use agent_sandbox::{
    CommandOutput, SandboxBackend, SandboxCapabilities, SandboxConfig, SandboxLimits, SandboxTier,
};
use husk_host::sandbox_prefs::{protected_paths, SwitchableSandbox};

#[derive(Default)]
struct RecordingBackend {
    configs: Mutex<Vec<SandboxConfig>>,
    snapshots: bool,
}

#[async_trait::async_trait]
impl SandboxBackend for RecordingBackend {
    fn id(&self) -> &'static str {
        "recording"
    }

    fn tier(&self) -> SandboxTier {
        SandboxTier::L2
    }

    fn capabilities(&self) -> SandboxCapabilities {
        SandboxCapabilities {
            snapshots: self.snapshots,
            filesystem: true,
            network: true,
        }
    }

    fn supports_command_limits(&self) -> bool {
        true
    }

    async fn run_command(
        &self,
        _cmd: &str,
        _args: &[&str],
        cfg: &SandboxConfig,
    ) -> anyhow::Result<CommandOutput> {
        self.configs.lock().unwrap().push(cfg.clone());
        Ok(CommandOutput {
            status: 0,
            stdout: String::new(),
            stderr: String::new(),
            is_timeout: false,
            sandbox_denials: Vec::new(),
            peak_memory_mb: None,
            elapsed_ms: 0,
        })
    }

    fn wrap_spawn(
        &self,
        cfg: &SandboxConfig,
        _cmd: &str,
        _args: &[&str],
    ) -> Option<tokio::process::Command> {
        self.configs.lock().unwrap().push(cfg.clone());
        None
    }
}

#[tokio::test]
async fn host_paths_are_protected_for_commands_and_persistent_spawns() {
    let dir = tempfile::tempdir().unwrap();
    let paths = AppPaths::new(dir.path().join("private-config"), dir.path(), ".host");
    let protected = protected_paths(&paths);
    assert!(protected.contains(&paths.config_dir));
    if let Some(home) = std::env::var_os("HOME").map(std::path::PathBuf::from) {
        assert!(protected.contains(&home.join(".config/husk")));
        assert!(protected.contains(&home.join(".config/agent-rs")));
    }

    let backend = Arc::new(RecordingBackend::default());
    let sandbox = SwitchableSandbox::with_limits(backend.clone(), || SandboxLimits {
        enabled: Some(true),
        ..Default::default()
    })
    .with_deny_read(protected.clone());
    let user_private = dir.path().join("user-private");
    let cfg = SandboxConfig {
        deny_read: vec![user_private.clone()],
        ..Default::default()
    };
    sandbox.run_command("check", &[], &cfg).await.unwrap();
    sandbox.wrap_spawn(&cfg, "server", &[]);

    let configs = backend.configs.lock().unwrap();
    assert_eq!(configs.len(), 2);
    for config in configs.iter() {
        assert!(config.deny_read.contains(&user_private));
        for path in &protected {
            assert!(
                config.deny_read.contains(path),
                "missing {}",
                path.display()
            );
        }
    }
    assert_eq!(cfg.deny_read, vec![user_private]);
}

/// The product assembly path must install a live limits source, not a startup
/// clone. `set` is the relay used by persisted prefs loading and settings IPC.
#[tokio::test]
async fn product_install_observes_preferences_and_live_updates_in_scoped_contexts() {
    use agent_capabilities::{SandboxCtx, WorkspaceCtx};
    use agent_kernel::tools::ToolCtx;
    use husk_host::sandbox_prefs;
    use std::time::Duration;

    struct Restore(SandboxLimits);
    impl Drop for Restore {
        fn drop(&mut self) {
            sandbox_prefs::set(self.0.clone());
        }
    }
    let _restore = Restore(sandbox_prefs::current());
    let dir = tempfile::tempdir().unwrap();
    let paths = AppPaths::new(dir.path().join("private"), dir.path(), ".host");
    let backend = Arc::new(RecordingBackend::default());
    sandbox_prefs::set(SandboxLimits {
        enabled: Some(true),
        network: Some(false),
        max_memory_mb: Some(321),
        max_processes: Some(7),
        allowed_domains: vec!["should-be-cleared.example".into()],
        denied_domains: vec!["deny.example".into()],
        extra_ro_mounts: vec![dir.path().join("skills")],
        ..Default::default()
    });
    let mut ctx = ToolCtx::new().with_workspace(dir.path());
    sandbox_prefs::install(&mut ctx, backend.clone(), &paths);
    // Delegated contexts inherit insert_shared slots, as does this scope.
    let scoped = ctx.with_cancel(Arc::new(std::sync::atomic::AtomicBool::new(false)));
    for context in [&ctx, &scoped] {
        let (_, cfg) =
            agent_tools_shell::sandbox_cfg::prepare(context, "ls", Duration::from_secs(10))
                .unwrap();
        assert!(!cfg.allow_network);
        assert!(cfg.allowed_domains.is_empty());
        assert_eq!(cfg.max_memory_mb, 321);
        assert_eq!(cfg.max_processes, 7);
        assert_eq!(cfg.denied_domains, ["deny.example"]);
        assert_eq!(cfg.extra_ro_mounts, [dir.path().join("skills")]);
        context
            .sandbox()
            .unwrap()
            .run_command("record", &[], &cfg)
            .await
            .unwrap();
    }
    sandbox_prefs::set(SandboxLimits {
        enabled: Some(true),
        network: Some(true),
        max_memory_mb: Some(654),
        max_processes: Some(11),
        allowed_domains: vec!["allow.example".into()],
        ..Default::default()
    });
    for context in [&ctx, &scoped] {
        let (_, cfg) =
            agent_tools_shell::sandbox_cfg::prepare(context, "ls", Duration::from_secs(10))
                .unwrap();
        assert!(cfg.allow_network);
        assert_eq!(cfg.max_memory_mb, 654);
        assert_eq!(cfg.max_processes, 11);
        assert_eq!(cfg.allowed_domains, ["allow.example"]);
        assert!(cfg.denied_domains.is_empty());
        assert!(cfg.extra_ro_mounts.is_empty());
        context.sandbox().unwrap().wrap_spawn(&cfg, "record", &[]);
    }
    let configs = backend.configs.lock().unwrap();
    assert_eq!(configs.len(), 4);
    assert_eq!(configs[0].max_memory_mb, 321);
    assert_eq!(configs[3].max_memory_mb, 654);
    drop(configs);
    sandbox_prefs::set(SandboxLimits::default());
    assert_eq!(ctx.sandbox().unwrap().id(), "none");
    assert_eq!(scoped.sandbox().unwrap().id(), "none");
}

#[tokio::test]
async fn host_wrapper_refuses_unleased_snapshots_without_forwarding() {
    use agent_sandbox::SnapshotMode;

    for snapshots in [false, true] {
        let backend = Arc::new(RecordingBackend {
            snapshots,
            ..Default::default()
        });
        let sandbox = SwitchableSandbox::with_limits(backend.clone(), || SandboxLimits {
            enabled: Some(true),
            ..Default::default()
        });
        for snapshot in [SnapshotMode::Cow, SnapshotMode::Required] {
            let cfg = SandboxConfig {
                snapshot,
                ..Default::default()
            };
            assert!(sandbox
                .run_command("must-not-run", &[], &cfg)
                .await
                .is_err());
            assert!(sandbox.wrap_spawn(&cfg, "must-not-run", &[]).is_none());
            assert!(backend.configs.lock().unwrap().is_empty());
        }
    }
}

#[tokio::test]
async fn enabled_sandbox_rejects_an_unconfined_fallback_before_launch() {
    let sandbox =
        SwitchableSandbox::with_limits(Arc::new(agent_sandbox::NoneBackend), || SandboxLimits {
            enabled: Some(true),
            ..Default::default()
        });
    let cfg = SandboxConfig::default();
    assert!(sandbox.validate_config(&cfg).is_err());
    assert!(sandbox
        .run_command("echo unexpected", &[], &cfg)
        .await
        .is_err());
    assert!(sandbox.wrap_spawn(&cfg, "echo", &[]).is_none());
    assert!(sandbox.wrap_spawn_sandboxed(&cfg, "echo", &[]).is_err());
}

#[cfg(target_os = "macos")]
#[test]
fn mac_shell_rejects_unsupported_limits_before_launch() {
    let sandbox =
        SwitchableSandbox::with_limits(Arc::new(agent_sandbox::MacSandboxExec), || SandboxLimits {
            enabled: Some(true),
            ..Default::default()
        });
    let mut cfg = SandboxConfig::default();
    assert!(sandbox.validate_config(&cfg).is_ok());
    cfg.max_memory_mb = 512;
    assert!(sandbox.validate_config(&cfg).is_err());
    cfg.max_memory_mb = 0;
    cfg.max_processes = 64;
    assert!(sandbox.validate_config(&cfg).is_err());
    assert!(sandbox.wrap_spawn(&cfg, "echo", &[]).is_none());
}

#[test]
fn sandbox_patch_validates_without_publishing_or_resetting_other_fields() {
    use husk_host::sandbox_prefs::parse_patch;
    use serde_json::json;
    for invalid in [
        json!({"sandbox_network": "invalid"}),
        json!({"sandbox_max_processes": 4294967296_u64}),
        json!({"sandbox_max_memory_mb": 0}),
        json!({"sandbox_enabled": "true"}),
        json!({"sandbox_denied_domains": [false]}),
    ] {
        assert!(parse_patch(&invalid).is_err());
    }
    assert!(parse_patch(&json!({"thinking_level": "high"}))
        .unwrap()
        .is_none());
    let patch = parse_patch(&json!({"sandbox_network": "deny", "sandbox_max_memory_mb": null}))
        .unwrap()
        .unwrap();
    assert_eq!(patch.network, Some(false));
    assert_eq!(patch.max_memory_mb, None);
}
