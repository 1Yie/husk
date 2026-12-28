use super::*;

#[cfg(target_os = "macos")]
#[test]
fn startup_runtime_reaches_first_actor_and_running_control_is_rejected() {
    use crate::code_mode::{HostCodeModeConfig, HostExecutionAction};
    use agent_sandbox::{
        snapshot::{SnapshotBudget, SnapshotPreference},
        spawn::{ExecutionKind, IsolatedSpawn, MemoryEnforcement},
    };
    use std::os::unix::fs::PermissionsExt;
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let root = base.join("workspace");
    let storage_root = base.join("private");
    std::fs::create_dir(&root).unwrap();
    std::fs::create_dir(&storage_root).unwrap();
    std::fs::set_permissions(&storage_root, std::fs::Permissions::from_mode(0o700)).unwrap();
    let config = HostCodeModeConfig {
        installation: None,
        worker: IsolatedSpawn {
            executable: std::env::current_exe().unwrap(),
            linux_launcher: None,
            linux_cgroup_parent: None,
            args: Vec::new(),
            root: None,
            kind: ExecutionKind::Worker,
            read_only: vec!["/usr/lib".into(), "/System/Library".into()],
            deny_read: Vec::new(),
            deny_write: Vec::new(),
            env: Vec::new(),
            max_memory_bytes: 256 * 1024 * 1024,
            max_processes: 1,
            memory_enforcement: MemoryEnforcement::MonitoredRss,
            tool_policy: None,
        },
        storage_root,
        snapshot_budget: SnapshotBudget {
            max_bytes: 1024 * 1024,
            max_entries: 128,
            max_depth: 16,
        },
        snapshot_preference: SnapshotPreference::PrivateCopy,
        limits: Default::default(),
        audit_limits: Default::default(),
        drain_timeout: std::time::Duration::from_secs(2),
    };
    let mut conflicting = config.clone();
    conflicting.storage_root = root.join("private");
    std::fs::create_dir(&conflicting.storage_root).unwrap();
    let mut unavailable_config = config.clone();
    unavailable_config.worker.executable = base.join("missing-worker");
    let (mut mgr, _) =
        SessionManager::spawn_at_with_runtime(Some(root.clone()), test_paths(), Some(config))
            .unwrap();
    let id = mgr.active_id;
    assert!(mgr.handles.get(&id).unwrap().code_mode.is_some());
    let root = root.to_str().unwrap();
    let reply = mgr
        .begin_execution_request(root, id, HostExecutionAction::Status)
        .unwrap();
    let status = reply.blocking_recv().unwrap().unwrap();
    assert_eq!(status["runtime_available"], true);
    assert_eq!(status["script_tool_enabled"], true);
    assert!(mgr
        .begin_execution_request(root, id + 1, HostExecutionAction::Status)
        .is_err());
    assert!(mgr
        .begin_execution_request(base.to_str().unwrap(), id, HostExecutionAction::Status)
        .is_err());
    mgr.handles.get_mut(&id).unwrap().running = true;
    assert_eq!(
        mgr.begin_execution_request(root, id, HostExecutionAction::Status)
            .unwrap_err(),
        "execution control requires an idle session",
    );
    mgr.handles.get(&id).unwrap().shutdown.notify_one();
    let (unavailable, _) = SessionManager::spawn_at_with_runtime(
        Some(std::path::PathBuf::from(root)),
        test_paths(),
        Some(unavailable_config),
    )
    .unwrap();
    let id = unavailable.active_id;
    assert!(unavailable.handles.contains_key(&id));
    assert!(unavailable.handles.get(&id).unwrap().code_mode.is_none());
    let reply = unavailable
        .begin_execution_request(root, id, HostExecutionAction::Status)
        .unwrap();
    assert_eq!(
        reply.blocking_recv().unwrap().unwrap()["runtime_available"],
        false
    );
    unavailable.handles.get(&id).unwrap().shutdown.notify_one();

    let (blocked, mut events) =
        SessionManager::spawn_at_with_runtime(Some(root.into()), test_paths(), Some(conflicting))
            .unwrap();
    let id = blocked.active_id;
    let status = blocked
        .begin_execution_request(root, id, HostExecutionAction::Status)
        .unwrap()
        .blocking_recv()
        .unwrap()
        .unwrap();
    assert_eq!(status["runtime_available"], false);
    assert_eq!(status["script_tool_enabled"], false);
    assert_eq!(status["execution_strategy"], "react");
    assert_eq!(status["requested_strategy"], "code_mode");
    assert_eq!(status["fallback_reason"], "runtime_path_conflict");
    while let Ok(event) = events.try_recv() {
        if let UiEvent::Error(message) = event.event {
            assert!(!message.contains("Code Mode runtime unavailable"));
        }
    }
    blocked.handles.get(&id).unwrap().shutdown.notify_one();
}

#[test]
fn slow_open_keeps_controls_available_and_does_not_undo_later_selection() {
    use crate::command::{SessionTarget, UiCommand};
    let dir = tempfile::tempdir().unwrap();
    let (mut mgr, _events) =
        SessionManager::spawn_at(Some(dir.path().into()), test_paths()).unwrap();
    let root = mgr.workspace_root.to_string_lossy().into_owned();
    let id = mgr.active_id;
    let store = mgr.store.clone();
    let cold = SessionManager::create_session(&store).unwrap();
    let ticket = mgr.begin_open();
    let mgr = Mutex::new(mgr);
    std::thread::scope(|scope| {
        let (entered, start) = std::sync::mpsc::channel();
        let (resume, wait) = std::sync::mpsc::channel();
        let state = &mgr;
        let db = &store;
        let pending = scope.spawn(move || {
            SessionManager::prepare_open(state, db, cold, id, ticket, false, || {
                entered.send(()).unwrap();
                wait.recv_timeout(std::time::Duration::from_secs(5))
                    .unwrap();
            })
        });
        start.recv().unwrap();
        let target = SessionTarget { root, id };
        SessionManager::submit(state, &target, UiCommand::Cancel).unwrap();
        assert!(mgr.lock().unwrap().active().unwrap().cancelled());
        assert!(SessionManager::submit(
            state,
            &target,
            UiCommand::ToolDecision {
                request_id: 42,
                approved: false,
                action: None
            }
        )
        .unwrap_err()
        .contains("已失效"));
        let latest = mgr.lock().unwrap().begin_open();
        resume.send(()).unwrap();
        assert!(pending.join().unwrap().is_err());
        assert_eq!(mgr.lock().unwrap().active_id, id);
        SessionManager::finish_open(state, db, cold, id, latest, false).unwrap();
        assert_eq!(mgr.lock().unwrap().active_id, cold);
    });
}

#[test]
fn idle_retirement_and_project_removal_detach_old_instances() {
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    let (mut mgr, mut events) =
        SessionManager::spawn_at(Some(a.path().into()), test_paths()).unwrap();
    let root = mgr.workspace_root.to_string_lossy().into_owned();
    let id = mgr.active_id;
    let store = mgr.store.clone();
    store
        .snapshot(id, &[husk_llm::types::ChatMessage::user("retained")])
        .unwrap();
    let old = mgr.active().unwrap();
    let tx = old.cmd_tx.clone();
    old.ui
        .send(UiEvent::AssistantMessage("old reply".into()))
        .unwrap();
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    let event = rt.block_on(async {
        tokio::time::timeout(std::time::Duration::from_secs(3), async {
            loop {
                let e = events.recv().await.unwrap();
                if matches!(&e.event, UiEvent::AssistantMessage(t) if t == "old reply") {
                    break e;
                }
            }
        })
        .await
        .unwrap()
    });
    assert!(event.attached());
    let closed = |tx: &tokio::sync::mpsc::Sender<crate::command::UiCommand>| {
        rt.block_on(async {
            tokio::time::timeout(std::time::Duration::from_secs(3), tx.closed())
                .await
                .unwrap();
        });
    };
    mgr.new_session().unwrap();
    closed(&tx);
    assert!(mgr.handle_at(&root, id).is_none());
    mgr.open_session(id).unwrap();
    assert_ne!(mgr.active().unwrap().child_owner, event.owner);
    assert!(!event.attached());
    mgr.submit_queue(crate::command::UiCommand::SetQueued {
        expected: vec![],
        items: vec!["parked".into()],
    })
    .unwrap();
    let parked = mgr.active().unwrap().cmd_tx.clone();
    mgr.switch_workspace(b.path().into()).unwrap();
    assert!(mgr.handle_at(&root, id).is_some());
    let active = mgr.active().unwrap().cmd_tx.clone();
    assert!(!mgr.remove_workspace(&root));
    assert!(mgr.remove_workspace(b.path().to_str().unwrap()));
    closed(&parked);
    closed(&active);
    rt.block_on(async {
        tokio::time::timeout(std::time::Duration::from_secs(3), async {
            while mgr.closing.iter().any(|(_, l)| l.closing()) {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
    });
    mgr.switch_workspace(a.path().into()).unwrap();
    assert_eq!(mgr.active_id, id);
    assert_eq!(*mgr.active().unwrap().queue.lock().unwrap(), ["parked"]);
    assert_eq!(
        store.load_history(id).unwrap()[0].content.as_deref(),
        Some("retained")
    );
}

#[test]
fn queued_prompts_survive_switch_and_reopen_without_a_listener() {
    use crate::command::UiCommand;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_path_buf();
    let paths = AppPaths::new(root.join("config"), root.join("data"), ".husk");
    let (mut mgr, _rx) = SessionManager::spawn_at(Some(root), paths).unwrap();
    let id = mgr.active_id;
    let (ui, receiver) = UiSink::channel();
    drop(receiver);
    mgr.handle_mut(id).unwrap().ui = ui;
    let items = vec!["same".into(), "other".into(), "same".into()];
    mgr.submit_queue(UiCommand::SetQueued {
        expected: vec![],
        items: items.clone(),
    })
    .unwrap();
    assert!(mgr
        .submit_queue(UiCommand::SetQueued {
            expected: vec!["same".into(), "same".into(), "other".into()],
            items: vec![],
        })
        .is_err());
    assert_eq!(mgr.store_meta(id).unwrap().queued_prompts, items);
    mgr.new_session().unwrap();
    assert!(mgr.active().unwrap().queue.lock().unwrap().is_empty());
    mgr.handles.remove(&id).unwrap().shutdown.notify_one();
    mgr.open_session(id).unwrap();
    assert_eq!(*mgr.active().unwrap().queue.lock().unwrap(), items);
}

/// Throwaway app paths — a test must never write to the real user dirs.
fn test_paths() -> AppPaths {
    let base = std::env::temp_dir().join(format!("husk-test-{}", std::process::id()));
    AppPaths::new(base.join("config"), base.join("data"), ".husk")
}

/// The same throwaway paths, carrying a real `config.toml` that declares a
/// `devin` provider. Tests about model metadata must not depend on the
/// developer's own `~/.husk/config.toml`.
fn test_paths_with_config() -> AppPaths {
    let paths = test_paths();
    std::fs::create_dir_all(&paths.config_dir).unwrap();
    // Every test in this process shares `config_dir`, so a plain `write`
    // (truncate, then fill) lets a concurrent `AppConfig::load` read an
    // empty file and fall back to "no provider configured". Write aside
    // and rename: readers see the old or the new file, never a torn one.
    let tmp = paths
        .config_dir
        .join(format!("config.toml.{:?}.tmp", std::thread::current().id()));
    std::fs::write(
        &tmp,
        r#"active_provider = "devin"
active_model = "devin/swe-2"

[providers.devin]
type = "openai_responses"
base_url = "https://example.invalid/v1"
api_key = "sk-test"
default_model = "devin/swe-2"

[providers.devin.compat]
supports_reasoning_effort = true

[[providers.devin.models]]
id = "devin/swe-2"
name = "SWE-2"
reasoning = true
input = ["text", "image"]
context_window = 262144

[providers.devin.models.thinking_level_map]
off = "off"
medium = "medium"
high = "high"
max = "max"
"#,
    )
    .unwrap();
    std::fs::rename(&tmp, paths.config_dir.join("config.toml")).unwrap();
    paths
}

/// A config edit must reach the actors that are already running — an actor
/// keeps the provider instance and model parameters it was spawned with, and
/// a model that the edit removed must not stay the session's target.
#[test]
fn config_reload_reaches_live_actors_and_re_resolves_a_removed_model() {
    let dir = tempfile::tempdir().unwrap();
    let (mut mgr, _rx) =
        SessionManager::spawn_at(Some(dir.path().to_path_buf()), test_paths()).unwrap();

    // Stand-in for a live session actor — only its command queue matters.
    let (cmd_tx, mut cmd_rx) = tokio::sync::mpsc::channel(4);
    let (ui, _ui_rx) = agent_kernel::channels::UiSink::channel();
    mgr.handles.insert(
        i64::MAX,
        SessionHandle {
            compact_at: Default::default(),
            code_mode: None,
            id: i64::MAX,
            cmd_tx,
            approvals: Default::default(),
            ask: Arc::new(agent_kernel::tools::registry::AskChannel::new(None)),
            permissions: Arc::new(std::sync::RwLock::new(
                agent_kernel::permissions::PermissionGate::from_mode_str("default"),
            )),
            agent_mode: Arc::new(std::sync::RwLock::new("build".to_string())),
            thinking_level: Arc::new(std::sync::RwLock::new(None)),
            orch: Arc::default(),
            fast_mode: Arc::default(),
            model: Arc::default(),
            steer_tx: tokio::sync::mpsc::channel(1).0,
            queue: Arc::new(Mutex::new(std::collections::VecDeque::new())),
            cancel: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            background_cancel: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            child_owner: Default::default(),
            lifecycle: Arc::default(),
            shutdown: Arc::new(tokio::sync::Notify::new()),
            preview: String::new(),
            running: false,
            ui,
            bg_jobs: Default::default(),
            bg_restored: Default::default(),
            linked_roots: Default::default(),
            notices: tokio::sync::mpsc::channel(1).0,
        },
    );

    // The edit keeps one provider but renames its only model.
    let cfg: AppConfig = serde_json::from_value(serde_json::json!({
        "active_provider": "devin",
        "providers": {
            "devin": {
                "kind": "openai_completions",
                "base_url": "https://example.invalid",
                "default_model": "devin/swe-3",
            }
        }
    }))
    .unwrap();

    let (notified, live) = mgr.apply_loaded_config(cfg);
    assert!(live >= 1, "the inserted handle is live");
    assert_eq!(notified, live, "every live actor is notified");
    assert_eq!(mgr.provider_name, "devin");
    assert_eq!(mgr.model_name, "devin/swe-3");

    let mut sent = Vec::new();
    while let Ok(cmd) = cmd_rx.try_recv() {
        if let crate::command::UiCommand::ReloadModel = cmd {
            sent.push(());
        }
    }
    // One ReloadModel on this actor's queue — no payload, each actor
    // re-reads the fresh config for its own provider/model.
    assert_eq!(sent.len(), 1);
}

/// One `config.toml` writer for the reload tests.
fn write_config(path: &std::path::Path, provider: &str, model: &str) {
    std::fs::write(
        path,
        format!(
            "active_provider = \"{provider}\"\n\
                 [providers.{provider}]\n\
                 kind = \"openai_completions\"\n\
                 base_url = \"https://example.invalid\"\n\
                 default_model = \"{model}\"\n"
        ),
    )
    .unwrap();
}

/// The whole load path: a config file that changed on disk is read once and
/// applied, and a model the edit removed re-resolves instead of leaving the
/// session pointed at a dead id.
#[test]
fn reload_model_config_reads_the_file_once_and_re_resolves_a_removed_model() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    write_config(&path, "devin", "devin/swe-2");
    // Private config dir: the boot stamp is the mtime of `config_dir`'s
    // `config.toml`, and the shared one can be rewritten by a sibling test
    // within the same mtime tick — the "changed file loads" check then
    // sees an equal stamp and skips the load.
    let paths = AppPaths::new(dir.path().join("config"), dir.path().join("data"), ".husk");
    let (mut mgr, _rx) = SessionManager::spawn_at(Some(dir.path().to_path_buf()), paths).unwrap();

    assert!(
        mgr.reload_model_config_from(Some(&path)),
        "changed file loads"
    );
    assert_eq!(
        (mgr.provider_name.as_str(), mgr.model_name.as_str()),
        ("devin", "devin/swe-2")
    );
    assert!(
        !mgr.reload_model_config_from(Some(&path)),
        "unchanged file is not re-read"
    );

    write_config(&path, "other", "other/big");
    // Recreating the file can land on the same mtime — move it forward.
    let f = std::fs::File::options().write(true).open(&path).unwrap();
    f.set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(1))
        .unwrap();
    drop(f);

    assert!(
        mgr.reload_model_config_from(Some(&path)),
        "the rewrite is picked up"
    );
    assert_eq!(
        (mgr.provider_name.as_str(), mgr.model_name.as_str()),
        ("other", "other/big")
    );
}

/// A session pinned to a provider that cannot be built must NOT be answered
/// by a different vendor: the turn fails with the real reason instead.
#[test]
fn unbuildable_session_provider_never_falls_back_to_another_vendor() {
    std::env::remove_var("CHOOSE_PROVIDER_MISSING_KEY");
    let mut providers = HashMap::new();
    providers.insert(
        "openai".to_string(),
        husk_llm::ProviderConfig {
            kind: husk_llm::ProviderKind::OpenaiCompat,
            base_url: "https://api.openai.com/v1".into(),
            api_key: "env:CHOOSE_PROVIDER_MISSING_KEY".into(),
            ..Default::default()
        },
    );
    providers.insert(
        "deepseek".to_string(),
        husk_llm::ProviderConfig {
            kind: husk_llm::ProviderKind::OpenaiCompat,
            base_url: "https://api.deepseek.com".into(),
            api_key: "plaintext-deepseek-key".into(),
            ..Default::default()
        },
    );
    let cfg = AppConfig {
        providers,
        ..Default::default()
    };

    let (provider, reason) = choose_session_provider(&cfg, "openai", None, None, FastTier::Off);
    assert_eq!(
        provider.id(),
        "unavailable",
        "must not borrow another vendor"
    );
    let reason = reason.expect("the failure reason must be carried");
    assert!(reason.contains("CHOOSE_PROVIDER_MISSING_KEY"), "{reason}");
}

/// A session naming a provider that the config no longer has is reported
/// as unavailable too, rather than silently adopting a different one.
#[test]
fn deleted_session_provider_is_unavailable_not_reassigned() {
    let mut providers = HashMap::new();
    providers.insert(
        "deepseek".to_string(),
        husk_llm::ProviderConfig {
            kind: husk_llm::ProviderKind::OpenaiCompat,
            base_url: "https://api.deepseek.com".into(),
            api_key: "plaintext-deepseek-key".into(),
            ..Default::default()
        },
    );
    let cfg = AppConfig {
        providers,
        ..Default::default()
    };
    let (provider, reason) = choose_session_provider(&cfg, "gone", None, None, FastTier::Off);
    assert_eq!(provider.id(), "unavailable");
    assert!(reason.expect("reason").contains("gone"));
}

/// The chain keeps config order, never includes the primary itself (that
/// would loop), and skips entries that are missing or cannot be built.
#[test]
fn fallback_chain_keeps_order_and_skips_primary_and_broken_entries() {
    std::env::remove_var("CHAIN_MISSING_KEY");
    let ok = |key: &str| husk_llm::ProviderConfig {
        kind: husk_llm::ProviderKind::OpenaiCompat,
        base_url: "https://x".into(),
        api_key: key.into(),
        ..Default::default()
    };
    let mut providers = HashMap::new();
    providers.insert("primary".to_string(), ok("plain-primary-key"));
    providers.insert("second".to_string(), ok("plain-second-key"));
    providers.insert("third".to_string(), ok("plain-third-key"));
    providers.insert("broken".to_string(), ok("env:CHAIN_MISSING_KEY"));
    let cfg = AppConfig {
        providers,
        fallback_chain: vec![
            "primary".into(),
            "broken".into(),
            "ghost".into(),
            "third".into(),
            "second".into(),
        ],
        ..Default::default()
    };

    let chain = build_fallback_chain(&cfg, "primary", None, None, FastTier::Off);
    let names: Vec<&str> = chain.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(names, vec!["third", "second"]);
}

#[test]
fn model_info_reports_unconfigured_for_an_empty_config() {
    let dir = tempfile::tempdir().unwrap();
    let paths = AppPaths::new(dir.path().join("config"), dir.path().join("data"), ".husk");
    let (mut mgr, _rx) = SessionManager::spawn_at(Some(dir.path().to_path_buf()), paths).unwrap();

    let info = mgr.model_info();
    assert!(!info.configured);
    assert_eq!(info.active_model, UNCONFIGURED_MODEL);
    assert_eq!(info.active_provider, UNCONFIGURED_PROVIDER);
    mgr.store.delete_workspace().unwrap();
}

#[test]
fn orphan_attachments_are_pruned_while_referenced_and_recent_files_survive() {
    let ws = tempfile::tempdir().unwrap();
    let paths = agent_paths::AppPaths::new(ws.path().join("cfg"), ws.path().join("data"), ".husk");
    let (mgr, _rx) = SessionManager::spawn_at(Some(ws.path().to_path_buf()), paths).unwrap();
    let dir = ws.path().join(".husk/attachments");
    std::fs::create_dir_all(&dir).unwrap();
    let staged = |stem, ext, bytes| {
        dir.join(husk_private_fs::profile::staged_name(
            stem,
            xxhash_rust::xxh3::xxh3_64(bytes),
            ext,
        ))
    };
    let kept_img = staged("kept", ".png", b"png");
    let kept_queued = staged("queued", ".txt", b"txt");
    let orphan = staged("orphan", ".png", b"old");
    let edited = staged("edited", ".txt", b"old");
    let legacy = dir.join("old-0123456789abcdef.png");
    std::fs::write(&edited, b"user edits").unwrap();
    std::fs::write(&legacy, b"legacy").unwrap();
    std::fs::write(&kept_img, b"png").unwrap();
    std::fs::write(&kept_queued, b"txt").unwrap();
    std::fs::write(&orphan, b"old").unwrap();

    // Session 1 references `kept_img` in history and `kept_queued` in queued prompts.
    let mut msg = husk_llm::types::ChatMessage::user("see image");
    msg.images
        .push(husk_llm::types::ImageRef::for_path(kept_img.clone()).unwrap());
    mgr.store.snapshot(mgr.active_id, &[msg]).unwrap();
    let mut meta = mgr.store.meta(mgr.active_id).unwrap();
    meta.queued_prompts.push(format!(
        "<attached-file path=\"{}\">",
        kept_queued.display()
    ));
    mgr.store.upsert_meta(meta).unwrap();

    // With a 1-hour grace window, brand-new orphan files stay untouched (unsent draft safety).
    assert_eq!(
        prune_orphan_attachments(ws.path(), &mgr.store, std::time::Duration::from_secs(3600)),
        0
    );
    assert!(orphan.exists());

    // With zero grace, only the unreferenced orphan is removed; referenced files survive.
    assert_eq!(
        prune_orphan_attachments(ws.path(), &mgr.store, std::time::Duration::ZERO),
        1
    );
    assert!(!orphan.exists());
    assert!(legacy.exists());
    assert!(edited.exists());
    assert!(kept_img.exists());
    assert!(kept_queued.exists());
}

#[test]
fn orch_is_session_scoped_and_rejects_stale_targets() {
    use crate::orch::{self, Mode};
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let (mut mgr, _rx) =
        SessionManager::spawn_at(Some(root.clone()), test_paths_with_config()).unwrap();
    let id = mgr.active_id;
    assert_eq!(mgr.model_info().active_orch, Mode::Off);
    assert!(mgr.set_orch(Some(id + 1), root.to_str(), Mode::On).is_err());
    assert!(mgr.set_orch(Some(id), root.to_str(), Mode::On).is_err());
    let mut selected = husk_llm::ModelConfig::default();
    selected.id = "explicit".into();
    let original = mgr.model_info().active_model;
    mgr.provider_cfg
        .providers
        .get_mut("devin")
        .unwrap()
        .models
        .push(selected.into());
    mgr.provider_cfg.orch = Some(orch::tests::policy("devin", "explicit"));
    assert!(mgr.model_info().orch_configured);
    mgr.set_orch(Some(id), root.to_str(), Mode::On).unwrap();
    assert_eq!(orch::read(&mgr.store, id), Mode::On);
    assert_eq!(mgr.model_info().active_orch, Mode::On);
    assert_eq!(mgr.model_info().active_model, original);
    mgr.new_session().unwrap();
    assert_eq!(mgr.model_info().active_orch, Mode::Off);
}

#[test]
fn test_model_info_with_devin_swe2() {
    // `spawn()`/boot resolution reads the global `default_preferences`
    // row, which is machine-local developer state — a dev box saved with
    // thinking=max made the bare assertions read ambient settings instead
    // of the test's own. Pin the winning layer *before* boot: per-workspace
    // prefs outrank global defaults, and the session actor's slots are
    // seeded from them at spawn (`mirror_active_settings` then reports
    // those slots, so writing prefs post-spawn would be too late).
    let dir = tempfile::tempdir().unwrap();
    let canon = dir.path().canonicalize().unwrap();
    let store = husk_store::SessionStore::open(&canon).unwrap();
    store
        .save_prefs(&husk_store::WorkspacePrefs {
            provider: Some("devin".into()),
            model: Some("devin/swe-2".into()),
            thinking_level: Some("medium".into()),
            permission_mode: Some("default".into()),
            ..Default::default()
        })
        .unwrap();

    let (mut mgr, _rx) =
        SessionManager::spawn_at(Some(canon.clone()), test_paths_with_config()).unwrap();

    let info = mgr.model_info();
    assert!(info.configured);
    assert_eq!(info.active_provider, "devin");
    assert_eq!(info.active_model, "devin/swe-2");
    assert_eq!(info.active_thinking_level.as_deref(), Some("medium"));
    assert_eq!(info.active_permission_mode.as_deref(), Some("default"));
    let swe2 = info
        .models
        .iter()
        .find(|m| m.model == "devin/swe-2")
        .expect("swe-2 model found");
    assert!(swe2.reasoning);
    assert_eq!(swe2.available_levels, vec!["off", "medium", "high", "max"]);

    // The store wrote rows under the temp workspace's key — drop them so
    // the shared db isn't left with a dead workspace.
    store.delete_workspace().unwrap();
}

#[test]
fn model_info_clamps_restored_and_stale_thinking_levels() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("workspace");
    std::fs::create_dir_all(&root).unwrap();
    let root = root.canonicalize().unwrap();
    let paths = AppPaths::new(dir.path().join("config"), dir.path().join("data"), ".husk");
    std::fs::create_dir_all(&paths.config_dir).unwrap();
    std::fs::write(
        paths.config_dir.join("config.toml"),
        r#"
active_provider = "test"
active_model = "a"
[providers.test]
type = "openai_compat"
base_url = "https://example.invalid/v1"
api_key = "test"
[[providers.test.models]]
id = "a"
reasoning = true
[providers.test.models.thinking_level_map]
low = "low"
high = "high"
xhigh = "xhigh"
[providers.test.model_overrides.a.thinking_level_map]
xhigh = ""
max = "max"
"#,
    )
    .unwrap();
    let store = husk_store::SessionStore::open(&root).unwrap();
    store
        .save_prefs(&husk_store::WorkspacePrefs {
            provider: Some("test".into()),
            model: Some("a".into()),
            thinking_level: Some("xhigh".into()),
            ..Default::default()
        })
        .unwrap();
    let (mut mgr, _rx) = SessionManager::spawn_at(Some(root), paths).unwrap();
    let info = mgr.model_info();
    let active = info
        .models
        .iter()
        .find(|model| model.provider == "test" && model.model == "a")
        .unwrap();
    assert_eq!(active.available_levels, ["off", "low", "high", "max"]);
    assert_eq!(info.active_thinking_level.as_deref(), Some("low"));
    assert_eq!(
        mgr.active()
            .unwrap()
            .thinking_level
            .read()
            .unwrap()
            .as_deref(),
        Some("low")
    );
    // Model-info can run between a config reload and its actor command.
    *mgr.active().unwrap().thinking_level.write().unwrap() = Some("xhigh".into());
    assert_eq!(
        mgr.model_info().active_thinking_level.as_deref(),
        Some("low")
    );
    store.delete_workspace().unwrap();
}

#[test]
fn test_workspace_prefs_roundtrip() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_path_buf();
    {
        let (mut mgr, _rx) =
            SessionManager::spawn_at(Some(path.clone()), test_paths_with_config()).unwrap();
        mgr.set_model("devin".into(), "devin/swe-2".into());
        mgr.set_thinking_level("high".into());
        mgr.set_permission_mode("acceptEdits".into());
    }
    let (mut mgr2, _rx) = SessionManager::spawn_at(Some(path), test_paths()).unwrap();
    assert_eq!(mgr2.provider_name, "devin");
    assert_eq!(mgr2.model_name, "devin/swe-2");
    assert_eq!(mgr2.active_thinking_level.as_deref(), Some("high"));
    assert_eq!(mgr2.permission_mode, "acceptEdits");
    let info = mgr2.model_info();
    assert_eq!(info.active_permission_mode.as_deref(), Some("acceptEdits"));
    assert_eq!(info.active_thinking_level.as_deref(), Some("high"));
}

/// A stand-in actor for `model_info` tests.
fn fake_handle(
    id: i64,
    mode: String,
) -> (
    SessionHandle,
    tokio::sync::mpsc::Receiver<crate::command::UiCommand>,
) {
    let (cmd_tx, cmd_rx) = tokio::sync::mpsc::channel(4);
    let (ui, _ui_rx) = agent_kernel::channels::UiSink::channel();
    (
        SessionHandle {
            compact_at: Default::default(),
            code_mode: None,
            id,
            cmd_tx,
            approvals: Default::default(),
            ask: Arc::new(agent_kernel::tools::registry::AskChannel::new(None)),
            permissions: Arc::new(std::sync::RwLock::new(
                agent_kernel::permissions::PermissionGate::from_mode_str("default"),
            )),
            agent_mode: Arc::new(std::sync::RwLock::new(mode)),
            thinking_level: Arc::new(std::sync::RwLock::new(None)),
            orch: Arc::default(),
            fast_mode: Arc::default(),
            model: Arc::default(),
            steer_tx: tokio::sync::mpsc::channel(1).0,
            queue: Arc::new(Mutex::new(std::collections::VecDeque::new())),
            cancel: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            background_cancel: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            child_owner: Default::default(),
            lifecycle: Arc::default(),
            shutdown: Arc::new(tokio::sync::Notify::new()),
            preview: String::new(),
            linked_roots: Default::default(),
            notices: tokio::sync::mpsc::channel(1).0,
            running: false,
            ui,
            bg_jobs: Default::default(),
            bg_restored: Default::default(),
        },
        cmd_rx,
    )
}

/// `model_info` answers for the ACTIVE session, not for the workspace. The
/// composer's plan hand-off keys off `active_agent_mode`, and reporting the
/// manager's workspace-wide default lit the "计划已就绪 / 批准并执行" strip
/// up in every session that happened to end on an assistant block.
#[test]
fn model_info_reports_the_active_sessions_agent_mode() {
    let dir = tempfile::tempdir().unwrap();
    let (mut mgr, _rx) =
        SessionManager::spawn_at(Some(dir.path().to_path_buf()), test_paths()).unwrap();
    mgr.workspace_active = true;

    // Receivers stay alive: a dropped one closes the queue the config
    // reload pushes `ReloadModel` into.
    let mut _live = Vec::new();
    for (id, mode) in [(1, "plan".to_string()), (2, "build".to_string())] {
        let (handle, rx) = fake_handle(id, mode);
        mgr.handles.insert(id, handle);
        _live.push(rx);
    }

    // A stored default for NEW sessions — must not leak into the report.
    mgr.agent_mode = "plan".into();

    mgr.active_id = 2;
    assert_eq!(mgr.model_info().active_agent_mode.as_deref(), Some("build"));
    mgr.active_id = 1;
    assert_eq!(mgr.model_info().active_agent_mode.as_deref(), Some("plan"));
}

/// Draft sessions fetch `default_model_info` before any backend session is
/// created — it must report the workspace default template, never the
/// outgoing active session's per-session model/mode/orch overrides.
#[test]
fn default_model_info_ignores_active_session_overrides() {
    let dir = tempfile::tempdir().unwrap();
    let (mut mgr, _rx) =
        SessionManager::spawn_at(Some(dir.path().to_path_buf()), test_paths()).unwrap();
    mgr.workspace_active = true;
    let pcfg: husk_llm::ProviderConfig = serde_json::from_value(serde_json::json!({
        "kind": "openai_completions",
        "base_url": "https://example.invalid",
        "models": ["default-model"]
    }))
    .unwrap();
    mgr.provider_cfg
        .providers
        .insert("default-provider".into(), pcfg);
    mgr.store
        .update_prefs(|p| {
            p.provider = Some("default-provider".into());
            p.model = Some("default-model".into());
            p.agent_mode = Some("build".into());
        })
        .unwrap();

    let (handle, _rx) = fake_handle(1, "plan".into());
    *handle.model.write().unwrap() = ("custom-provider".into(), "custom-model".into());
    *handle.orch.write().unwrap() = crate::orch::Mode::On;
    mgr.handles.insert(1, handle);
    mgr.active_id = 1;
    mgr.mirror_active_settings();

    let live = mgr.model_info();
    assert_eq!(live.active_provider, "custom-provider");
    assert_eq!(live.active_model, "custom-model");
    assert_eq!(live.active_agent_mode.as_deref(), Some("plan"));
    assert_eq!(live.active_orch, crate::orch::Mode::On);

    let defaults = mgr.default_model_info();
    assert_eq!(defaults.active_provider, "default-provider");
    assert_eq!(defaults.active_model, "default-model");
    assert_eq!(defaults.active_agent_mode.as_deref(), Some("build"));
    assert_eq!(defaults.active_orch, crate::orch::Mode::Off);
    assert_eq!(defaults.active_fast_mode, FastTier::Off);

    // Reading defaults must not disturb the live active session or its mirror.
    assert_eq!(mgr.active_id, 1);
    assert_eq!(mgr.model_info().active_model, "custom-model");
}

/// The core regression: switching sessions must re-point the manager's
/// displayed settings at THAT session's own persisted choice — the
/// "window B shows window A's model" bug. Two sessions with different
/// stored models; activating each mirrors its own meta.
#[test]
fn switching_sessions_mirrors_each_sessions_own_model() {
    use husk_store::SessionMeta;
    let dir = tempfile::tempdir().unwrap();
    let (mut mgr, _rx) =
        SessionManager::spawn_at(Some(dir.path().to_path_buf()), test_paths()).unwrap();
    mgr.workspace_active = true;

    // Two sessions, each persisted a different model/provider. Handles are
    // fake — `open_session` sees them as already-live and skips respawn.
    for (id, provider, model) in [(1i64, "openai", "gpt-5"), (2i64, "deepseek", "ds-v3")] {
        let meta = SessionMeta {
            id,
            title: format!("s{id}"),
            preview: String::new(),
            updated_at: 0,
            pinned: false,
            usage: None,
            model: Some(model.into()),
            provider: Some(provider.into()),
            permission_mode: Some("default".into()),
            agent_mode: Some("build".into()),
            thinking_level: None,
            queued_prompts: Vec::new(),
            ..Default::default()
        };
        mgr.store.upsert_meta(meta).unwrap();
        let (cmd_tx, _rx) = tokio::sync::mpsc::channel(4);
        let (ui, _ui_rx) = agent_kernel::channels::UiSink::channel();
        mgr.handles.insert(
            id,
            SessionHandle {
                compact_at: Default::default(),
                code_mode: None,
                id,
                cmd_tx,
                approvals: Default::default(),
                ask: Arc::new(agent_kernel::tools::registry::AskChannel::new(None)),
                permissions: Arc::new(std::sync::RwLock::new(
                    agent_kernel::permissions::PermissionGate::from_mode_str("default"),
                )),
                agent_mode: Arc::new(std::sync::RwLock::new("build".to_string())),
                thinking_level: Arc::new(std::sync::RwLock::new(None)),
                orch: Arc::default(),
                fast_mode: Arc::default(),
                model: Arc::default(),
                steer_tx: tokio::sync::mpsc::channel(1).0,
                queue: Arc::new(Mutex::new(std::collections::VecDeque::new())),
                cancel: Arc::new(std::sync::atomic::AtomicBool::new(false)),
                background_cancel: Arc::new(std::sync::atomic::AtomicBool::new(false)),
                child_owner: Default::default(),
                lifecycle: Arc::default(),
                shutdown: Arc::new(tokio::sync::Notify::new()),
                preview: String::new(),
                linked_roots: Default::default(),
                notices: tokio::sync::mpsc::channel(1).0,
                running: false,
                ui,
                bg_jobs: Default::default(),
                bg_restored: Default::default(),
            },
        );
    }
    mgr.metas = mgr.store.list();

    // Activate session 1 — its model becomes the displayed one.
    mgr.open_session(1).unwrap();
    assert_eq!(mgr.provider_name, "openai");
    assert_eq!(mgr.model_name, "gpt-5");

    // Switch to session 2 — the display must follow IT, not stay on 1's.
    mgr.open_session(2).unwrap();
    assert_eq!(mgr.provider_name, "deepseek");
    assert_eq!(mgr.model_name, "ds-v3");
    let info = mgr.model_info();
    assert_eq!(info.active_provider, "deepseek");
    assert_eq!(info.active_model, "ds-v3");

    // A composer pick lands in the live slot before the actor has drained
    // `SetModel` (it waits behind a running turn), so the meta row still
    // names the old model. `model_info` must already report the pick —
    // reading the meta first is what snapped the picker back for a whole turn.
    *mgr.handles[&2].model.write().unwrap() = ("openai".into(), "gpt-5".into());
    let info = mgr.model_info();
    assert_eq!(info.active_provider, "openai");
    assert_eq!(info.active_model, "gpt-5");
}

#[test]
fn session_failures_keep_the_source_until_the_tombstone_commits() {
    let dir = tempfile::tempdir().unwrap();
    let (mut mgr, _rx) =
        SessionManager::spawn_at(Some(dir.path().to_path_buf()), test_paths()).unwrap();
    let id = mgr.active_id;
    let db = dir.path().join("storage");
    mgr.store = Arc::new(SessionStore::open_at(dir.path(), &db).unwrap());
    let folder = db.join(mgr.store.dir_name().unwrap());
    mgr.store
        .commit_turn(
            &[husk_llm::types::ChatMessage::user("source")],
            SessionMeta {
                id,
                ..Default::default()
            },
        )
        .unwrap();
    mgr.store.set_last_active(id).unwrap();
    for invalid in [0, -1, 100] {
        assert!(mgr.open_session(invalid).is_err());
        assert!(mgr.fork_session(invalid).is_err());
        assert!(mgr.delete_session(invalid).is_err());
    }
    // A lock directory blocks writes without contributing a journal id.
    std::fs::create_dir(folder.join("2.lock")).unwrap();
    std::fs::create_dir(folder.join("3.lock")).unwrap();
    assert!(mgr.new_session().is_err());
    assert!(mgr.fork_session(id).is_err());
    assert_eq!(mgr.active_id, id);
    assert_eq!(mgr.store.last_active(), Some(id));
    assert_eq!(mgr.handles.len(), 1);
    std::fs::create_dir(folder.join(format!("{id}.links.json"))).unwrap();
    let warnings = mgr.delete_session(id).unwrap();
    assert_eq!(warnings.len(), 1);
    assert!(mgr.store.is_deleted_checked(id).unwrap());
    assert_eq!(mgr.active_id, 0);
    assert!(!mgr.handles.contains_key(&id));
    assert!(mgr.open_session(id).is_err());
    assert!(mgr.fork_session(id).is_err());
    assert!(mgr.delete_session(id).is_err());
}

#[test]
fn unresolved_code_mode_view_rejects_deletion_without_stopping_actor() {
    let dir = tempfile::tempdir().unwrap();
    let (mut mgr, _rx) =
        SessionManager::spawn_at(Some(dir.path().to_path_buf()), test_paths()).unwrap();
    let id = mgr.active_id;
    mgr.store
        .compare_exchange_execution_view(
            id,
            0,
            &husk_store::ExecutionViewControl {
                view_id: "pending".into(),
                revision: 1,
                phase: husk_store::ExecutionViewPhase::AwaitingDecision,
                needs_user_decision: true,
                manifest: None,
                in_flight_execution: None,
                recovery_refs: Vec::new(),
            },
            husk_store::ExecutionViewAuthority::Execution,
        )
        .unwrap();
    assert!(mgr
        .delete_session(id)
        .unwrap_err()
        .to_string()
        .contains("Code Mode"));
    assert_eq!(mgr.active_id, id);
    assert!(mgr.handles.contains_key(&id));
    assert!(!mgr.store.is_deleted_checked(id).unwrap());
    let owner = mgr.active().unwrap().child_owner;
    mgr.store.set_pinned(id, true).unwrap();
    mgr.new_session().unwrap();
    mgr.open_session(id).unwrap();
    assert_eq!(mgr.active().unwrap().child_owner, owner);
}

#[test]
fn switching_workspaces_never_discards_the_outgoing_id_in_the_new_store() {
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    let (mut mgr, _rx) =
        SessionManager::spawn_at(Some(a.path().to_path_buf()), test_paths()).unwrap();
    let store = SessionStore::open(&b.path().canonicalize().unwrap()).unwrap();
    for id in [1, 2] {
        store
            .upsert_meta(SessionMeta {
                id,
                ..Default::default()
            })
            .unwrap();
    }
    store.set_last_active(2).unwrap();
    mgr.switch_workspace(b.path().into()).unwrap();
    assert_eq!(mgr.active_id, 2);
    assert!(store.meta(1).is_some());
}

#[test]
fn leaving_empty_sessions_preserves_both_pin_scopes() {
    let dir = tempfile::tempdir().unwrap();
    let (mut mgr, _rx) =
        SessionManager::spawn_at(Some(dir.path().to_path_buf()), test_paths()).unwrap();
    let global = mgr.active_id;
    assert!(mgr.store.set_pinned_global(global, true).unwrap());
    mgr.new_session().unwrap();
    let local = mgr.active_id;
    assert_ne!(global, local);
    assert!(mgr.store.set_pinned(local, true).unwrap());
    mgr.open_session(global).unwrap();
    mgr.open_session(local).unwrap();
    assert!(mgr.store.meta(global).unwrap().pinned_global);
    assert!(mgr.store.meta(local).unwrap().pinned);
}

/// An empty new session is only a placeholder: leaving it for another
/// session drops it from the store, so the sidebar never keeps it.
#[test]
fn leaving_an_empty_new_session_discards_it() {
    let dir = tempfile::tempdir().unwrap();
    let (mut mgr, _rx) =
        SessionManager::spawn_at(Some(dir.path().to_path_buf()), test_paths()).unwrap();
    let kept = mgr.store.next_id().unwrap();
    mgr.store
        .upsert_meta(husk_store::SessionMeta {
            id: kept,
            title: "used".into(),
            ..Default::default()
        })
        .unwrap();
    mgr.store
        .snapshot(kept, &[husk_llm::types::ChatMessage::user("hello")])
        .unwrap();

    mgr.new_session().unwrap();
    let empty = mgr.active_id;
    assert!(mgr.store.list().iter().any(|m| m.id == empty));

    mgr.open_session(kept).unwrap();
    assert_eq!(mgr.active_id, kept);
    assert!(!mgr.store.list().iter().any(|m| m.id == empty));
    assert!(mgr.store.list().iter().any(|m| m.id == kept));
}

/// Pressing 新建会话 again while already in an empty session keeps that
/// one — no second empty session stacks up behind it.
#[test]
fn new_session_twice_keeps_one_empty_session() {
    let dir = tempfile::tempdir().unwrap();
    let (mut mgr, _rx) =
        SessionManager::spawn_at(Some(dir.path().to_path_buf()), test_paths()).unwrap();

    mgr.new_session().unwrap();
    let first = mgr.active_id;
    mgr.new_session().unwrap();
    assert_eq!(mgr.active_id, first);
    assert_eq!(mgr.store.list().len(), 1);
}

/// A session with persisted history is never discarded when it is left.
#[test]
fn leaving_a_session_with_history_keeps_it() {
    let dir = tempfile::tempdir().unwrap();
    let (mut mgr, _rx) =
        SessionManager::spawn_at(Some(dir.path().to_path_buf()), test_paths()).unwrap();

    mgr.new_session().unwrap();
    let used = mgr.active_id;
    mgr.store
        .snapshot(used, &[husk_llm::types::ChatMessage::user("hello")])
        .unwrap();

    mgr.new_session().unwrap();
    assert_ne!(mgr.active_id, used);
    mgr.open_session(used).unwrap();
    assert!(mgr.store.list().iter().any(|m| m.id == used));
}

#[test]
fn a_stale_default_pair_is_reported_as_the_configured_model() {
    let mut cfg = AppConfig::default();
    cfg.providers.insert(
        "OpenAI".into(),
        serde_json::from_value(serde_json::json!({
            "kind": "openai_responses",
            "base_url": "https://example.invalid",
            "models": [{"id": "gpt-6.1-sol", "name": "GPT 6.1 Sol"}],
        }))
        .unwrap(),
    );

    assert_eq!(
        effective_pair(("OpenAI".into(), UNCONFIGURED_MODEL.into()), &cfg),
        ("OpenAI".to_string(), "gpt-6.1-sol".to_string()),
        "a stale `default` must resolve to the model the config lists"
    );
    // A real pick is left exactly as it was.
    assert_eq!(
        effective_pair(("OpenAI".into(), "gpt-other".into()), &cfg),
        ("OpenAI".to_string(), "gpt-other".to_string())
    );
    // With nothing configured there is nothing to repair to.
    assert_eq!(
        effective_pair(("default".into(), "default".into()), &AppConfig::default()),
        (
            UNCONFIGURED_PROVIDER.to_string(),
            UNCONFIGURED_MODEL.to_string()
        )
    );
}

#[test]
fn a_provider_with_models_never_resolves_to_the_invented_id() {
    let listed = |json: serde_json::Value| {
        serde_json::from_value::<husk_llm::config::ProviderConfig>(json).unwrap()
    };
    let pcfg = listed(serde_json::json!({
        "kind": "openai_responses",
        "base_url": "https://example.invalid",
        "models": [{"id": "gpt-6.1-sol", "name": "GPT 6.1 Sol"}],
    }));

    // No pick, no provider default: the first listed model wins.
    let cfg = AppConfig::default();
    assert_eq!(resolve_model(&cfg, &pcfg), "gpt-6.1-sol");

    // The provider's own default beats the list.
    let with_default = listed(serde_json::json!({
        "kind": "openai_responses",
        "base_url": "https://example.invalid",
        "default_model": "chosen",
        "models": [{"id": "gpt-6.1-sol", "name": "GPT 6.1 Sol"}],
    }));
    assert_eq!(resolve_model(&cfg, &with_default), "chosen");

    // The config's active model wins over both.
    let picked = AppConfig {
        active_model: Some("gpt-x".into()),
        ..Default::default()
    };
    assert_eq!(resolve_model(&picked, &pcfg), "gpt-x");

    // Only a provider naming nothing at all falls back, and that pair is
    // what the UI reports as unconfigured.
    let bare = listed(serde_json::json!({
        "kind": "openai_responses",
        "base_url": "https://example.invalid",
    }));
    assert_eq!(
        resolve_model(&AppConfig::default(), &bare),
        UNCONFIGURED_MODEL
    );
}

/// A session that never picked its own settings falls back to the
/// workspace default on activation — per-session fields are `None` until
/// the session itself chooses.
#[test]
fn a_session_without_settings_falls_back_to_the_workspace_default() {
    use husk_store::SessionMeta;
    let dir = tempfile::tempdir().unwrap();
    let (mut mgr, _rx) =
        SessionManager::spawn_at(Some(dir.path().to_path_buf()), test_paths_with_config()).unwrap();
    mgr.workspace_active = true;
    // The workspace default the fresh session should inherit — seeded in
    // the store, where the resolver reads it. Not on the manager's mirror:
    // `open_session` re-resolves the default before using it as a
    // fallback, so a hand-set mirror never acts as one.
    mgr.store
        .save_prefs(&husk_store::WorkspacePrefs {
            provider: Some("devin".into()),
            model: Some("devin/swe-2".into()),
            ..Default::default()
        })
        .unwrap();
    // A stale mirror left by the previously active session must NOT be the
    // fallback — that is the "changed the model in one session and another
    // session changed too" leak.
    mgr.provider_name = "stale-p".into();
    mgr.model_name = "stale-m".into();

    // Session meta with NO per-session choices — every field falls back.
    let meta = SessionMeta {
        id: 7,
        title: "untouched".into(),
        preview: String::new(),
        updated_at: 0,
        pinned: false,
        usage: None,
        model: None,
        provider: None,
        permission_mode: None,
        agent_mode: None,
        thinking_level: None,
        queued_prompts: Vec::new(),
        ..Default::default()
    };
    mgr.store.upsert_meta(meta).unwrap();
    mgr.metas = mgr.store.list();
    let (cmd_tx, _rx) = tokio::sync::mpsc::channel(4);
    let (ui, _ui_rx) = agent_kernel::channels::UiSink::channel();
    mgr.handles.insert(
        7,
        SessionHandle {
            compact_at: Default::default(),
            code_mode: None,
            id: 7,
            cmd_tx,
            approvals: Default::default(),
            ask: Arc::new(agent_kernel::tools::registry::AskChannel::new(None)),
            permissions: Arc::new(std::sync::RwLock::new(
                agent_kernel::permissions::PermissionGate::from_mode_str("auto"),
            )),
            agent_mode: Arc::new(std::sync::RwLock::new("plan".to_string())),
            thinking_level: Arc::new(std::sync::RwLock::new(None)),
            orch: Arc::default(),
            fast_mode: Arc::default(),
            model: Arc::default(),
            steer_tx: tokio::sync::mpsc::channel(1).0,
            queue: Arc::new(Mutex::new(std::collections::VecDeque::new())),
            cancel: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            background_cancel: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            child_owner: Default::default(),
            lifecycle: Arc::default(),
            shutdown: Arc::new(tokio::sync::Notify::new()),
            preview: String::new(),
            running: false,
            ui,
            bg_jobs: Default::default(),
            bg_restored: Default::default(),
            linked_roots: Default::default(),
            notices: tokio::sync::mpsc::channel(1).0,
        },
    );

    mgr.open_session(7).unwrap();
    // Model/provider fall back to the workspace default (meta unset), not
    // to the stale mirror; the live handle's mode/level slots still
    // override where they exist.
    assert_eq!(mgr.provider_name, "devin");
    assert_eq!(mgr.model_name, "devin/swe-2");
    assert_eq!(mgr.permission_mode, "auto");
    assert_eq!(mgr.agent_mode, "plan");
}

/// Model selection layers: workspace pair > Agent 偏好 default >
/// config fallback, with a deleted provider falling through.
#[test]
fn resolve_model_pair_layers_workspace_then_settings_then_config() {
    let providers: std::collections::HashMap<String, husk_llm::ProviderConfig> =
        serde_json::from_value(serde_json::json!({
            "a": {"kind": "openai_completions", "base_url": "https://x"},
            "b": {"kind": "openai_completions", "base_url": "https://y"},
        }))
        .unwrap();
    let defaults: crate::prefs::DefaultPreferences = serde_json::from_value(serde_json::json!({
        "active_provider": "b",
        "active_model": "b-model",
    }))
    .unwrap();
    let fb = || ("cfg-p".to_string(), "cfg-m".to_string());

    // Workspace pair wins over everything.
    let got = resolve_model_pair(
        &Some("a".into()),
        &Some("a-model".into()),
        Some(&defaults),
        &providers,
        fb(),
    );
    assert_eq!(got, ("a".to_string(), "a-model".to_string()));

    // No workspace pair → the settings-pane default.
    let got = resolve_model_pair(&None, &None, Some(&defaults), &providers, fb());
    assert_eq!(got, ("b".to_string(), "b-model".to_string()));

    // A default pair pointing at a deleted provider falls to config.
    let stale: crate::prefs::DefaultPreferences = serde_json::from_value(serde_json::json!({
        "active_provider": "gone",
        "active_model": "m",
    }))
    .unwrap();
    let got = resolve_model_pair(&None, &None, Some(&stale), &providers, fb());
    assert_eq!(got, ("cfg-p".to_string(), "cfg-m".to_string()));

    // No stored default at all → config.
    let got = resolve_model_pair(&None, &None, None, &providers, fb());
    assert_eq!(got, ("cfg-p".to_string(), "cfg-m".to_string()));
}

/// Office mode is workspace-scoped: the office pseudo-workspace is
/// pinned to `office` regardless of stored prefs, and a stored `office`
/// value on a regular project degrades to `build` — the mode switch
/// lives in the sidebar, not the per-session picker.
#[test]
fn office_workspace_pins_agent_mode_to_office() {
    let office = crate::office::office_root().unwrap();
    assert_eq!(resolve_agent_mode(&office, &None, None), "office");

    let dir = tempfile::tempdir().unwrap();
    assert_eq!(
        resolve_agent_mode(dir.path(), &Some("office".to_string()), None),
        "build"
    );
    assert_eq!(
        resolve_agent_mode(dir.path(), &Some("plan".to_string()), None),
        "plan"
    );
}

/// Office carries no workspace preference layer. Every office session
/// shares one root, so a model pinned there by an earlier office session
/// used to outrank the Agent 偏好 default — the next new office session
/// silently kept the stale model instead of the configured default.
#[test]
fn office_workspace_ignores_a_pinned_model() {
    let pinned = husk_store::WorkspacePrefs {
        provider: Some("a".into()),
        model: Some("a-model".into()),
        thinking_level: Some("max".into()),
        permission_mode: Some("bypassPermissions".into()),
        agent_mode: Some("plan".into()),
        ..Default::default()
    };

    // A real project keeps its pin.
    let dir = tempfile::tempdir().unwrap();
    let kept = workspace_layer(dir.path(), &pinned);
    assert_eq!(kept.provider.as_deref(), Some("a"));
    assert_eq!(kept.model.as_deref(), Some("a-model"));
    assert_eq!(kept.thinking_level.as_deref(), Some("max"));

    // Office drops it entirely, so the Agent 偏好 defaults layer wins.
    let office = crate::office::office_root().unwrap();
    let dropped = workspace_layer(&office, &pinned);
    assert_eq!(dropped.provider, None);
    assert_eq!(dropped.model, None);
    assert_eq!(dropped.thinking_level, None);
    assert_eq!(dropped.permission_mode, None);
    assert_eq!(dropped.agent_mode, None);
}

/// Saving a default must not touch the session in front, and saving an
/// unrelated row must not overwrite the saved defaults with the active
/// session's mirror — the "I set 自动 and it keeps wandering off" bug.
#[test]
fn default_prefs_are_independent_of_the_active_session() {
    let dir = tempfile::tempdir().unwrap();
    let (mut mgr, _rx) =
        SessionManager::spawn_at(Some(dir.path().to_path_buf()), test_paths()).unwrap();
    let saved = crate::prefs::try_load_default_preferences();
    // A workspace pin the new default has to displace.
    mgr.store
        .save_prefs(&husk_store::WorkspacePrefs {
            permission_mode: Some("bypassPermissions".into()),
            model: Some("kept".into()),
            ..Default::default()
        })
        .unwrap();
    // The active session's mirror.
    mgr.permission_mode = "bypassPermissions".into();
    mgr.agent_mode = "plan".into();

    mgr.set_default_prefs(
        Some("acceptEdits".into()),
        None,
        None,
        None,
        None,
        None,
        None,
    )
    .unwrap();
    // The live display is the session's, not the new default.
    assert_eq!(mgr.permission_mode, "bypassPermissions");
    assert_eq!(mgr.agent_mode, "plan");
    let stored = crate::prefs::try_load_default_preferences().unwrap();
    assert_eq!(stored.permission_mode, "acceptEdits");
    // The re-defaulted field's pin is dropped; untouched pins stay.
    let ws = mgr.store.load_prefs();
    assert_eq!(ws.permission_mode, None);
    assert_eq!(ws.model.as_deref(), Some("kept"));

    // An unrelated save keeps the stored default, not the mirror.
    mgr.set_memory_prefs(None, None).unwrap();
    let stored = crate::prefs::try_load_default_preferences().unwrap();
    assert_eq!(stored.permission_mode, "acceptEdits");
    assert_ne!(stored.agent_mode, "plan");
    assert_eq!(mgr.default_prefs().0, "acceptEdits");

    if let Some(p) = saved {
        let _ = crate::prefs::save_default_preferences(&p);
    }
    mgr.store.delete_workspace().unwrap();
}

/// A composer change pins only the field it changed — picking a model
/// must not freeze the mirrored permission / mode / level into the
/// workspace, which would re-pin what `set_default_prefs` just cleared.
#[test]
fn composer_setters_pin_only_their_own_field() {
    let dir = tempfile::tempdir().unwrap();
    let (mut mgr, _rx) =
        SessionManager::spawn_at(Some(dir.path().to_path_buf()), test_paths()).unwrap();
    mgr.store
        .save_prefs(&husk_store::WorkspacePrefs::default())
        .unwrap();
    mgr.permission_mode = "bypassPermissions".into();
    mgr.active_thinking_level = Some("max".into());

    mgr.set_model("p".into(), "m".into());
    let ws = mgr.store.load_prefs();
    assert_eq!(ws.provider.as_deref(), Some("p"));
    assert_eq!(ws.model.as_deref(), Some("m"));
    assert_eq!(ws.permission_mode, None);
    assert_eq!(ws.thinking_level, None);
    assert_eq!(ws.agent_mode, None);

    mgr.set_thinking_level("high".into());
    let ws = mgr.store.load_prefs();
    assert_eq!(ws.thinking_level.as_deref(), Some("high"));
    assert_eq!(ws.model.as_deref(), Some("m"));
    assert_eq!(ws.permission_mode, None);
    mgr.store.delete_workspace().unwrap();
}

#[test]
fn compaction_fork_retains_the_transcript_and_its_request_boundary() {
    use husk_llm::types::ChatMessage;
    let dir = tempfile::tempdir().unwrap();
    let (mut mgr, _rx) =
        SessionManager::spawn_at(Some(dir.path().to_path_buf()), test_paths()).unwrap();
    mgr.new_session().unwrap();
    let source = mgr.active_id;
    let history = vec![
        ChatMessage::system("fixed"),
        ChatMessage::user("original task"),
        ChatMessage::assistant("earlier result"),
        ChatMessage::compacted_memory("earlier summary"),
        ChatMessage::user("latest task"),
        ChatMessage::compaction(900, 100, 2, true),
    ];
    mgr.store.snapshot(source, &history).unwrap();
    let mut meta = mgr.store.meta(source).unwrap();
    meta.execution_strategy = Some("react".into());
    meta.usage = Some(husk_store::SessionUsage {
        prompt: 900,
        session_cost: Some(husk_store::SessionCost {
            total: Some(2.75),
            partial: false,
        }),
        ..Default::default()
    });
    mgr.store.commit_turn(&history, meta).unwrap();
    let fork = mgr.fork_session(source).unwrap();
    assert_ne!(fork, source);
    let usage = mgr.store.meta(fork).unwrap().usage.unwrap();
    assert_eq!(usage.prompt, 900);
    assert_eq!(usage.session_cost, Some(husk_store::SessionCost::default()));
    assert_eq!(
        mgr.store
            .meta(source)
            .unwrap()
            .usage
            .unwrap()
            .session_cost
            .unwrap()
            .total,
        Some(2.75)
    );
    assert_eq!(
        mgr.store.meta(fork).unwrap().execution_strategy.as_deref(),
        Some("react")
    );
    let copy = mgr.store.load_history(fork).unwrap();
    assert_eq!(copy, history);
    assert_eq!(
        agent_kernel::compaction::model_history(&copy),
        [history[0].clone(), history[3].clone(), history[4].clone()]
    );
}

/// The export keeps the conversation and drops what the model saw but
/// the user never did (the system prompt, hidden nudges).
#[test]
fn markdown_export_renders_turns_and_skips_hidden_rows() {
    use husk_llm::types::{ChatMessage, NoticeKind, Role};
    let mut hidden = ChatMessage::user("nudge");
    hidden.notice = Some(NoticeKind::Hidden);
    let mut tool = ChatMessage::assistant("");
    tool.tool_calls = Some(vec![husk_llm::types::ToolCall {
        id: "c1".into(),
        name: "bash".into(),
        arguments: "{\"cmd\":\"ls\"}".into(),
    }]);
    let mut result = ChatMessage::assistant("a.txt");
    result.role = Role::Tool;
    let md = session_markdown(
        "标题",
        3,
        &[
            ChatMessage::system("SYSTEM PROMPT"),
            ChatMessage::user("你好"),
            ChatMessage::compacted_memory("private summary"),
            ChatMessage::compaction(900, 100, 3, true),
            hidden,
            tool,
            result,
            ChatMessage::assistant("完成"),
        ],
    );
    assert!(md.starts_with("# 标题\n\n> 会话 ID: 3"));
    assert!(md.contains("## 用户\n\n你好"));
    assert!(md.contains("`bash`") && md.contains("{\"cmd\":\"ls\"}"));
    assert!(md.contains("a.txt"));
    assert!(md.contains("## 助手\n\n完成"));
    assert!(!md.contains("SYSTEM PROMPT") && !md.contains("nudge"));
    assert!(!md.contains("private summary") && !md.contains("before_tokens"));
}

/// The「默认进入」preference picks the boot workspace: 工作 opens the
/// office pseudo-workspace, 编程 the most recent real project (office
/// skipped — boot records it as the newest recent, so taking the head
/// verbatim would ignore the setting), 上次使用 the MRU head as-is.
#[test]
fn default_workspace_mode_picks_the_boot_root() {
    let recent = |path: &std::path::Path| crate::prefs::RecentWorkspace {
        path: path.to_path_buf(),
        name: "p".into(),
        last_opened: 0,
    };
    let office = crate::office::office_root().unwrap();
    // The real app creates this lazily on the first office switch; the
    // canonicalising boot path needs it to exist to keep the entry.
    std::fs::create_dir_all(&office).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().join("proj");
    std::fs::create_dir(&project).unwrap();
    // MRU head is the office workspace — what a previous 工作 boot leaves.
    let recents = vec![recent(&office), recent(&project)];

    let prefs = |mode: &str| -> crate::prefs::DefaultPreferences {
        serde_json::from_value(serde_json::json!({ "default_workspace_mode": mode })).unwrap()
    };

    // 工作 boots into office — recents don't matter.
    assert_eq!(
        boot_workspace(Some(&prefs("office")), &[]),
        Some(office.clone())
    );
    // 编程 skips the office head for the real project below it.
    assert_eq!(
        boot_workspace(Some(&prefs("build")), &recents),
        Some(project.clone())
    );
    // 上次使用 (default) resumes whatever was open — office included.
    assert_eq!(
        boot_workspace(Some(&prefs("last")), &recents),
        Some(office.clone())
    );
    // An untouched install stores nothing: same as 上次使用.
    assert_eq!(boot_workspace(None, &recents), Some(office));
    // Removing the last project can leave the built-in office entry behind.
    assert_eq!(boot_workspace(None, &recents[..1]), None);
    assert_eq!(boot_workspace(Some(&prefs("last")), &recents[..1]), None);
    std::fs::remove_dir(&project).unwrap();
    assert_eq!(boot_workspace(None, &recents), None);
    // Nothing to open → empty state.
    assert_eq!(boot_workspace(None, &[]), None);
    assert_eq!(boot_workspace(Some(&prefs("build")), &[]), None);
}

/// `build` reads the rows from the store and overlays the live actor state
/// the snapshot carried out of the manager.
#[test]
fn the_projects_snapshot_builds_rows_with_the_live_overlay() {
    let dir = tempfile::tempdir().unwrap();
    let store =
        Arc::new(SessionStore::open_at(dir.path(), &dir.path().join("conversations")).unwrap());
    let mut meta = SessionMeta {
        id: 1,
        title: "t".into(),
        ..Default::default()
    };
    meta.updated_at = 1;
    store.upsert_meta(meta).unwrap();
    let snapshot = ProjectsSnapshot {
        projects: vec![SnapshotProject {
            root: "r".into(),
            name: "r".into(),
            last_opened: 0,
            current: true,
            office: false,
            store: StoreRef::Open(store),
            live: HashMap::from([(1, ("live".to_string(), true))]),
            active_id: 1,
        }],
    };
    let tree = snapshot.build();
    let row = &tree[0].sessions[0];
    assert_eq!(row.preview, "live");
    assert!(row.running && row.active);
}

#[test]
fn the_sidebar_source_preserves_office_and_parked_overlays_without_listing() {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(SessionStore::open_at(dir.path(), &dir.path().join("rows")).unwrap());
    let meta = SessionMeta {
        id: 1,
        title: "persisted".into(),
        ..Default::default()
    };
    store.upsert_meta(meta.clone()).unwrap();
    let snapshot = ProjectsSnapshot {
        projects: vec![SnapshotProject {
            root: "office".into(),
            name: "办公".into(),
            last_opened: 0,
            current: false,
            office: true,
            store: StoreRef::Open(store),
            live: HashMap::from([(1, ("parked preview".into(), true))]),
            active_id: 0,
        }],
    };
    let sources = snapshot.sidebar_sources();
    assert!(sources[0].project.office);
    assert!(sources[0].project.sessions.is_empty());
    let row = sources[0].row(meta);
    assert_eq!(row.preview, "parked preview");
    assert!(row.running && !row.active);
}

#[test]
fn sidebar_projection_limits_unicode_text_but_preserves_store_and_full_build() {
    for text in [
        "long English title ".repeat(100),
        "中文会话".repeat(300),
        "🙂🦀".repeat(700),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(SessionStore::open_at(dir.path(), &dir.path().join("rows")).unwrap());
        store
            .upsert_meta(SessionMeta {
                id: 1,
                title: text.clone(),
                preview: text.clone(),
                ..Default::default()
            })
            .unwrap();
        let snapshot = |live: bool| ProjectsSnapshot {
            projects: vec![SnapshotProject {
                root: "r".into(),
                name: "r".into(),
                last_opened: 0,
                current: true,
                office: false,
                store: StoreRef::Open(store.clone()),
                active_id: 1,
                live: if live {
                    HashMap::from([(1, (text.clone(), true))])
                } else {
                    HashMap::new()
                },
            }],
        };
        let expected: String = text.chars().take(512).collect();
        for live in [false, true] {
            let sources = snapshot(live).sidebar_sources();
            let projected = sources[0].row(store.meta(1).unwrap());
            assert_eq!(projected.title, expected);
            assert_eq!(projected.preview, expected);
            assert!(sources[0]
                .live
                .values()
                .all(|(preview, _)| preview.chars().count() <= 512));
            let full = snapshot(live).build();
            assert_eq!(full[0].sessions[0].title, text);
            assert_eq!(full[0].sessions[0].preview, text);
        }
        assert_eq!(store.meta(1).unwrap().title, text);
        assert_eq!(store.list()[0].preview, text);
    }
}

/// A record from a previous run cannot claim a job is still going: the
/// process that ran it is gone, so the sidebar shows it as interrupted.
#[test]
fn a_saved_running_job_reads_as_interrupted() {
    let saved = serde_json::json!([
        {"id": "bg-1", "command": "sleep 30", "state": {"kind": "running"}},
        {"id": "bg-2", "command": "echo hi", "state": {"kind": "paused"}},
        {"id": "bg-3", "command": "true",
         "state": {"kind": "done", "label": "exited(0)", "code": 0, "reason": "exited"}},
    ]);
    let shown = crate::session::restored_bg_jobs(saved);
    assert_eq!(shown[0]["state"]["kind"], "done");
    assert_eq!(shown[0]["state"]["label"], "应用已退出");
    assert_eq!(shown[0]["state"]["reason"], "error");
    assert_eq!(shown[1]["state"]["kind"], "done");
    // An ending that happened before the restart is left alone.
    assert_eq!(shown[2]["state"]["label"], "exited(0)");
    assert_eq!(shown[2]["state"]["reason"], "exited");
    // Nothing behind these entries has a process: the pane must not offer
    // controls or a log tail it cannot honour.
    for job in &shown {
        assert_eq!(job["restored"], true, "{job}");
    }
}

/// A restored id cannot collide with the new process's `bg-1`, and an entry
/// restored once keeps its id through every later restart — or the pane's
/// remove would hit the wrong row.
#[test]
fn restored_ids_are_unique_and_stable() {
    let saved = serde_json::json!([
        {"id": "bg-1", "command": "a", "started_at_ms": 7, "state": {"kind": "running"}},
    ]);
    let once = crate::session::restored_bg_jobs(saved);
    assert_eq!(once[0]["id"], "bg-1@7");
    let twice = crate::session::restored_bg_jobs(serde_json::Value::Array(once.clone()));
    assert_eq!(twice, once);
}

/// The record keeps the most recent entries only.
#[test]
fn a_restored_record_is_capped_to_the_newest() {
    let saved: Vec<serde_json::Value> = (0..80)
        .map(|i| serde_json::json!({"id": format!("bg-{i}"), "started_at_ms": i}))
        .collect();
    let kept = crate::session::restored_bg_jobs(serde_json::Value::Array(saved));
    assert_eq!(kept.len(), 50);
    assert_eq!(kept.last().unwrap()["id"], "bg-79@79");
}

#[test]
fn admitted_before_first_checkpoint_is_not_an_unused_session() {
    let dir = tempfile::tempdir().unwrap();
    let (mut manager, _rx) =
        SessionManager::spawn_at(Some(dir.path().to_path_buf()), test_paths()).unwrap();
    let id = manager.active_id;
    assert!(manager.is_discardable(id));
    let request = husk_store::Receipt {
        client_id: "client".into(),
        request_id: "attempt".into(),
        generation: "previous".into(),
        fingerprint: "sha".into(),
        operation: "prompt".into(),
        turn: "first".into(),
        state: husk_store::RequestState::Accepted,
        input: Some("retained".into()),
    };
    let _live = manager.store.admit_request(id, request.clone()).unwrap();
    assert!(!manager.is_discardable(id));
    manager.new_session().unwrap();
    assert_ne!(manager.active_id, id);
    assert_eq!(
        manager.store.receipt(id, "client", "attempt").unwrap(),
        Some(request)
    );
}

#[test]
fn renamed_and_archived_empty_sessions_are_not_discardable() {
    let dir = tempfile::tempdir().unwrap();
    let (mut mgr, _rx) =
        SessionManager::spawn_at(Some(dir.path().to_path_buf()), test_paths()).unwrap();
    let renamed_id = mgr.active_id;
    assert!(mgr.is_discardable(renamed_id));
    mgr.store.rename(renamed_id, "我的新会话").unwrap();
    assert!(
        !mgr.is_discardable(renamed_id),
        "renamed empty session must not be discarded or block +New"
    );
    mgr.new_session().unwrap();
    let archived_id = mgr.active_id;
    assert_ne!(archived_id, renamed_id);
    mgr.store.set_archived(archived_id, true).unwrap();
    assert!(
        !mgr.is_discardable(archived_id),
        "archived empty session must not be discarded or block +New"
    );
    mgr.new_session().unwrap();
    assert_ne!(mgr.active_id, archived_id);
    assert!(mgr.store.meta(renamed_id).is_some());
    assert!(mgr.store.meta(archived_id).is_some());
}

#[test]
fn switch_workspace_skips_archived_last_active_session() {
    let dir = tempfile::tempdir().unwrap();
    let (mut mgr, _rx) =
        SessionManager::spawn_at(Some(dir.path().to_path_buf()), test_paths()).unwrap();
    let kept = mgr.active_id;
    mgr.store
        .snapshot(kept, &[husk_llm::types::ChatMessage::user("keep")])
        .unwrap();
    mgr.new_session().unwrap();
    let archived = mgr.active_id;
    mgr.store
        .snapshot(archived, &[husk_llm::types::ChatMessage::user("old")])
        .unwrap();
    mgr.store.set_archived(archived, true).unwrap();
    mgr.store.set_last_active(archived).unwrap();

    mgr.switch_workspace(dir.path().to_path_buf()).unwrap();
    assert_eq!(mgr.active_id, kept);
}

#[test]
fn leave_office_parks_live_sessions_and_clears_selection() {
    let dir = tempfile::tempdir().unwrap();
    let (mut mgr, _rx) =
        SessionManager::spawn_at(Some(dir.path().to_path_buf()), test_paths()).unwrap();
    assert!(mgr.leave_office().is_err());
    // Keep the test store isolated while exercising the office identity.
    let office = crate::office::office_root().unwrap();
    mgr.workspace_root = office.clone();
    let id = mgr.active_id;
    mgr.store
        .snapshot(id, &[husk_llm::types::ChatMessage::user("keep")])
        .unwrap();
    mgr.leave_office().unwrap();
    assert!(!mgr.workspace_active);
    assert!(mgr.workspace_root.as_os_str().is_empty());
    assert_eq!(mgr.active_id, 0);
    assert!(mgr.active_store().is_none());
    assert!(mgr.parked[office.to_string_lossy().as_ref()].contains_key(&id));
}

#[test]
fn remove_workspace_discards_an_empty_active_session() {
    let dir = tempfile::tempdir().unwrap();
    let (mut mgr, _rx) =
        SessionManager::spawn_at(Some(dir.path().to_path_buf()), test_paths()).unwrap();
    let empty = mgr.active_id;
    assert!(mgr.is_discardable(empty));
    let root = mgr.workspace_root.to_string_lossy().into_owned();
    let store = mgr.store.clone();
    assert!(mgr.remove_workspace(&root));
    assert!(store.meta(empty).is_none());
}

#[test]
fn delete_session_skips_archived_sessions_when_switching_away() {
    let dir = tempfile::tempdir().unwrap();
    let (mut mgr, _rx) =
        SessionManager::spawn_at(Some(dir.path().to_path_buf()), test_paths()).unwrap();
    let first = mgr.active_id;
    mgr.store
        .snapshot(first, &[husk_llm::types::ChatMessage::user("first")])
        .unwrap();
    mgr.new_session().unwrap();
    let archived = mgr.active_id;
    mgr.store
        .snapshot(archived, &[husk_llm::types::ChatMessage::user("archived")])
        .unwrap();
    mgr.store.set_archived(archived, true).unwrap();
    mgr.new_session().unwrap();
    let deleting = mgr.active_id;
    mgr.store
        .snapshot(deleting, &[husk_llm::types::ChatMessage::user("deleting")])
        .unwrap();

    mgr.delete_session(deleting).unwrap();
    assert_eq!(mgr.active_id, first);
}
