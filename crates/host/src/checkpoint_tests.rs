use super::*;
use fs2::FileExt as _;
use std::fs::OpenOptions;
use std::sync::atomic::AtomicBool;

fn setup() -> (
    tempfile::TempDir,
    Arc<SessionStore>,
    Arc<TurnCheckpoint>,
    UiReceiver,
) {
    let dir = tempfile::tempdir().unwrap();
    let database = dir.path().join("database");
    let store = Arc::new(SessionStore::open_at(dir.path(), &database).unwrap());
    let (ui, events) = UiSink::channel();
    let (forward, output) = UiSink::channel();
    let checkpoint = TurnCheckpoint::new(store.clone(), 0, ui, events, forward);
    checkpoint.start();
    (dir, store, checkpoint, output)
}

fn meta() -> SessionMeta {
    SessionMeta {
        id: 1,
        title: "task".into(),
        ..Default::default()
    }
}

fn call(id: &str, arguments: &str) -> ToolCall {
    ToolCall {
        id: id.into(),
        name: "read".into(),
        arguments: arguments.into(),
    }
}

#[test]
fn recovery_rows_keep_the_source_timestamp_on_meter_only_flushes() {
    let mut row = ChatMessage::assistant("draft");
    row.ts = Some(42);
    row.tool_calls = Some(vec![call("pending", "{}")]);
    let (saved, synthetic) = recovery_history(&[row]);
    assert_eq!(synthetic, [1, 2]);
    for index in synthetic {
        assert_eq!(saved[index].ts, Some(42));
    }
}

fn priced_app(input: f64) -> Arc<husk_llm::AppConfig> {
    use husk_llm::{AppConfig, ModelConfig, ModelCost, ProviderConfig};
    let model = ModelConfig {
        id: "m".into(),
        cost: Some(ModelCost {
            input: Some(input),
            output: Some(250.),
            tiers: vec![husk_llm::config::CostTier {
                input_tokens_above: 1000,
                input: Some(200.),
                cache_read: Some(50.),
                cache_write: Some(300.),
                ..Default::default()
            }],
            ..Default::default()
        }),
        ..Default::default()
    };
    Arc::new(AppConfig {
        providers: [(
            "priced".into(),
            ProviderConfig {
                models: vec![model.into()],
                ..Default::default()
            },
        )]
        .into(),
        ..Default::default()
    })
}

#[tokio::test]
async fn costs_survive_recovery_and_use_each_requests_tier_cache_and_deployment() {
    use husk_store::SessionCost;
    let (_dir, store, checkpoint, mut events) = setup();
    let system = [ChatMessage::system("system")];
    let observer = Arc::new(husk_llm::UsageObserver::default());
    checkpoint.set_usage_observer(observer.clone());
    checkpoint.set_cost_config(Some(priced_app(125.)));
    checkpoint.begin(&system, "task", meta(), 0, 16_000);
    // Exactly the threshold, no explicit cache rates: all input uses $125/M.
    observer.set_cache_write(150);
    checkpoint.record_usage(
        checkpoint.generation(),
        Some("priced"),
        "m",
        Some((1000, 500, 300)),
        &Purpose::Foreground,
    );
    // The second request crosses the threshold. 500 fresh, 500 cached,
    // 500 written and 900 generated cost 0.1 + 0.025 + 0.15 + 0.225.
    observer.set_cache_write(500);
    checkpoint.record_usage(
        checkpoint.generation(),
        Some("priced"),
        "m",
        Some((1500, 900, 500)),
        &Purpose::Foreground,
    );
    checkpoint.drain().await;
    let mut amounts = vec![];
    while let Some(event) = events.try_recv() {
        if let agent_ipc::UiEvent::Custom { kind, payload } = event {
            if kind == "husk:session_cost" {
                amounts.push(payload["total"].as_f64().unwrap());
            }
        }
    }
    assert_eq!(amounts, [0.25, 0.75]);
    let saved = store.meta(1).unwrap();
    let sample = saved.usage.as_ref().unwrap();
    assert_eq!((sample.prompt, sample.cache_write), (1500, 500));
    assert_eq!(
        sample.session_cost,
        Some(SessionCost {
            total: Some(0.75),
            partial: false
        })
    );
    let revision = checkpoint.revision();
    checkpoint.end(&system).await;
    let (ui, events) = UiSink::channel();
    let (forward, _output) = UiSink::channel();
    let reopened = TurnCheckpoint::new(store, revision, ui, events, forward);
    reopened.set_cost_config(Some(priced_app(500.)));
    reopened.begin(&system, "next", saved, 0, 16_000);
    // Same model id at a different, unpriced provider must never borrow rates.
    reopened.record_usage(
        reopened.generation(),
        Some("unpriced"),
        "m",
        Some((500, 0, 0)),
        &Purpose::Foreground,
    );
    reopened.record_usage(
        reopened.generation(),
        Some("priced"),
        "m",
        Some((500, 0, 0)),
        &Purpose::Foreground,
    );
    reopened.record_usage(
        reopened.generation(),
        Some("priced"),
        "m",
        Some((0, 0, 0)),
        &Purpose::Foreground,
    );
    reopened.drain().await;
    let sample = reopened.latest_usage().unwrap();
    assert_eq!(sample.prompt, 500);
    assert_eq!(
        sample.session_cost,
        Some(SessionCost {
            total: Some(1.),
            partial: true
        })
    );
}

#[tokio::test]
async fn dropped_output_marks_a_gap_but_never_carries_over_to_the_next_turn() {
    use futures::StreamExt;
    use husk_store::{SessionCost, SessionUsage};
    let (_dir, store, checkpoint, _events) = setup();
    let system = [ChatMessage::system("system")];
    let mut initial = meta();
    let known = SessionCost {
        total: Some(1.25),
        partial: false,
    };
    initial.usage = Some(SessionUsage {
        prompt: 500,
        session_cost: Some(known),
        ..Default::default()
    });
    checkpoint.begin(&system, "task", initial.clone(), 0, 16_000);
    let output = || {
        checkpoint.meter_stream(
            Box::pin(futures::stream::iter([Ok(StreamChunk::ContentDelta(
                "partial".into(),
            ))])),
            checkpoint.generation(),
            None,
            "m",
            Purpose::Routed(16_000),
        )
    };
    let mut cancelled = output();
    cancelled.next().await.unwrap().unwrap();
    drop(cancelled);
    checkpoint.drain().await;
    let sample = store.meta(1).unwrap().usage.unwrap();
    assert_eq!(sample.prompt, 500);
    assert_eq!(
        sample.session_cost,
        Some(SessionCost {
            partial: true,
            ..known
        })
    );

    let mut stale = output();
    stale.next().await.unwrap().unwrap();
    checkpoint.end(&system).await;
    checkpoint.begin(&system, "new", initial, 0, 16_000);
    drop(stale);
    checkpoint.drain().await;
    assert_eq!(
        store.meta(1).unwrap().usage.unwrap().session_cost,
        Some(known)
    );
}

#[tokio::test]
async fn pre_meter_editor_history_is_partial_even_without_a_token_sample() {
    let (_dir, _store, checkpoint, _events) = setup();
    let mut legacy = meta();
    legacy.runs = Some(2);
    checkpoint.set_cost_config(Some(priced_app(125.)));
    checkpoint.begin(&[], "again", legacy, 0, 16_000);
    checkpoint.record_usage(
        checkpoint.generation(),
        Some("priced"),
        "m",
        Some((1000, 500, 0)),
        &Purpose::Foreground,
    );
    checkpoint.drain().await;
    assert_eq!(
        checkpoint.latest_usage().unwrap().session_cost,
        Some(husk_store::SessionCost {
            total: Some(0.25),
            partial: true
        })
    );
}

#[tokio::test]
async fn interrupted_fallback_is_charged_once_and_legacy_cost_is_incomplete() {
    use futures::StreamExt;
    let (_dir, store, checkpoint, _events) = setup();
    let system = ChatMessage::system("system");
    let mut legacy = meta();
    legacy.provider = Some("original".into());
    legacy.usage = Some(husk_store::SessionUsage {
        prompt: 999,
        ..Default::default()
    });
    checkpoint.set_cost_config(Some(priced_app(125.)));
    checkpoint.begin(std::slice::from_ref(&system), "task", legacy, 0, 16_000);
    let scripted = Arc::new(agent_testkit::ScriptedProvider::new());
    scripted.push_script(vec![
        StreamChunk::Interrupted {
            reason: "interrupted".into(),
            prompt_tokens: Some(1000),
            completion_tokens: Some(500),
            cached_tokens: None,
        },
        StreamChunk::Done {
            prompt_tokens: Some(1000),
            completion_tokens: Some(500),
            cached_tokens: None,
        },
    ]);
    let provider = checkpoint.wrap_recovery_as(scripted, Some("priced".into()));
    let mut stream = provider
        .chat_stream(
            "m",
            &[system, ChatMessage::user("task")],
            None,
            0.,
            None,
            &ModelParams::EMPTY,
        )
        .await
        .unwrap();
    while let Some(chunk) = stream.next().await {
        chunk.unwrap();
    }
    checkpoint.drain().await;
    let usage = store.meta(1).unwrap().usage.unwrap();
    assert_eq!(usage.provider.as_deref(), Some("priced"));
    assert_eq!(
        usage.session_cost,
        Some(husk_store::SessionCost {
            total: Some(0.25),
            partial: true
        })
    );
}

#[tokio::test]
async fn recovery_only_stamps_new_compaction_markers() {
    let (_dir, store, checkpoint, _output) = setup();
    let old = ChatMessage::compaction(900, 100, 2, true);
    let mut history = vec![ChatMessage::system("system"), old.clone()];
    checkpoint.begin(&history, "task", meta(), 1, 16_000);
    history.extend([
        ChatMessage::user("task"),
        ChatMessage::compaction(14000, 8000, 6, false),
    ]);
    checkpoint.record_canonical(&history);
    checkpoint.flush().await;
    let restored = store.load_history(1).unwrap();
    assert_eq!(restored[1].content, old.content);
    let data: serde_json::Value =
        serde_json::from_str(restored[3].content.as_deref().unwrap()).unwrap();
    assert_eq!(data["context_window"], 16_000);
    assert_eq!(data["after_tokens"], 8000);
}

#[tokio::test]
async fn tool_images_follow_the_current_result_once_including_turn_end() {
    let (_dir, _store, checkpoint, mut output) = setup();
    let system = ChatMessage::system("system");
    checkpoint.begin(std::slice::from_ref(&system), "task", meta(), 0, 16000);
    let mut history = vec![system, ChatMessage::user("task")];
    let mut ask = ChatMessage::assistant("");
    ask.tool_calls = Some(vec![call("same", "{}")]);
    let image = |name: &str| {
        ChatMessage::tool_result("same", "result").tool_result_with_images(vec![
            husk_llm::types::ImageRef::for_path(name.into()).unwrap(),
        ])
    };
    let first = image("one.png");
    history.extend([ask.clone(), first.clone()]);
    checkpoint.record_canonical(&history);
    checkpoint.record_canonical(&history);
    history.extend([ask.clone(), first]);
    checkpoint.record_canonical(&history);
    history.extend([ask, image("two.png")]);
    checkpoint.end(&history).await;
    checkpoint.drain().await;
    let mut paths = Vec::new();
    while let Some(event) = output.try_recv() {
        if let agent_ipc::UiEvent::Custom { kind, payload } = event {
            if kind == "tool.images" {
                assert_eq!(payload["call_id"], "same");
                paths.push(payload["images"][0]["path"].as_str().unwrap().to_owned());
            }
        }
    }
    assert_eq!(paths, ["one.png", "one.png", "two.png"]);
}

#[tokio::test]
async fn live_display_hides_recovery_only_rows_until_the_turn_commits() {
    let (_dir, store, checkpoint, _output) = setup();
    let mut assistant = ChatMessage::assistant("");
    assistant.tool_calls = Some(vec![call("pending", "{}")]);
    checkpoint.begin(
        &[ChatMessage::system("system"), assistant],
        "task",
        meta(),
        0,
        16000,
    );
    checkpoint.drain().await;

    // The resumed engine needs a paired result and the interrupted notice.
    let stored = store.load_history(1).unwrap();
    assert!(stored
        .iter()
        .any(|m| m.tool_call_id.as_deref() == Some("pending") && m.is_error == Some(true)));
    assert!(stored
        .iter()
        .any(|m| m.content.as_deref() == Some(INTERRUPTED_TURN)));

    // The live trace must show only the draft — no synthetic recovery rows.
    let (page, total, _, _) = store.load_history_page(1, None, 50).unwrap();
    // system + assistant + the prompt `begin` appended; the placeholder and
    // the interrupted notice are recovery-only.
    assert_eq!(total, 3);
    assert!(page
        .iter()
        .all(|m| m.tool_call_id.as_deref() != Some("pending")));
    assert!(page
        .iter()
        .all(|m| m.content.as_deref() != Some(INTERRUPTED_TURN)));
}

#[tokio::test]
async fn usage_events_forward_the_cache_write_counter() {
    let (_dir, _store, checkpoint, mut output) = setup();
    let observer = Arc::new(husk_llm::UsageObserver::default());
    observer.set_cache_write(42);
    checkpoint.set_usage_observer(observer);

    checkpoint
        .ui
        .send(agent_ipc::UiEvent::Usage {
            prompt_tokens: 100,
            completion_tokens: 20,
            context_window: 1000,
            cached_tokens: 30,
        })
        .unwrap();

    let forwarded = tokio::time::timeout(Duration::from_secs(2), output.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(forwarded, agent_ipc::UiEvent::Usage { .. }));
    let extra = tokio::time::timeout(Duration::from_secs(2), output.recv())
        .await
        .unwrap()
        .unwrap();
    match extra {
        agent_ipc::UiEvent::Custom { kind, payload } => {
            assert_eq!(kind, USAGE_CACHE_WRITE);
            assert_eq!(payload.as_u64(), Some(42));
        }
        other => panic!("expected a cache-write custom event, got {other:?}"),
    }
}

#[tokio::test(flavor = "current_thread")]
async fn standalone_checkpoint_observes_actual_messages_and_tools_even_for_compaction() {
    use futures::StreamExt;
    let (_dir, store, checkpoint, _output) = setup();
    let system = ChatMessage::system("session prompt");
    checkpoint.begin(std::slice::from_ref(&system), "task", meta(), 0, 16000);
    let scripted = Arc::new(agent_testkit::ScriptedProvider::new());
    let provider = checkpoint.wrap(scripted.clone());
    for messages in [
        vec![system, ChatMessage::user("task")],
        vec![
            ChatMessage::system("independent compactor"),
            ChatMessage::user("summarize"),
        ],
    ] {
        scripted.script_text("answer");
        let tools = Some(serde_json::json!([{"name": "fixture"}]));
        let mut stream = provider
            .chat_stream(
                "m",
                &messages,
                tools.clone(),
                0.0,
                None,
                &ModelParams::EMPTY,
            )
            .await
            .unwrap();
        while stream.next().await.is_some() {}
        assert_eq!(
            checkpoint.last_breakdown(),
            Some(crate::context_breakdown::estimate(
                &messages,
                tools.as_ref(),
                crate::session::is_memory_context,
            ))
        );
    }
    checkpoint.drain().await;
    assert!(!store
        .load_history(1)
        .unwrap()
        .iter()
        .any(|m| m.content.as_deref() == Some("summarize")));
}

#[tokio::test(flavor = "current_thread")]
async fn a_busy_file_lock_does_not_block_the_async_thread() {
    let (dir, store, checkpoint, _output) = setup();
    let lock_path = dir
        .path()
        .join("database")
        .join(store.dir_name().unwrap())
        .join("1.lock");
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(lock_path)
        .unwrap();
    file.lock_exclusive().unwrap();
    let released = Arc::new(AtomicBool::new(false));
    let release_flag = released.clone();
    let (release, held) = std::sync::mpsc::channel();
    let holder = std::thread::spawn(move || {
        // The timeout bounds a regression: synchronous checkpointing would
        // wait here before returning from begin(), instead of yielding.
        let _ = held.recv_timeout(Duration::from_secs(1));
        release_flag.store(true, Ordering::Release);
        fs2::FileExt::unlock(&file).unwrap();
    });
    checkpoint.begin(&[ChatMessage::system("system")], "task", meta(), 0, 16000);
    assert!(
        !released.load(Ordering::Acquire),
        "begin blocked on the file lock"
    );
    tokio::time::sleep(Duration::from_millis(20)).await;
    assert!(
        !released.load(Ordering::Acquire),
        "the async timer could not run while the writer was busy"
    );
    release.send(()).unwrap();
    checkpoint.drain().await;
    holder.join().unwrap();
    assert!(store
        .load_history(1)
        .unwrap()
        .iter()
        .any(|m| m.content.as_deref() == Some("task")));
}

#[tokio::test]
async fn a_transient_write_failure_retries_without_another_model_chunk() {
    let (dir, store, checkpoint, mut output) = setup();
    let recovery = dir
        .path()
        .join("database")
        .join(store.dir_name().unwrap())
        .join("1.recovery.json");
    std::fs::create_dir(&recovery).unwrap();
    checkpoint.begin(&[ChatMessage::system("system")], "task", meta(), 0, 16000);
    tokio::time::timeout(Duration::from_secs(2), async {
        while let Some(event) = output.recv().await {
            if matches!(event, agent_ipc::UiEvent::SystemMessage(ref text) if text.contains("保存运行中的会话失败")) {
                break;
            }
        }
    }).await.unwrap();
    std::fs::remove_dir(&recovery).unwrap();
    checkpoint.drain().await;
    let history = store
        .load_history(1)
        .expect("the background retry persisted an idle turn");
    assert!(history.iter().any(|m| m.content.as_deref() == Some("task")));
    let state = checkpoint.state.lock().unwrap();
    assert_eq!(state.failures, 0);
    assert!(!state.failed);
}

#[tokio::test]
async fn a_failed_checkpoint_stops_the_next_model_and_tool_until_a_new_turn() {
    let (dir, store, checkpoint, _output) = setup();
    let path = dir
        .path()
        .join("database")
        .join(store.dir_name().unwrap())
        .join("1.recovery.json");
    let ctx = agent_capabilities::WorkspaceCtx::with_workspace(
        agent_kernel::tools::registry::ToolCtx::new().with_session(1),
        dir.path(),
    );
    let system = [ChatMessage::system("system")];
    let messages = [system[0].clone(), ChatMessage::user("task")];
    let provider = checkpoint.wrap(Arc::new(SilentThenAnswer));
    let hooks = checkpoint.hooks(HookChain::new());
    std::fs::create_dir(&path).unwrap();
    checkpoint.begin(&system, "task", meta(), 0, 16000);
    let result = provider
        .chat_stream("m", &messages, None, 0.0, None, &ModelParams::EMPTY)
        .await;
    assert!(result.is_err());
    assert!(hooks
        .run_before_tool(&ctx, &mut call("blocked", "{}"))
        .await
        .is_err());
    checkpoint.end(&messages).await;
    std::fs::remove_dir(path).unwrap();
    checkpoint.begin(&system, "task", meta(), 0, 16000);
    assert!(provider
        .chat_stream("m", &messages, None, 0.0, None, &ModelParams::EMPTY)
        .await
        .is_ok());
    hooks
        .run_before_tool(&ctx, &mut call("next", "{}"))
        .await
        .unwrap();
}

#[test]
fn dropping_durable_keeps_the_checkpoint_until_fsync_returns() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .max_blocking_threads(1)
        .build()
        .unwrap();
    runtime.block_on(async {
        let (_dir, _store, checkpoint, _output) = setup();
        checkpoint.begin(&[], "draft", meta(), 0, 0);
        checkpoint.drain().await;
        let (release, blocked) = oneshot::channel();
        let blocker = tokio::task::spawn_blocking(move || blocked.blocking_recv());
        {
            let sync = checkpoint.durable();
            tokio::pin!(sync);
            assert!(futures::poll!(&mut sync).is_pending());
            // Observe the relay barrier and then poll through to spawn_blocking.
            tokio::time::timeout(Duration::from_secs(3), async {
                while !checkpoint.barriers.lock().unwrap().is_empty() {
                    tokio::task::yield_now().await;
                }
            })
            .await
            .unwrap();
            assert!(futures::poll!(&mut sync).is_pending());
        }
        let owner = Arc::downgrade(&checkpoint);
        drop(checkpoint);
        assert!(owner.upgrade().is_some());
        release.send(()).unwrap();
        blocker.await.unwrap().unwrap();
        tokio::task::spawn_blocking(|| ()).await.unwrap();
        assert!(owner.upgrade().is_none());
    });
}

#[tokio::test]
async fn a_blocked_checkpoint_vetoes_before_the_kernel_can_time_out_the_hook() {
    let (dir, store, checkpoint, _output) = setup();
    let path = dir
        .path()
        .join("database")
        .join(store.dir_name().unwrap())
        .join("1.lock");
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path)
        .unwrap();
    file.lock_exclusive().unwrap();
    let ctx = agent_capabilities::WorkspaceCtx::with_workspace(
        agent_kernel::tools::registry::ToolCtx::new().with_session(1),
        dir.path(),
    );
    checkpoint.begin(&[ChatMessage::system("system")], "task", meta(), 0, 16000);
    let decision = checkpoint
        .hooks(HookChain::new())
        .run_before_tool(&ctx, &mut call("one", "{}"))
        .await;
    fs2::FileExt::unlock(&file).unwrap();
    checkpoint.drain().await;
    assert!(
        decision.is_err(),
        "a timed-out hook was treated as permission"
    );
}

#[tokio::test]
async fn a_different_system_context_cannot_replace_user_history_even_with_the_same_first_line() {
    let (_dir, store, checkpoint, _output) = setup();
    checkpoint.begin(
        &[ChatMessage::system("shared heading\nuser context")],
        "task",
        meta(),
        0,
        16000,
    );
    checkpoint.drain().await;
    let revision = checkpoint.revision();
    assert!(checkpoint
        .request(
            &[
                ChatMessage::system("shared heading\ncompaction context"),
                ChatMessage::user("summarize this"),
            ],
            true
        )
        .is_none());
    checkpoint.drain().await;
    assert_eq!(checkpoint.revision(), revision);
    assert!(!store
        .load_history(1)
        .unwrap()
        .iter()
        .any(|m| m.content.as_deref() == Some("summarize this")));
}

#[test]
fn identical_flattened_text_is_restored_by_result_ids() {
    let prefix = "x".repeat(300);
    let mut first = ChatMessage::assistant("");
    first.ts = Some(1);
    first.tool_calls = Some(vec![call("first-id", &format!("{prefix}first{prefix}"))]);
    let mut second = ChatMessage::assistant("");
    second.ts = Some(1);
    second.tool_calls = Some(vec![call("second-id", &format!("{prefix}other{prefix}"))]);
    let known = vec![first.clone(), second.clone()];
    let mut wire = vec![
        second.clone(),
        ChatMessage::tool_result("second-id", "two"),
        first.clone(),
        ChatMessage::tool_result("first-id", "one"),
    ];
    agent_kernel::compaction::flatten_tool_calls_for_wire(&mut wire);
    assert_eq!(
        wire[0].content, wire[2].content,
        "the legacy text match was ambiguous"
    );
    restore_tool_calls(&mut wire, &known).unwrap();
    assert_eq!(wire[0].tool_calls, second.tool_calls);
    assert_eq!(wire[2].tool_calls, first.tool_calls);
}

struct Veto;

#[async_trait::async_trait]
impl AgentHook for Veto {
    fn id(&self) -> &str {
        "test-veto"
    }
    async fn before_tool_execute(
        &self,
        _ctx: &agent_kernel::tools::registry::ToolCtx,
        _call: &mut ToolCall,
    ) -> anyhow::Result<()> {
        Err(anyhow::anyhow!("vetoed"))
    }
}

#[tokio::test]
async fn exact_dispatch_ids_cover_vetoes_and_shared_plugin_reload() {
    let (_dir, store, checkpoint, _output) = setup();
    let ctx = agent_capabilities::WorkspaceCtx::with_workspace(
        agent_kernel::tools::registry::ToolCtx::new().with_session(1),
        _dir.path(),
    );
    let mut assistant = ChatMessage::assistant("");
    assistant.tool_calls = Some(vec![call("one", "{}"), call("two", "{}")]);
    checkpoint.begin(
        &[ChatMessage::system("system"), assistant],
        "task",
        meta(),
        0,
        16000,
    );
    let shared = HookChain::new();
    shared.replace(vec![Arc::new(Veto)]);
    let hooks = checkpoint.hooks(shared.clone());
    assert_eq!(shared.ids(), vec!["test-veto"]);
    assert_eq!(
        hooks
            .run_before_tool(&ctx, &mut call("one", "{}"))
            .await
            .unwrap_err(),
        "vetoed"
    );
    shared.replace(vec![]);
    hooks
        .run_before_tool(&ctx, &mut call("two", "{}"))
        .await
        .unwrap();
    checkpoint.observe(&agent_ipc::UiEvent::ToolCallFinished {
        call_id: "queued-only".into(),
        name: "read".into(),
        ok: false,
        content: "not dispatched".into(),
        ui_type: None,
        parent: None,
        child_id: None,
    });
    checkpoint.observe(&agent_ipc::UiEvent::ToolCallFinished {
        call_id: "two".into(),
        name: "read".into(),
        ok: true,
        content: "second output".into(),
        ui_type: None,
        parent: None,
        child_id: None,
    });
    checkpoint.observe(&agent_ipc::UiEvent::ToolCallFinished {
        call_id: "one".into(),
        name: "read".into(),
        ok: false,
        content: "vetoed".into(),
        ui_type: None,
        parent: None,
        child_id: None,
    });
    checkpoint.drain().await;
    let history = store.load_history(1).unwrap();
    assert!(history
        .iter()
        .any(|m| m.tool_call_id.as_deref() == Some("one")
            && m.content.as_deref() == Some("vetoed")
            && m.is_error == Some(true)));
    assert!(history
        .iter()
        .any(|m| m.tool_call_id.as_deref() == Some("two")
            && m.content.as_deref() == Some("second output")
            && m.is_error == Some(false)));
}

struct Slow;

#[async_trait::async_trait]
impl AgentHook for Slow {
    fn id(&self) -> &str {
        "test-slow"
    }
    async fn before_tool_execute(
        &self,
        _ctx: &agent_kernel::tools::registry::ToolCtx,
        _call: &mut ToolCall,
    ) -> anyhow::Result<()> {
        // Two of these exceed one hook timeout; each alone stays under it.
        tokio::time::sleep(agent_kernel::hooks::HOOK_TIMEOUT / 2 + Duration::from_millis(100))
            .await;
        Ok(())
    }
}

/// The recovery layer must not fold the plugin chain into one timed hook:
/// slow plugins ahead of a veto would then exhaust a shared budget and the
/// timeout would degrade the whole chain to allow.
#[tokio::test]
async fn slow_plugins_cannot_push_a_later_veto_past_a_shared_timeout() {
    let (_dir, _store, checkpoint, _output) = setup();
    let ctx = agent_capabilities::WorkspaceCtx::with_workspace(
        agent_kernel::tools::registry::ToolCtx::new().with_session(1),
        _dir.path(),
    );
    let mut assistant = ChatMessage::assistant("");
    assistant.tool_calls = Some(vec![call("one", "{}")]);
    checkpoint.begin(
        &[ChatMessage::system("system"), assistant],
        "task",
        meta(),
        0,
        16000,
    );
    let shared = HookChain::new();
    shared.replace(vec![Arc::new(Slow), Arc::new(Slow), Arc::new(Veto)]);
    let hooks = checkpoint.hooks(shared);
    assert_eq!(
        hooks
            .run_before_tool(&ctx, &mut call("one", "{}"))
            .await
            .unwrap_err(),
        "vetoed"
    );
}

/// A streamed write keeps the turn-start stamp `begin` was given. The sidebar
/// orders sessions by it; re-stamping per write made two running sessions
/// overtake each other on every flush.
#[tokio::test]
async fn streamed_writes_keep_the_turn_start_stamp() {
    let (_dir, store, checkpoint, _output) = setup();
    let mut started = meta();
    started.updated_at = 42;
    checkpoint.begin(&[ChatMessage::system("system")], "task", started, 0, 16000);
    checkpoint.drain().await;
    assert_eq!(store.meta(1).unwrap().updated_at, 42);
}

/// A provider that sits silent behind keep-alives and then answers.
struct SilentThenAnswer;

#[async_trait::async_trait]
impl LlmProvider for SilentThenAnswer {
    fn id(&self) -> &'static str {
        "silent"
    }

    async fn chat_stream(
        &self,
        _model: &str,
        _messages: &[ChatMessage],
        _tools: Option<serde_json::Value>,
        _temperature: f32,
        _reasoning_effort: Option<&str>,
        _params: &ModelParams,
    ) -> anyhow::Result<BoxStream<StreamChunk>> {
        Ok(Box::pin(futures::stream::iter([
            Ok(StreamChunk::Keepalive),
            Ok(StreamChunk::Keepalive),
            Ok(StreamChunk::ContentDelta("the answer".into())),
            Ok(StreamChunk::ProviderState(husk_llm::ProviderState {
                origin: "fixture-origin".into(),
                model: "m".into(),
                data: "opaque-snapshot-fixture".into(),
            })),
            Ok(StreamChunk::Done {
                prompt_tokens: None,
                completion_tokens: None,
                cached_tokens: None,
            }),
        ])))
    }
}

#[tokio::test]
async fn a_completed_opaque_only_round_is_preserved_for_recovery() {
    use futures::StreamExt;

    let (_dir, store, checkpoint, _output) = setup();
    let system = ChatMessage::system("system");
    let request = vec![system.clone(), ChatMessage::user("task")];
    checkpoint.begin(std::slice::from_ref(&system), "task", meta(), 0, 16000);
    checkpoint.drain().await;
    let state = husk_llm::ProviderState {
        origin: "fixture-origin".into(),
        model: "m".into(),
        data: "opaque-only-fixture".into(),
    };
    let scripted = Arc::new(agent_testkit::ScriptedProvider::new());
    scripted.push_script(vec![
        StreamChunk::ProviderState(state.clone()),
        StreamChunk::Done {
            prompt_tokens: Some(1024),
            completion_tokens: Some(8),
            cached_tokens: None,
        },
    ]);
    let provider = checkpoint.wrap(scripted);
    let mut stream = provider
        .chat_stream("m", &request, None, 0.0, None, &ModelParams::EMPTY)
        .await
        .unwrap();
    while let Some(chunk) = stream.next().await {
        chunk.unwrap();
    }
    drop(stream);
    checkpoint.drain().await;
    let history = store.load_history(1).unwrap();
    let opaque = history
        .iter()
        .find(|message| message.provider_state.as_ref() == Some(&state));
    assert!(opaque.is_some(), "a completed opaque reasoning item is semantic context, not an empty keepalive: {history:?}");
    assert_eq!(opaque.unwrap().content, None);
}

/// A keep-alive carries no content: it passes through untouched and leaves no
/// empty assistant row in the draft, and the answer behind it still lands.
#[tokio::test]
async fn keepalive_is_forwarded_but_never_drafted() {
    use futures::StreamExt;

    let (_dir, store, checkpoint, _output) = setup();
    let system = ChatMessage::system("system");
    let request = vec![system.clone(), ChatMessage::user("task")];
    checkpoint.begin(std::slice::from_ref(&system), "task", meta(), 0, 16000);
    checkpoint.drain().await;
    let provider = checkpoint.wrap(Arc::new(SilentThenAnswer));
    let mut stream = provider
        .chat_stream("m", &request, None, 0.0, None, &ModelParams::EMPTY)
        .await
        .unwrap();

    let first = stream.next().await.unwrap().unwrap();
    assert!(matches!(first, StreamChunk::Keepalive));
    checkpoint.drain().await;
    let before = store.load_history(1).unwrap();
    assert!(
        before.iter().all(|m| m.role != Role::Assistant),
        "a keep-alive wrote an empty assistant draft: {before:?}"
    );

    while stream.next().await.is_some() {}
    drop(stream);
    checkpoint.drain().await;
    let after = store.load_history(1).unwrap();
    assert!(
        after
            .iter()
            .any(|m| m.role == Role::Assistant && m.content.as_deref() == Some("the answer")),
        "the answer never reached the draft: {after:?}"
    );
    let answer = after
        .iter()
        .find(|m| m.role == Role::Assistant && m.content.as_deref() == Some("the answer"))
        .unwrap();
    assert_eq!(
        answer
            .provider_state
            .as_ref()
            .map(|state| state.data.as_str()),
        Some("opaque-snapshot-fixture"),
        "completed provider replay state must survive a crash-recovery draft"
    );
}

#[tokio::test]
async fn script_replay_survives_reopen_without_changing_model_history() {
    use agent_ipc::UiEvent;
    let (dir, store, checkpoint, _output) = setup();
    let system = ChatMessage::system("system");
    checkpoint.begin(std::slice::from_ref(&system), "task", meta(), 0, 16000);
    let mut issuer = ChatMessage::assistant("");
    issuer.tool_calls = Some(vec![ToolCall {
        name: "codemode".into(),
        id: "outer".into(),
        arguments: r#"{"code":"/* archived program */"}"#.into(),
    }]);
    let mut history = vec![system, ChatMessage::user("task"), issuer];
    checkpoint.record_canonical(&history);
    let result = "Script completed\nWall time: 0.15s\nfiltered";
    for (id, args) in [
        ("outer", "return 'private source'"),
        ("one", "a.rs"),
        ("two", "b.rs"),
    ] {
        let nested = id != "outer";
        checkpoint
            .ui
            .send(UiEvent::ToolCallStarted {
                name: if nested { "smart_read" } else { "codemode" }.into(),
                call_id: id.into(),
                args_preview: args.into(),
                parent: nested.then(|| "outer".into()),
                child_id: None,
            })
            .unwrap();
    }
    for (id, text) in [
        ("two", "missing"),
        ("one", "private result"),
        ("outer", result),
    ] {
        let nested = id != "outer";
        checkpoint
            .ui
            .send(UiEvent::ToolCallFinished {
                name: if nested { "smart_read" } else { "codemode" }.into(),
                call_id: id.into(),
                ok: id != "two",
                content: text.into(),
                parent: nested.then(|| "outer".into()),
                child_id: None,
                ui_type: None,
            })
            .unwrap();
    }
    checkpoint.drain().await;
    let (draft, _, _, _) = store.load_history_page(1, None, 1).unwrap();
    assert!(store.script_replay(1, &draft[0]).unwrap().is_some());
    history.push(ChatMessage::tool_result("outer", result).with_duration_ms(Some(150)));
    checkpoint.end(&history).await;
    store.snapshot(1, &history).unwrap();
    drop(checkpoint);
    drop(store);

    let reopened = SessionStore::open_at(dir.path(), &dir.path().join("database")).unwrap();
    let (page, total, _, _) = reopened.load_history_page(1, None, 1).unwrap();
    assert_eq!(total, history.len());
    let replay = reopened.script_replay(1, &page[0]).unwrap().unwrap();
    assert_eq!(replay.source, "return 'private source'");
    assert_eq!(replay.calls.len(), 2);
    assert_eq!(replay.calls[0].args, "a.rs");
    assert_eq!(replay.calls[0].content, "private result");
    assert!(replay.calls[0].ok);
    assert!(!replay.calls[1].ok);
    assert_eq!(replay.calls[1].content, "missing");
    let rows = reopened.tool_results(1, &["smart_read"]).unwrap();
    assert_eq!(
        rows,
        vec![("smart_read".into(), "a.rs".into(), "private result".into())]
    );
    assert!(reopened.script_replay(2, &page[0]).unwrap().is_none());
    let mut different = page[0].clone();
    different.ts = Some(0);
    assert!(reopened.script_replay(1, &different).unwrap().is_none());
    assert!(!serde_json::to_string(&reopened.load_history(1).unwrap())
        .unwrap()
        .contains("private"));
    reopened.remove(1).unwrap();
    assert!(reopened.script_replay(1, &page[0]).unwrap().is_none());
}

#[tokio::test]
async fn batch_display_record_matches_long_results_and_keeps_rejected_items() {
    use agent_ipc::UiEvent;
    let (_dir, store, checkpoint, _output) = setup();
    let system = ChatMessage::system("system");
    checkpoint.begin(std::slice::from_ref(&system), "task", meta(), 0, 16000);
    let mut issuer = ChatMessage::assistant("");
    issuer.tool_calls = Some(vec![ToolCall {
        name: "batch_execute".into(),
        id: "outer".into(),
        arguments: "{}".into(),
    }]);
    let mut history = vec![system, ChatMessage::user("task"), issuer];
    checkpoint.record_canonical(&history);
    let send = |event| checkpoint.ui.send(event).unwrap();
    send(UiEvent::ToolCallStarted {
        name: "batch_execute".into(),
        call_id: "outer".into(),
        args_preview: "2 calls".into(),
        parent: None,
        child_id: None,
    });
    for id in ["one", "two"] {
        send(UiEvent::ToolCallQueued {
            name: "smart_read".into(),
            call_id: id.into(),
            args_preview: id.into(),
            parent: Some("outer".into()),
            child_id: None,
        });
    }
    for id in ["two", "one"] {
        send(UiEvent::ToolCallFinished {
            name: "smart_read".into(),
            call_id: id.into(),
            ok: id == "one",
            content: id.into(),
            parent: Some("outer".into()),
            child_id: None,
            ui_type: (id == "two").then(|| "rejected".into()),
        });
    }
    let prefix = "[batch_execute — 2 calls]\n";
    send(UiEvent::ToolCallFinished {
        name: "batch_execute".into(),
        call_id: "outer".into(),
        ok: true,
        content: format!("{prefix}\n[output truncated]"),
        parent: None,
        child_id: None,
        ui_type: None,
    });
    checkpoint.drain().await;
    history.push(ChatMessage::tool_result(
        "outer",
        format!("{prefix}{}", "x".repeat(20000)),
    ));
    checkpoint.end(&history).await;
    let replay = store
        .display_replay(1, history.last().unwrap())
        .unwrap()
        .unwrap();
    assert_eq!(replay.calls.len(), 2);
    assert_eq!(replay.calls[0].content, "one");
    assert_eq!(replay.calls[1].ui_type.as_deref(), Some("rejected"));
    assert_eq!(replay.calls[1].parent_id.as_deref(), Some("outer"));
}

#[tokio::test]
async fn device_dispatch_requires_a_saved_matching_unclaimed_call() {
    for block_save in [true, false] {
        let (dir, store, checkpoint, _output) = setup();
        if block_save {
            // Prevent atomic replacement through the entire retry window.
            let recovery = dir
                .path()
                .join("database")
                .join(store.dir_name().unwrap())
                .join("1.recovery.json");
            std::fs::create_dir(recovery).unwrap();
        }
        let mut device = call("device-1", r#"{"action":"wait"}"#);
        device.name = "computer".into();
        let mut assistant = ChatMessage::assistant("");
        assistant.tool_calls = Some(vec![device.clone()]);
        checkpoint.begin(
            &[ChatMessage::system("system"), assistant],
            "task",
            meta(),
            0,
            16000,
        );
        let args = serde_json::json!({"action":"wait"});
        assert!(!checkpoint.reserve_call("computer", &args).await);
        checkpoint.dispatch(&device);
        assert!(!checkpoint.reserve_call("ui_snapshot", &args).await);
        assert!(
            !checkpoint
                .reserve_call("computer", &serde_json::json!({"action":"click"}))
                .await
        );
        assert_eq!(checkpoint.state.lock().unwrap().failed, block_save);
        assert_eq!(
            checkpoint.reserve_call("computer", &args).await,
            !block_save
        );
        assert!(!checkpoint.reserve_call("computer", &args).await);
    }
}

#[tokio::test]
async fn stop_after_summary_before_next_request_persists_both_boundary_and_estimate() {
    let (_dir, store, checkpoint, _events) = setup();
    let mut history = vec![
        ChatMessage::system("system"),
        ChatMessage::user("early original"),
        ChatMessage::assistant("early answer"),
    ];
    checkpoint.set_cost_config(Some(priced_app(125.)));
    checkpoint.begin(&history, "next", meta(), 0, 16_000);
    let generation = checkpoint.generation();
    checkpoint.record_usage(
        generation,
        Some("priced"),
        "m",
        Some((1000, 500, 0)),
        &Purpose::Foreground,
    );
    let summary = Arc::new(husk_llm::UsageObserver::default());
    summary.set_cache_write(500);
    for _ in 0..2 {
        checkpoint.record_usage(
            generation,
            Some("priced"),
            "m",
            Some((1500, 900, 500)),
            &Purpose::Summary(summary.clone()),
        );
    }
    history.extend([
        ChatMessage::compacted_memory("summary"),
        ChatMessage::user("next"),
        ChatMessage::compaction(13000, 2000, 2, false),
    ]);
    checkpoint.record_compaction(2000);
    checkpoint.drain().await;
    // A still-pending estimate must never be paired with the earlier draft.
    assert_eq!(store.meta(1).unwrap().usage.unwrap().compacted_prompt, None);
    checkpoint.end(&history).await;
    let saved = store.load_history(1).unwrap();
    assert!(saved.starts_with(&history[..5]));
    let usage = store.meta(1).unwrap().usage.unwrap();
    assert_eq!(usage.compacted_prompt, Some(2000));
    assert_eq!(
        (usage.prompt, usage.completion, usage.cache_write),
        (1000, 500, 0)
    );
    assert_eq!(usage.session_cost.unwrap().total, Some(1.25));
}
