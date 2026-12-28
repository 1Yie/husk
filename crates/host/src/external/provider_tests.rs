use super::*;
use crate::external::{change_counter, system, EditorActor, EditorHistory, NoticeKind, UiSink};
use agent_testkit::ScriptedProvider;
use husk_llm::{AppConfig, ModelCost, ToolCall};
use husk_store::{SessionCost, SessionStore, SessionUsage};
use std::sync::atomic::{AtomicBool, Ordering};
use tokio::sync::watch;

#[test]
fn editor_threshold_follows_published_changes_during_the_initial_read() {
    let registry = Mutex::new(Thresholds::default());
    let first = Arc::new(RwLock::new(0.8));
    let second = Arc::new(RwLock::new(0.8));
    subscribe(&registry, first.clone(), || Some(0.7));
    assert_eq!(*first.read().unwrap(), 0.7);
    subscribe(&registry, second.clone(), || {
        publish(&registry, 0.9);
        Some(0.7)
    });
    assert_eq!(*first.read().unwrap(), 0.9);
    assert_eq!(*second.read().unwrap(), 0.9);
    drop(first);
    publish(&registry, 0.75);
    assert_eq!(*second.read().unwrap(), 0.75);
    assert_eq!(registry.lock().unwrap().slots.len(), 1);
}

/// Cancel once the first projected request reaches the provider. The recovery
/// draft must still have the full transcript at that point.
#[derive(Default)]
struct Interrupt {
    cancel: Arc<AtomicBool>,
    request: Mutex<Vec<ChatMessage>>,
}

#[async_trait::async_trait]
impl LlmProvider for Interrupt {
    fn id(&self) -> &'static str {
        "text-only"
    }

    fn native_tool_calls(&self) -> bool {
        false
    }

    async fn chat_stream(
        &self,
        _: &str,
        messages: &[ChatMessage],
        _: Option<serde_json::Value>,
        _: f32,
        _: Option<&str>,
        _: &ModelParams,
    ) -> anyhow::Result<BoxStream<StreamChunk>> {
        *self.request.lock().unwrap() = messages.to_vec();
        self.cancel.store(true, Ordering::Release);
        Ok(Box::pin(futures::stream::pending()))
    }
}

#[tokio::test]
async fn editor_compaction_keeps_canonical_history_through_cancel_and_resume() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let store = Arc::new(SessionStore::open_at(root, &root.join("database")).unwrap());
    let mut journal = EditorHistory {
        changes: change_counter(root),
        workspace: root.into(),
        lease: None,
        store: store.clone(),
        id: None,
        revision: 0,
        model: ("local".into(), "first".into()),
    };
    let mut call = ChatMessage::assistant("");
    call.tool_calls = Some(vec![ToolCall {
        id: "call-1".into(),
        name: "read".into(),
        arguments: "{}".into(),
    }]);
    let history = vec![
        system("build"),
        ChatMessage::user("keep the original"),
        ChatMessage::assistant("甲".repeat(7400)),
        ChatMessage::user("earlier work"),
        ChatMessage::assistant("乙".repeat(7400)),
        ChatMessage::user("inspect"),
        call,
        ChatMessage::tool_result("call-1", "evidence"),
        ChatMessage::assistant("checked"),
    ];
    let prior = SessionUsage {
        prompt: 14_000,
        completion: 10,
        context_window: 48_000,
        session_cost: Some(SessionCost {
            total: Some(0.125),
            partial: false,
        }),
        ..Default::default()
    };
    journal
        .save_with_usage(&history, "build", None, Some(prior))
        .unwrap();
    let id = journal.id.unwrap();
    let (sink, rx) = UiSink::channel();
    let (forward, events) = UiSink::channel();
    let checkpoint =
        TurnCheckpoint::new(store.clone(), journal.revision, sink.clone(), rx, forward);
    let model = ModelConfig {
        id: "second".into(),
        context_window: Some(20_000),
        cost: Some(ModelCost {
            input: Some(125.),
            output: Some(250.),
            ..Default::default()
        }),
        ..Default::default()
    };
    checkpoint.set_cost_config(Some(Arc::new(AppConfig {
        providers: [(
            "local".into(),
            ProviderConfig {
                models: vec![model.clone().into()],
                ..Default::default()
            },
        )]
        .into(),
        ..Default::default()
    })));
    let initial = Arc::new(ScriptedProvider::new());
    let mut engine = EditorModel::new(
        &checkpoint,
        ModelConfig {
            id: "first".into(),
            context_window: Some(48_000),
            ..Default::default()
        },
        initial.clone(),
        initial.clone(),
    )
    .engine(ToolRegistry::new(), ToolCtx::new());
    let summary = Arc::new(ScriptedProvider::new());
    summary.push_script(vec![
        StreamChunk::ContentDelta("brief note".into()),
        StreamChunk::Done {
            prompt_tokens: Some(1000),
            completion_tokens: Some(0),
            cached_tokens: None,
        },
    ]);
    let interrupted = Arc::new(Interrupt::default());
    let compactor = checkpoint.wrap_compaction(summary.clone(), "local".into(), Arc::default());
    EditorModel::new(
        &checkpoint,
        model.clone(),
        interrupted.clone(),
        compactor.clone(),
    )
    .select(&mut engine);
    journal.model.1 = model.id.clone();
    let mut actor = EditorActor {
        engine,
        history,
        journal,
        checkpoint,
        sink,
        events,
        mode: "build".into(),
        stopped: false,
    };
    // 74% is above the live preference but below the default 80%.
    actor.engine.set_compact_at(0.7);
    let gate = crate::admission::Admission::default();
    let (signal, rx) = watch::channel(());
    let result = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        actor.run(
            "next".into(),
            Arc::new(gate.enter().unwrap()),
            interrupted.cancel.clone(),
            rx,
            |_| true,
        ),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(result.is_none());
    assert!(initial.calls.lock().unwrap().is_empty());
    assert_eq!(summary.calls.lock().unwrap()[0].0, "second");
    {
        let wire = interrupted.request.lock().unwrap();
        assert!(!wire
            .iter()
            .any(|m| m.content.as_deref() == Some("keep the original")));
        assert!(wire
            .iter()
            .any(|m| m.notice == Some(NoticeKind::CompactedMemory)));
        assert!(wire.iter().all(|m| m.tool_calls.is_none()));
        assert!(wire.iter().any(|m| m
            .content
            .as_deref()
            .is_some_and(|v| v.contains("[call: read({})]"))));
    }
    let check_history = || {
        let saved = store.load_history_checked(id).unwrap().unwrap();
        assert_eq!(saved[0].content.as_deref(), Some("keep the original"));
        assert!(saved.iter().any(|m| m
            .tool_calls
            .iter()
            .flatten()
            .any(|call| call.id == "call-1")));
        let marker = saved
            .iter()
            .find(|m| m.notice == Some(NoticeKind::Compacted))
            .unwrap();
        let data: serde_json::Value =
            serde_json::from_str(marker.content.as_deref().unwrap()).unwrap();
        assert_eq!(data["context_window"], 20_000);
        data["after_tokens"].as_u64().unwrap() as u32
    };
    let usage = store.meta(id).unwrap().usage.unwrap();
    assert_eq!(usage.compacted_prompt, Some(check_history()));
    assert_eq!(usage.session_cost.unwrap().total, Some(0.25));
    let resumed = Arc::new(ScriptedProvider::new());
    resumed.push_script(vec![
        StreamChunk::ContentDelta("done".into()),
        StreamChunk::Done {
            prompt_tokens: Some(1000),
            completion_tokens: Some(500),
            cached_tokens: None,
        },
    ]);
    EditorModel::new(&actor.checkpoint, model, resumed, compactor).select(&mut actor.engine);
    let result = actor
        .run(
            "continue".into(),
            Arc::new(gate.enter().unwrap()),
            Arc::default(),
            signal.subscribe(),
            |_| true,
        )
        .await
        .unwrap();
    assert_eq!(result.as_deref(), Some("done"));
    check_history();
    let usage = store.meta(id).unwrap().usage.unwrap();
    assert_eq!(usage.compacted_prompt, None);
    assert_eq!(usage.session_cost.unwrap().total, Some(0.5));
}

#[tokio::test]
async fn editor_wire_rejects_oversized_current_task_before_dispatch() {
    let inner = Arc::new(ScriptedProvider::new());
    let provider = EditorRequest {
        inner: inner.clone(),
        window: 1_000,
        images: false,
    };
    let mut params = ModelParams::EMPTY;
    params.max_tokens = Some(500);
    let input = [
        ChatMessage::system("editor"),
        ChatMessage::user("x".repeat(2500)),
    ];
    let result = provider
        .chat_stream("m", &input, None, 0., None, &params)
        .await;
    assert!(result.is_err());
    assert!(inner.calls.lock().unwrap().is_empty());
}
