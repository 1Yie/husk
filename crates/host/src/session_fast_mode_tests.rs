use super::*;
use std::collections::HashMap;

fn fixture() -> (tempfile::TempDir, agent_paths::AppPaths, SessionActor) {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("workspace");
    std::fs::create_dir_all(&root).unwrap();
    let paths = agent_paths::AppPaths::new(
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
]
"#,
    )
    .unwrap();
    let store = husk_store::SessionStore::open(&root).unwrap();
    store
        .upsert_meta(husk_store::SessionMeta {
            id: 71,
            ..Default::default()
        })
        .unwrap();
    let cfg = SessionConfig {
        workspace_root: root.clone(),
        paths: paths.clone(),
        provider: Arc::new(agent_testkit::ScriptedProvider::new()),
        model: "a".into(),
        provider_name: "test".into(),
        temperature: 0.0,
        permission_mode: "default".into(),
        agent_mode: "build".into(),
        thinking_level: Some("xhigh".into()),
        thinking_level_map: Some(HashMap::from([
            ("medium".into(), Some("medium".into())),
            ("xhigh".into(), Some("xhigh".into())),
        ])),
        track_dirty: false,
        context_window: None,
        compact_at: None,
        approval_timeout: None,
        question_timeout: None,
        model_input: Vec::new(),
        model_params: None,
        memory_enabled: false,
        memory_distill: false,
        queued_prompts: Vec::new(),
        plugins: None,
    };
    let (actor, _channels) = SessionActor::spawn_with_id(cfg, 71);
    (temp, paths, actor)
}

#[tokio::test]
async fn slash_model_validates_the_target_before_disabling_routing() {
    let (_dir, _paths, mut actor) = fixture();
    *actor.orch.mode.write().unwrap() = crate::orch::Mode::On;
    for text in ["/model missing/b", "/model test/missing", "/model test"] {
        actor.handle(UiCommand::Prompt { text: text.into() }).await;
        assert_eq!(actor.model, "a");
        assert_eq!(actor.provider_name, "test");
        assert!(actor.orch.active());
    }
    actor
        .handle(UiCommand::Prompt {
            text: "/model test/b".into(),
        })
        .await;
    assert_eq!(actor.model, "b");
    assert!(!actor.orch.active());
}

#[tokio::test]
async fn a_preference_refresh_does_not_republish_the_previous_model() {
    let (_temp, _paths, mut actor) = fixture();
    *actor.fast_mode_writer().write().unwrap() = FastTier::Fast;
    // A preference wakeup is not a new model selection.
    *actor.model_slot.write().unwrap() = ("test".into(), "b".into());
    actor
        .handle(UiCommand::Internal(crate::command::Internal::SetFastMode))
        .await;
    assert_eq!(actor.applied_fast_mode, FastTier::Fast);
    assert_eq!(actor.model_slot.read().unwrap().1, "b");
}

#[tokio::test]
async fn legacy_restore_defaults_off_and_supported_model_switch_preserves_preference() {
    let (_temp, _paths, mut actor) = fixture();
    assert_eq!(*actor.fast_mode_writer().read().unwrap(), FastTier::Off);
    assert_eq!(actor.applied_fast_mode, FastTier::Off);
    // Manager's durable-accept seam: the command only wakes the pump.
    write_fast_mode(actor.store.as_ref().unwrap(), 71, FastTier::Fast).unwrap();
    *actor.fast_mode_writer().write().unwrap() = FastTier::Fast;
    actor
        .handle(UiCommand::Internal(crate::command::Internal::SetFastMode))
        .await;
    assert_eq!(actor.applied_fast_mode, FastTier::Fast);
    actor
        .handle(UiCommand::SetModel {
            provider: "test".into(),
            model: "b".into(),
        })
        .await;
    assert_eq!(actor.applied_fast_mode, FastTier::Fast);
    assert_eq!(
        read_fast_mode(actor.store.as_ref().unwrap(), 71),
        FastTier::Fast
    );
    actor
        .handle(UiCommand::SetModel {
            provider: "test".into(),
            model: "plain".into(),
        })
        .await;
    assert_eq!(actor.applied_fast_mode, FastTier::Off);
    assert_eq!(*actor.fast_mode_writer().read().unwrap(), FastTier::Off);
    assert_eq!(
        read_fast_mode(actor.store.as_ref().unwrap(), 71),
        FastTier::Off
    );
    actor
        .handle(UiCommand::SetModel {
            provider: "test".into(),
            model: "a".into(),
        })
        .await;
    assert_eq!(
        actor.applied_fast_mode,
        FastTier::Off,
        "an unsupported hop must not silently re-enable Fast"
    );
}

#[tokio::test]
async fn reload_removing_capability_clears_live_and_persisted_fast_mode() {
    let (_temp, paths, mut actor) = fixture();
    *actor.fast_mode_writer().write().unwrap() = FastTier::UltraFast;
    write_fast_mode(actor.store.as_ref().unwrap(), 71, FastTier::UltraFast).unwrap();
    actor
        .handle(UiCommand::Internal(crate::command::Internal::SetFastMode))
        .await;
    let config = paths.config_dir.join("config.toml");
    let without_fast = std::fs::read_to_string(&config).unwrap().replace(
        r#", ultraFastMode = { mode = "model", model = "rapid" }"#,
        "",
    );
    std::fs::write(config, without_fast).unwrap();
    actor.handle(UiCommand::ReloadModel).await;
    assert_eq!(actor.applied_fast_mode, FastTier::Off);
    assert_eq!(*actor.fast_mode_writer().read().unwrap(), FastTier::Off);
    assert_eq!(
        read_fast_mode(actor.store.as_ref().unwrap(), 71),
        FastTier::Off
    );
}
