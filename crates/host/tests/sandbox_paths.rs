//! Workspace and mount grants can cover host state without overriding user
//! denials or the separate protections for leased execution.

use std::sync::{Arc, Mutex};

use agent_paths::AppPaths;
use agent_sandbox::{
    CommandOutput, SandboxBackend, SandboxCapabilities, SandboxConfig, SandboxLimits, SandboxTier,
};
use husk_host::sandbox_prefs::SwitchableSandbox;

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
        // The caller only inspects this builder. No process is started.
        Some(tokio::process::Command::new("record-only"))
    }
}

#[tokio::test]
async fn shell_grants_and_user_denials_are_distinct_from_private_root_defaults() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().canonicalize().unwrap();
    let current = home.join(".husk");
    let legacy = home.join(".config/husk");
    let history = home.join(".config/agent-rs");
    let config = home.join("custom-config");
    let roots = vec![
        current.clone(),
        legacy.clone(),
        history.clone(),
        config.clone(),
    ];
    for root in &roots {
        std::fs::create_dir_all(root.join("project")).unwrap();
    }
    let backend = Arc::new(RecordingBackend::default());
    let sandbox = SwitchableSandbox::with_limits(backend.clone(), || SandboxLimits {
        enabled: Some(true),
        ..Default::default()
    })
    .with_private_roots(roots.clone());
    for workspace in [&home, &current, &current.join("project"), &config] {
        let cfg = SandboxConfig {
            workspace_dir: workspace.clone(),
            extra_ro_mounts: vec![legacy.clone()],
            extra_rw_mounts: vec![history.join("project")],
            deny_read: vec![current.join("blocked"), config.clone()],
            deny_write: vec![history.join("project/readonly")],
            ..Default::default()
        };
        sandbox.run_command("record", &[], &cfg).await.unwrap();
        assert!(sandbox.wrap_spawn(&cfg, "record", &[]).is_some());
        sandbox.wrap_spawn_sandboxed(&cfg, "record", &[]).unwrap();
        let mut configs = backend.configs.lock().unwrap();
        assert_eq!(configs.len(), 3);
        for forwarded in configs.drain(..) {
            assert_eq!(forwarded.workspace_dir, cfg.workspace_dir);
            assert_eq!(forwarded.extra_ro_mounts, cfg.extra_ro_mounts);
            assert_eq!(forwarded.extra_rw_mounts, cfg.extra_rw_mounts);
            assert_eq!(forwarded.private_roots, roots);
            assert_eq!(forwarded.deny_read, cfg.deny_read);
            assert_eq!(forwarded.deny_write, cfg.deny_write);
            assert!(forwarded.allow_read.is_empty());
        }
        assert!(cfg.private_roots.is_empty());
    }
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn mac_shell_grants_only_the_selected_subtrees_and_keeps_explicit_denials() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().canonicalize().unwrap();
    let private = home.join(".husk");
    let workspace = private.join("project");
    let ro = private.join("read");
    let rw = private.join("write");
    let nested_ro = workspace.join("docs");
    let nested_rw = nested_ro.join("output");
    let scratch_ro = home.join("outside");
    for path in [&nested_rw, &ro, &rw, &scratch_ro] {
        std::fs::create_dir_all(path).unwrap();
    }
    for name in [
        "config.toml",
        "read/config.toml",
        "project/blocked",
        "write/readonly",
    ] {
        std::fs::write(private.join(name), "fixture").unwrap();
    }
    let sandbox =
        SwitchableSandbox::with_limits(Arc::new(agent_sandbox::MacSandboxExec), || SandboxLimits {
            enabled: Some(true),
            ..Default::default()
        })
        .with_private_roots(vec![private.clone()]);
    let mut cfg = SandboxConfig {
        workspace_dir: workspace.clone(),
        extra_ro_mounts: vec![ro, workspace, nested_ro, scratch_ro],
        extra_rw_mounts: vec![rw, nested_rw],
        deny_read: vec![private.join("project/blocked")],
        deny_write: vec![private.join("write/readonly")],
        ..Default::default()
    };
    let probe = r#"set -e
        printf workspace > local
        printf linked > ../write/allowed
        printf nested > docs/output/result
        cat local ../read/config.toml ../write/allowed docs/output/result
        if cat ../config.toml; then exit 10; fi
        if cat blocked; then exit 11; fi
        if printf unexpected > ../read/config.toml; then exit 12; fi
        if printf unexpected > ../write/readonly; then exit 13; fi
        if printf unexpected > ../config.toml; then exit 14; fi
        if printf unexpected > docs/blocked; then exit 15; fi
        if printf unexpected > ../../outside/blocked; then exit 16; fi
    "#;
    let output = sandbox.run_command(probe, &[], &cfg).await.unwrap();
    assert_eq!(output.status, 0, "{}", output.stderr);
    assert_eq!(output.stdout, "workspacefixturelinkednested");
    let persistent = sandbox
        .wrap_spawn_sandboxed(&cfg, "/bin/sh", &["-c", probe])
        .unwrap()
        .output()
        .await
        .unwrap();
    assert!(
        persistent.status.success(),
        "{}",
        String::from_utf8_lossy(&persistent.stderr)
    );
    assert_eq!(persistent.stdout, output.stdout.as_bytes());

    // The workspace may also be the private root itself, or contain it.
    for workspace in [&private, &home] {
        cfg.workspace_dir = workspace.clone();
        let file = if workspace == &home {
            ".husk/config.toml"
        } else {
            "config.toml"
        };
        let output = sandbox
            .run_command(&format!("cat {file}"), &[], &cfg)
            .await
            .unwrap();
        assert_eq!(output.status, 0, "{}", output.stderr);
        assert_eq!(output.stdout, "fixture");
    }
    cfg.deny_read.push(private);
    let denied = sandbox
        .run_command("cat .husk/config.toml", &[], &cfg)
        .await
        .unwrap();
    assert_ne!(denied.status, 0);
    assert!(denied.stdout.is_empty());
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
    for cfg in configs.iter() {
        assert!(cfg.private_roots.contains(&paths.config_dir));
        assert!(!cfg.deny_read.contains(&paths.config_dir));
    }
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
#[tokio::test]
async fn leased_commands_read_only_their_working_copy_under_the_host_guard() {
    use agent_sandbox::{
        process::ManagedChild,
        snapshot::{SnapshotBudget, SnapshotPreference, WorkspaceSnapshot},
    };
    use std::{fs, os::unix::fs::DirBuilderExt, time::Duration};

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let workspace = root.join("project");
    let home = root.join(".husk");
    let storage = home.join("data/code-mode");
    fs::DirBuilder::new()
        .mode(0o700)
        .recursive(true)
        .create(&storage)
        .unwrap();
    fs::create_dir(&workspace).unwrap();
    fs::write(workspace.join("file"), "source").unwrap();
    fs::write(workspace.join("blocked"), "denied").unwrap();
    let config = home.join("config.toml");
    let sibling = storage.join("another-session");
    fs::write(&config, "config").unwrap();
    fs::write(&sibling, "sibling").unwrap();
    let mut snapshot = WorkspaceSnapshot::prepare(
        std::slice::from_ref(&workspace),
        &storage,
        SnapshotBudget {
            max_bytes: 1024,
            max_entries: 16,
            max_depth: 8,
        },
        SnapshotPreference::PrivateCopy,
    )
    .unwrap();
    let lease = Arc::new(snapshot.lease().unwrap());
    let working = lease
        .working_root(lease.map_source(&workspace).unwrap().0)
        .unwrap();
    let baseline = working.parent().unwrap().join("baseline-0/file");
    assert!(baseline.is_file());
    assert!(lease.for_guarded_launch(&root).is_err());
    assert!(lease.for_guarded_launch(working).is_err());
    fs::write(working.join("file"), "leased").unwrap();
    let sandbox = SwitchableSandbox::new(Arc::new(agent_sandbox::MacSandboxExec))
        .with_private_roots(vec![home.clone()]);
    let mut cfg = SandboxConfig {
        workspace_dir: workspace.clone(),
        // A runtime grant must never expose the host or the immutable baseline.
        extra_ro_mounts: vec![config.clone(), sibling.clone(), baseline.clone()],
        deny_read: vec![workspace.join("blocked")],
        ..Default::default()
    };
    let child = sandbox
        .spawn_leased(
            lease.clone(),
            &cfg,
            "/bin/cat",
            &[
                "file",
                "blocked",
                config.to_str().unwrap(),
                sibling.to_str().unwrap(),
                baseline.to_str().unwrap(),
            ],
        )
        .unwrap();
    let output = ManagedChild::from(child)
        .output(Duration::from_secs(10))
        .await
        .unwrap();
    assert_eq!(output.stdout, "leased", "{}", output.stderr);
    assert_ne!(output.status, 0);

    // An explicit caller deny of the very same ancestor still wins.
    cfg.deny_read.push(home);
    let child = sandbox
        .spawn_leased(lease, &cfg, "/bin/cat", &["file"])
        .unwrap();
    let output = ManagedChild::from(child)
        .output(Duration::from_secs(10))
        .await
        .unwrap();
    assert_ne!(output.status, 0);
    assert!(output.stdout.is_empty());
    assert_eq!(snapshot.seal().unwrap().len(), 1);
    assert_eq!(
        fs::read_to_string(workspace.join("file")).unwrap(),
        "source"
    );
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
