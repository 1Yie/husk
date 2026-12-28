use super::*;

fn fixture() -> (tempfile::TempDir, SessionManager) {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("workspace");
    std::fs::create_dir_all(&root).unwrap();
    let paths = AppPaths::new(
        temp.path().join("config"),
        temp.path().join("data"),
        ".husk",
    );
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
models = [
  { id = "a", fastMode = { mode = "priority" }, ultraFastMode = { mode = "model", model = "rapid" } },
  { id = "b", fastMode = { mode = "speed" } },
  { id = "plain" },
  { id = "ultra", ultra_fast_mode = { mode = "speed" } },
  { id = "overridden" },
]
[providers.test.modelOverrides.overridden.fastMode]
mode = "custom"
params = { gateway = "fast" }
"#,
    )
    .unwrap();
    let (manager, _events) = SessionManager::spawn_at(Some(root), paths).unwrap();
    (temp, manager)
}

#[test]
fn fast_capability_is_explicit_effective_and_legacy_state_defaults_off() {
    let (_temp, mut manager) = fixture();
    let info = manager.model_info();
    assert_eq!(info.active_fast_mode, FastTier::Off);
    let ultra = info.models.iter().find(|m| m.model == "ultra").unwrap();
    assert!(ultra.supports_ultra_fast_mode && !ultra.supports_fast_mode);
    assert!(
        info.models
            .iter()
            .find(|m| m.model == "a")
            .unwrap()
            .supports_ultra_fast_mode
    );
    for id in ["a", "b", "overridden"] {
        assert!(
            info.models
                .iter()
                .find(|m| m.model == id)
                .unwrap()
                .supports_fast_mode,
            "{id}"
        );
    }
    assert!(
        !info
            .models
            .iter()
            .find(|m| m.model == "plain")
            .unwrap()
            .supports_fast_mode
    );
    assert_eq!(
        crate::session::read_fast_mode(&manager.store, manager.active_id),
        FastTier::Off
    );
}

#[test]
fn ultra_fast_never_downgrades_to_another_paid_profile() {
    let (_temp, mut manager) = fixture();
    let id = manager.active_id;
    for (bytes, tier) in [
        (b"true".as_slice(), FastTier::Fast),
        (b"false".as_slice(), FastTier::Off),
    ] {
        manager
            .store
            .write_state(id, "husk:fast_mode", bytes)
            .unwrap();
        assert_eq!(crate::session::read_fast_mode(&manager.store, id), tier);
    }
    assert_eq!(
        manager.set_fast_mode(None, None, FastTier::UltraFast),
        Ok(FastTier::UltraFast)
    );
    let model = manager.active().unwrap().model.clone();
    *model.write().unwrap() = ("test".into(), "ultra".into());
    let info = manager.model_info();
    assert_eq!(info.active_model, "ultra");
    assert_eq!(info.active_fast_mode, FastTier::UltraFast);
    *model.write().unwrap() = ("test".into(), "b".into());
    let info = manager.model_info();
    assert_eq!(info.active_model, "b");
    assert_eq!(info.active_fast_mode, FastTier::Off);
    assert_eq!(
        crate::session::read_fast_mode(&manager.store, id),
        FastTier::Off
    );
    assert_eq!(
        manager.set_fast_mode(None, None, FastTier::UltraFast),
        Ok(FastTier::Off)
    );
}

#[test]
fn busy_actor_ack_is_durable_and_does_not_wait_for_the_command_pump() {
    let (_temp, mut manager) = fixture();
    let id = manager.active_id;
    let (tx, mut rx) = tokio::sync::mpsc::channel(1);
    let handle = manager.handles.get_mut(&id).unwrap();
    handle.cmd_tx = tx;
    handle.running = true;
    assert_eq!(
        manager.set_fast_mode(Some(id), None, FastTier::Fast),
        Ok(FastTier::Fast)
    );
    assert_eq!(
        crate::session::read_fast_mode(&manager.store, id),
        FastTier::Fast
    );
    assert_eq!(manager.model_info().active_fast_mode, FastTier::Fast);
    // Full queue: never ACK a preference the actor cannot be woken for.
    assert!(manager
        .set_fast_mode(Some(id), None, FastTier::Off)
        .is_err());
    assert_eq!(
        crate::session::read_fast_mode(&manager.store, id),
        FastTier::Fast
    );
    assert!(matches!(
        rx.try_recv().unwrap(),
        crate::command::UiCommand::Internal(crate::command::Internal::SetFastMode)
    ));
}

#[test]
fn fast_toggle_reopens_forks_and_stays_session_and_workspace_scoped() {
    let (temp, mut manager) = fixture();
    let source = manager.active_id;
    let root = manager.workspace_root.to_string_lossy().into_owned();
    manager
        .store
        .snapshot(
            source,
            &[husk_llm::types::ChatMessage::user("retain source")],
        )
        .unwrap();
    assert_eq!(
        manager.set_fast_mode(Some(source), Some(&root), FastTier::UltraFast),
        Ok(FastTier::UltraFast)
    );
    let fork = manager.fork_session(source).unwrap();
    assert_ne!(fork, source);
    assert_eq!(manager.model_info().active_fast_mode, FastTier::UltraFast);
    assert_eq!(
        crate::session::read_fast_mode(&manager.store, fork),
        FastTier::UltraFast
    );
    manager.new_session().unwrap();
    let fresh = manager.active_id;
    assert_eq!(manager.model_info().active_fast_mode, FastTier::Off);
    assert!(manager
        .set_fast_mode(Some(source), Some(&root), FastTier::Off)
        .is_err());
    assert_eq!(
        crate::session::read_fast_mode(&manager.store, fresh),
        FastTier::Off
    );
    manager.open_session(source).unwrap();
    if let Some(handle) = manager.handles.remove(&source) {
        handle.shutdown.notify_one();
    }
    manager.open_session(source).unwrap();
    assert_eq!(
        manager.model_info().active_fast_mode,
        FastTier::UltraFast,
        "reopened actor restores the durable tier"
    );
    let other = temp.path().join("other");
    std::fs::create_dir_all(&other).unwrap();
    manager.switch_workspace(other).unwrap();
    let active = manager.active_id;
    assert_eq!(manager.model_info().active_fast_mode, FastTier::Off);
    assert!(manager
        .set_fast_mode(Some(active), Some(&root), FastTier::UltraFast)
        .is_err());
    assert_eq!(
        crate::session::read_fast_mode(&manager.store, active),
        FastTier::Off
    );
    manager
        .switch_workspace(std::path::PathBuf::from(root))
        .unwrap();
    manager.open_session(source).unwrap();
    assert_eq!(manager.model_info().active_fast_mode, FastTier::UltraFast);
}

#[test]
fn enabled_fast_mode_keeps_an_empty_session_reopenable() {
    let (_temp, mut manager) = fixture();
    let source = manager.active_id;
    assert_eq!(
        manager.set_fast_mode(Some(source), None, FastTier::Fast),
        Ok(FastTier::Fast)
    );
    manager.new_session().unwrap();
    assert_eq!(manager.model_info().active_fast_mode, FastTier::Off);
    assert!(manager.store.meta(source).is_some());
    manager.open_session(source).unwrap();
    assert_eq!(manager.model_info().active_fast_mode, FastTier::Fast);
}

#[test]
fn manager_model_and_config_changes_normalize_without_reenabling() {
    let (_temp, mut manager) = fixture();
    assert_eq!(
        manager.set_fast_mode(None, None, FastTier::Fast),
        Ok(FastTier::Fast)
    );
    manager.set_model("test".into(), "b".into());
    assert_eq!(
        *manager.active().unwrap().fast_mode.read().unwrap(),
        FastTier::Fast
    );
    manager.set_model("test".into(), "plain".into());
    assert_eq!(
        *manager.active().unwrap().fast_mode.read().unwrap(),
        FastTier::Off
    );
    assert_eq!(
        crate::session::read_fast_mode(&manager.store, manager.active_id),
        FastTier::Off
    );
    manager.set_model("test".into(), "a".into());
    assert_eq!(manager.model_info().active_fast_mode, FastTier::Off);
    assert_eq!(
        manager.set_fast_mode(None, None, FastTier::Fast),
        Ok(FastTier::Fast)
    );
    let mut cfg = manager.provider_cfg.clone();
    cfg.providers.clear();
    manager.apply_loaded_config(cfg);
    assert_eq!(
        *manager.active().unwrap().fast_mode.read().unwrap(),
        FastTier::Off
    );
    assert_eq!(
        crate::session::read_fast_mode(&manager.store, manager.active_id),
        FastTier::Off
    );
}
