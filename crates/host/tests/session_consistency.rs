use agent_paths::AppPaths;
use agent_testkit::ScriptedProvider;
use husk_host::{
    command::{SessionTarget, UiCommand},
    prefs,
    session::{SessionActor, SessionConfig},
    session_manager::SessionManager,
};
use husk_store::SessionStore;
use std::{
    fs,
    sync::{Arc, Mutex},
};
#[test]
fn shared_managers_and_actor_requests_use_committed_state() {
    let temp = tempfile::tempdir().unwrap();
    let folder = temp.path();
    let root = folder.join("work");
    fs::create_dir_all(&root).unwrap();
    let root = root.canonicalize().unwrap();
    let paths = AppPaths::new(folder.join("config"), folder.join("data"), ".husk");
    fs::create_dir_all(&paths.config_dir).unwrap();
    husk_host::office::init_store(paths.data_dir.clone());
    prefs::set_memory_preferences(Some(true), Some(false)).unwrap();
    let (first, _rx) = SessionManager::spawn_at(Some(root.clone()), paths.clone()).unwrap();
    let (second, mut rx) = SessionManager::spawn_at(Some(root.clone()), paths.clone()).unwrap();
    let id = first.active_id;
    assert_eq!(id, second.active_id);
    let target = SessionTarget {
        root: root.to_string_lossy().into(),
        id,
    };
    let store = SessionStore::open(&root).unwrap();
    let a = Mutex::new(first);
    let b = Mutex::new(second);
    // Each manager has observed an empty queue. Only the first replacement should succeed.
    for (mgr, item) in [(&a, "A"), (&b, "B")] {
        let r = SessionManager::submit(
            mgr,
            &target,
            UiCommand::SetQueued {
                expected: vec![],
                items: vec![item.to_string()],
            },
        );
        assert_eq!(r.is_ok(), item == "A", "{r:?}");
        assert_eq!(store.meta(id).unwrap().queued_prompts, ["A"]);
    }
    // The same two setters used by the desktop settings dispatcher.
    a.lock()
        .unwrap()
        .set_memory_prefs_checked(Some(false), None)
        .unwrap();
    assert!(!prefs::memory_preferences().unwrap().enabled);
    b.lock()
        .unwrap()
        .set_default_prefs(None, None, None, Some(0.7), None, None, None)
        .unwrap();
    b.lock()
        .unwrap()
        .set_default_prefs(None, None, None, None, Some(42), None, None)
        .unwrap();
    b.lock()
        .unwrap()
        .set_default_model(Some("p".into()), Some("m".into()))
        .unwrap();
    prefs::update_defaults(|p| p.sandbox_max_processes = Some(17)).unwrap();
    let patch = serde_json::json!({"sandbox_max_memory_mb":256});
    let limits = husk_host::sandbox_prefs::parse_patch(&patch)
        .unwrap()
        .unwrap();
    prefs::update_defaults(|p| husk_host::sandbox_prefs::merge_patch(p, &patch, limits)).unwrap();
    let saved = prefs::checked_defaults().unwrap();
    assert_eq!(saved.sandbox_max_processes, Some(17));
    assert_eq!(saved.sandbox_max_memory_mb, Some(256));
    assert!(!saved.memory_enabled);
    assert_eq!(saved.compact_at, 0.7);
    assert_eq!(saved.approval_timeout_secs, 42);
    assert_eq!(saved.active_model.as_deref(), Some("m"));
    SessionManager::submit(
        &b,
        &target,
        UiCommand::SetQueued {
            expected: vec!["A".into()],
            items: vec![],
        },
    )
    .unwrap();
    // Simulate a newer journal in the other window and follow the recovery prompt.
    let owner = b.lock().unwrap().active().unwrap().child_owner;
    store
        .snapshot(id, &[husk_llm::types::ChatMessage::user("external turn")])
        .unwrap();
    for pass in 1..=2 {
        SessionManager::submit(
            &b,
            &target,
            UiCommand::Prompt {
                text: "/clear".to_owned(),
            },
        )
        .unwrap();
        let start = std::time::Instant::now();
        loop {
            assert!(start.elapsed().as_secs() < 12, "clear {pass} timed out");
            if let Ok(evt) = rx.try_recv() {
                if let agent_ipc::UiEvent::SystemMessage(s) = evt.event {
                    if s.contains("保存会话失败") || s.contains("会话历史已清空") {
                        assert_eq!(s.contains("保存会话失败"), pass == 1, "{s}");
                        break;
                    }
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        if pass == 1 {
            let db = b.lock().unwrap().active_store().unwrap();
            let ticket = b.lock().unwrap().begin_open();
            SessionManager::finish_open(&b, &db, id, id, ticket, false).unwrap();
            assert_eq!(owner, b.lock().unwrap().active().unwrap().child_owner);
            assert!(SessionManager::submit(
                &b,
                &target,
                UiCommand::Prompt {
                    text: "/clear".into()
                }
            )
            .is_err());
            let copy = b.lock().unwrap().fork_session(id).unwrap();
            assert!(store
                .load_history(copy)
                .unwrap()
                .iter()
                .all(|m| m.content.as_deref() != Some("external turn")));
            let ticket = b.lock().unwrap().begin_open();
            SessionManager::finish_open(&b, &db, id, copy, ticket, true).unwrap();
            let mgr = b.lock().unwrap();
            assert_ne!(owner, mgr.active().unwrap().child_owner);
            assert_eq!(
                store.load_history(id).unwrap()[0].content.as_deref(),
                Some("external turn")
            );
        }
    }
    let provider = Arc::new(ScriptedProvider::new());
    provider.script_text("old provider replied");
    let cfg = || SessionConfig {
        workspace_root: root.clone(),
        paths: paths.clone(),
        provider: provider.clone(),
        provider_name: "old".into(),
        model: "old-model".into(),
        temperature: 0.,
        permission_mode: "default".into(),
        agent_mode: "build".into(),
        track_dirty: false,
        thinking_level: None,
        thinking_level_map: None,
        context_window: None,
        compact_at: None,
        approval_timeout: None,
        question_timeout: None,
        model_input: vec![],
        model_params: None,
        plugins: None,
        queued_prompts: vec![],
        memory_enabled: false,
        memory_distill: false,
    };
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let scenario = async {
        let id = store.next_id().unwrap();
        // Capture the tool list on the wire with a scripted in-process provider.
        use husk_host::browser;
        browser::init(Default::default(), Box::new(|_| {}));
        let mut config = browser::Config::default();
        config.enabled = true;
        config.block_agent = true;
        browser::apply(config.clone()).unwrap();
        let (mut actor, _channels) = SessionActor::spawn_with_id(cfg(), id);
        config.block_agent = false;
        browser::apply(config.clone()).unwrap();
        actor
            .handle(UiCommand::Prompt {
                text: "test after enabling".into(),
            })
            .await;
        let (mut new_actor, _other) = SessionActor::spawn_with_id(cfg(), store.next_id().unwrap());
        provider.script_text("new session replied");
        new_actor
            .handle(UiCommand::Prompt {
                text: "test new session".into(),
            })
            .await;
        config.block_agent = true;
        browser::apply(config).unwrap();
        provider.script_text("disabled");
        new_actor
            .handle(UiCommand::Prompt {
                text: "test after disabling".into(),
            })
            .await;
        let counts: Vec<_> = provider
            .tool_names
            .lock()
            .unwrap()
            .iter()
            .map(|ns| ns.iter().filter(|n| n.starts_with("browser_")).count())
            .collect();
        assert!(counts[0] > 0);
        assert_eq!(counts, [counts[0], counts[0], 0]);
        provider.calls.lock().unwrap().clear();
        provider.script_text("old provider replied");

        // A broken config during a picker change must not redirect the next prompt.
        fs::write(paths.config_dir.join("config.toml"), "broken = [").unwrap();
        actor
            .handle(UiCommand::SetModel {
                provider: "new".into(),
                model: "new-model".into(),
            })
            .await;
        actor
            .handle(UiCommand::Prompt {
                text: "local only".into(),
            })
            .await;
        assert_eq!(store.meta(id).unwrap().provider.as_deref(), Some("old"));
        assert_eq!(provider.calls.lock().unwrap()[0].0, "old-model");
    };
    runtime.block_on(scenario);
}

#[test]
fn queue_claim_is_exclusive_and_interruption_needs_review() {
    use husk_store::QueueEdit;
    let dir = tempfile::tempdir().unwrap();
    let store = SessionStore::open(dir.path()).unwrap();
    let id = store.next_id().unwrap();
    let append = || {
        store
            .edit_queue(id, QueueEdit::Append("same".into()))
            .unwrap()
    };
    let first = append();
    let second = append();
    assert_eq!(second.items, ["same", "same"]);
    let claim = || {
        store
            .edit_queue(id, QueueEdit::Claim { history: 0 })
            .unwrap()
            .lease
    };
    let lease = claim().unwrap();
    let token = lease.claim.id;
    assert!(store.interrupted_queue(id).unwrap().is_none());
    assert!(store.acknowledge_interrupted(id, token).is_err());
    assert!(claim().is_none());
    assert!(
        store
            .edit_queue(
                id,
                QueueEdit::Replace {
                    expected: first.items,
                    revision: Some(first.revision),
                    items: vec![]
                }
            )
            .unwrap()
            .conflict
    );
    drop(lease);
    assert_eq!(store.interrupted_queue(id).unwrap().unwrap().text, "same");
    assert!(claim().is_none());
    store.acknowledge_interrupted(id, token).unwrap();
    let next = claim().unwrap();
    assert_ne!(next.claim.id, token);
    store.finish_queue(next).unwrap();
    assert!(store.meta(id).unwrap().queue_claim.is_none());
}

husk_store::isolate_test_storage!();
