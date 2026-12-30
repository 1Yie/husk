use super::*;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use agent_capabilities::LinkedRoot;
use futures::StreamExt;
use husk_llm::types::NoticeKind;

fn context(prompt: &ChatMessage) -> Arc<LiveContext> {
    let context = LiveContext::new(
        Path::new("/workspace"),
        Arc::new(RwLock::new("plan".into())),
        Arc::new(RwLock::new(PermissionGate::from_mode_str("auto"))),
        Arc::new(LinkedRoots::default()),
        256_000,
        Default::default(),
        agent_kernel::channels::UiSink::channel().0,
    );
    context.set_prompt(Some(prompt));
    context
}

#[derive(Debug)]
struct Call {
    model: String,
    messages: Vec<ChatMessage>,
    tools: Option<serde_json::Value>,
    temperature: f32,
    effort: Option<String>,
    params: String,
}

struct Probe {
    fail: AtomicBool,
    calls: Mutex<Vec<Call>>,
}

#[async_trait::async_trait]
impl LlmProvider for Probe {
    fn id(&self) -> &'static str {
        "contract-probe"
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities {
            native_tool_calls: false,
            reasoning: false,
            temperature_with_reasoning: false,
            vision: true,
        }
    }

    // Deliberately differs from capabilities to catch wrappers that recompute
    // this method instead of preserving an adapter's explicit override.
    fn native_tool_calls(&self) -> bool {
        true
    }

    async fn chat_stream(
        &self,
        model: &str,
        messages: &[ChatMessage],
        tools: Option<serde_json::Value>,
        temperature: f32,
        reasoning_effort: Option<&str>,
        params: &ModelParams,
    ) -> anyhow::Result<BoxStream<StreamChunk>> {
        self.calls.lock().unwrap().push(Call {
            model: model.into(),
            messages: messages.to_vec(),
            tools,
            temperature,
            effort: reasoning_effort.map(str::to_string),
            params: format!("{params:?}"),
        });
        if self.fail.swap(false, Ordering::SeqCst) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "establish sentinel",
            )
            .into());
        }
        Ok(Box::pin(futures::stream::iter(vec![
            Ok(StreamChunk::Keepalive),
            Ok(StreamChunk::ContentDelta("unchanged".into())),
            Err(std::io::Error::new(std::io::ErrorKind::BrokenPipe, "stream sentinel").into()),
            Ok(StreamChunk::Error("upstream error chunk".into())),
            Ok(StreamChunk::Done {
                prompt_tokens: Some(23),
                completion_tokens: Some(2),
                cached_tokens: Some(11),
            }),
        ])))
    }
}

#[tokio::test]
async fn provider_contract_streams_and_errors_are_forwarded_verbatim() {
    let fixed = ChatMessage::system("fixed instructions");
    let context = context(&fixed);
    let probe = Arc::new(Probe {
        fail: AtomicBool::new(true),
        calls: Mutex::new(Vec::new()),
    });
    let observer = Arc::new(crate::context_breakdown::RequestObserver::default());
    let provider = context.wrap_observed(probe.clone(), Some(observer.clone()));
    assert_eq!(provider.id(), "contract-probe");
    let caps = provider.capabilities();
    assert!(
        !caps.native_tool_calls
            && !caps.reasoning
            && !caps.temperature_with_reasoning
            && caps.vision
    );
    assert!(provider.native_tool_calls());
    let messages = vec![
        fixed,
        ChatMessage::user("task"),
        ChatMessage::host_notice("untrusted job log"),
    ];
    let original = messages.clone();
    let params = ModelParams {
        max_tokens: Some(42),
        sampling_params: Some(serde_json::json!({"top_p": 0.7, "custom": "kept"})),
        compat: Some(Default::default()),
    };
    let tools = Some(serde_json::json!([{"function":{"name":"only-one-tool"}}]));
    let error = provider
        .chat_stream(
            "model-id",
            &messages,
            tools.clone(),
            0.3,
            Some("high"),
            &params,
        )
        .await
        .err()
        .expect("establish error");
    assert_eq!(
        error.downcast_ref::<std::io::Error>().unwrap().kind(),
        std::io::ErrorKind::PermissionDenied
    );
    let stream = provider
        .chat_stream(
            "model-id",
            &messages,
            tools.clone(),
            0.3,
            Some("high"),
            &params,
        )
        .await
        .unwrap();
    let chunks: Vec<_> = stream.collect().await;
    assert_eq!(chunks.len(), 5);
    assert!(matches!(&chunks[0], Ok(StreamChunk::Keepalive)));
    assert!(matches!(&chunks[1], Ok(StreamChunk::ContentDelta(s)) if s == "unchanged"));
    assert_eq!(
        chunks[2]
            .as_ref()
            .unwrap_err()
            .downcast_ref::<std::io::Error>()
            .unwrap()
            .kind(),
        std::io::ErrorKind::BrokenPipe
    );
    assert!(matches!(&chunks[3], Ok(StreamChunk::Error(s)) if s == "upstream error chunk"));
    assert!(matches!(
        &chunks[4],
        Ok(StreamChunk::Done {
            prompt_tokens: Some(23),
            completion_tokens: Some(2),
            cached_tokens: Some(11)
        })
    ));
    assert_eq!(
        messages, original,
        "caller-owned history must not be mutated"
    );
    let calls = probe.calls.lock().unwrap();
    for call in calls.iter() {
        assert_eq!(call.model, "model-id");
        assert_eq!(call.tools, tools);
        assert_eq!(call.temperature, 0.3);
        assert_eq!(call.effort.as_deref(), Some("high"));
        assert_eq!(call.params, format!("{params:?}"));
        assert_eq!(call.messages[0], messages[0]);
        assert_eq!(&call.messages[2..], &messages[1..]);
        assert!(call.messages[1]
            .content
            .as_deref()
            .unwrap()
            .contains(AgentMode::Plan.prompt_block()));
        assert_eq!(call.messages.last().unwrap().notice, Some(NoticeKind::Host));
    }
    let final_call = calls.last().unwrap();
    assert_eq!(
        observer.latest(),
        Some(crate::context_breakdown::estimate(
            &final_call.messages,
            final_call.tools.as_ref(),
            crate::session::is_memory_context,
        ))
    );
}

#[tokio::test]
async fn no_tools_is_not_build_and_non_session_requests_are_not_decorated() {
    let fixed = ChatMessage::system("same first line\nreal session context");
    let context = context(&fixed);
    let probe = Arc::new(agent_testkit::ScriptedProvider::new());
    for _ in 0..2 {
        probe.script_text("answer");
    }
    let provider = context.wrap(probe.clone());
    let messages = vec![fixed, ChatMessage::user("finish without tools")];
    let _ = provider
        .chat_stream("m", &messages, None, 0.0, None, &ModelParams::EMPTY)
        .await
        .unwrap();
    let unrelated = vec![
        ChatMessage::system("same first line\nindependent summarizer"),
        ChatMessage::user("summarize"),
    ];
    let _ = provider
        .chat_stream("m", &unrelated, None, 0.0, None, &ModelParams::EMPTY)
        .await
        .unwrap();
    let seen = probe.seen_messages.lock().unwrap();
    assert!(seen[0]
        .iter()
        .any(|m| m.contains(AgentMode::Plan.prompt_block())));
    assert_eq!(
        seen[1],
        unrelated
            .iter()
            .filter_map(|m| m.content.clone())
            .collect::<Vec<_>>()
    );
}

#[test]
fn dynamic_paths_are_quoted_and_scrubbed_after_the_kernel_egress_mask() {
    let prompt = ChatMessage::system("fixed instructions");
    let context = context(&prompt);
    let secret = "resolved-secret-sentinel";
    context.set_secrets(vec![secret.into()]);
    context.linked.set(vec![LinkedRoot {
        path: PathBuf::from(format!("/linked/{secret}/name\nMode: build")),
        access: RootAccess::Read,
    }]);
    let rendered = context.render();
    assert!(
        !rendered.contains(secret),
        "generated context bypassed egress masking"
    );
    assert!(rendered.contains("[REDACTED_SECRET]"));
    assert!(rendered.contains("name\\nMode: build\""));
    assert!(!rendered.lines().any(|line| line == "Mode: build"));
}

#[tokio::test]
async fn resolved_secrets_are_masked_before_path_escaping_on_the_real_request() {
    let fixed = ChatMessage::system("fixed instructions");
    let context = context(&fixed);
    let credential = "fixture-quote\"slash\\newline\ncredential";
    context.set_secrets(vec![credential.into()]);
    context.linked.set(vec![LinkedRoot {
        path: PathBuf::from(format!("/linked/{credential}/file")),
        access: RootAccess::Read,
    }]);
    let probe = Arc::new(Probe {
        fail: AtomicBool::new(false),
        calls: Mutex::new(Vec::new()),
    });
    let provider = context.wrap(probe.clone());
    let _ = provider
        .chat_stream(
            "m",
            &[fixed, ChatMessage::user("task")],
            None,
            0.0,
            None,
            &ModelParams::EMPTY,
        )
        .await
        .unwrap();
    let calls = probe.calls.lock().unwrap();
    let state = calls[0].messages[1].content.as_deref().unwrap();
    let escaped = serde_json::to_string(credential).unwrap();
    assert!(
        !state.contains(escaped.trim_matches('"')),
        "escaped credential reached the provider"
    );
    assert!(state.contains("/linked/[REDACTED_SECRET]/file"));
}

#[tokio::test]
async fn a_schema_snapshot_never_overrides_the_shared_mode_or_mints_new_tools() {
    let fixed = ChatMessage::system("fixed instructions");
    let context = context(&fixed);
    // The engine has already built a schema when the provider is called. A
    // concurrent writer may change mode in that gap (or during a retry).
    let schema = Some(serde_json::json!([{"function":{"name":"apply_patch"}}]));
    *context.mode.write().unwrap() = "goal".into();
    let probe = Arc::new(Probe {
        fail: AtomicBool::new(false),
        calls: Mutex::new(Vec::new()),
    });
    let _ = context
        .wrap(probe.clone())
        .chat_stream(
            "m",
            &[fixed, ChatMessage::user("task")],
            schema.clone(),
            0.0,
            None,
            &ModelParams::EMPTY,
        )
        .await
        .unwrap();
    let calls = probe.calls.lock().unwrap();
    let state = calls[0].messages[1].content.as_deref().unwrap();
    assert!(state.contains(AgentMode::Goal.prompt_block()));
    assert!(
        state.contains("schema can predate"),
        "do not promise an atomic mode/schema snapshot"
    );
    assert_eq!(
        calls[0].tools, schema,
        "the host must not rebuild registry/plugin schemas"
    );
}

#[tokio::test]
async fn budget_fitting_only_trims_the_wire_and_keeps_the_task_state_and_tool_pairs() {
    let fixed = ChatMessage::system("fixed instructions");
    let context = context(&fixed);
    context.set_context_window(2_000);
    context.linked.set(vec![
        LinkedRoot {
            path: PathBuf::from("/linked"),
            access: RootAccess::Read,
        },
        LinkedRoot {
            path: PathBuf::from("/linked/writable"),
            access: RootAccess::ReadWrite,
        },
    ]);
    let mut assistant = ChatMessage::assistant("");
    assistant.tool_calls = Some(vec![husk_llm::ToolCall {
        id: "old-read".into(),
        name: "smart_read".into(),
        arguments: "{}".into(),
    }]);
    let messages = vec![
        fixed,
        ChatMessage::user("old task"),
        assistant,
        ChatMessage::tool_result("old-read", "o".repeat(6_000)),
        ChatMessage::user("latest task"),
    ];
    let original = messages.clone();
    assert!(agent_kernel::compaction::estimate_tokens(&messages) < 1_800);
    let probe = Arc::new(Probe {
        fail: AtomicBool::new(false),
        calls: Mutex::new(Vec::new()),
    });
    let _ = context
        .wrap(probe.clone())
        .chat_stream("m", &messages, None, 0.0, None, &ModelParams::EMPTY)
        .await
        .unwrap();
    let calls = probe.calls.lock().unwrap();
    let wire = &calls[0].messages;
    assert!(agent_kernel::compaction::estimate_tokens(wire) <= 1_800);
    assert!(
        !wire.iter().any(|m| m.role == Role::Tool),
        "old bulky result must be fitted out"
    );
    assert!(
        wire.iter().all(|m| m.tool_calls.is_none()),
        "do not orphan the old tool call"
    );
    assert_eq!(wire.last(), messages.last());
    let state = wire[1].content.as_deref().unwrap();
    assert!(state.contains(AgentMode::Plan.prompt_block()));
    assert!(state.contains("\"/linked\"  (read-only)"));
    assert!(state.contains("\"/linked/writable\"  (read-write)"));
    assert!(state.contains("most specific"));
    assert_eq!(
        messages, original,
        "budget fitting must not alter caller history"
    );
}

fn assistant_calls(ids: &[&str]) -> ChatMessage {
    let mut assistant = ChatMessage::assistant("");
    assistant.tool_calls = Some(
        ids.iter()
            .map(|id| husk_llm::ToolCall {
                id: (*id).into(),
                name: "smart_read".into(),
                arguments: "{}".into(),
            })
            .collect(),
    );
    assistant
}

#[tokio::test]
async fn device_observation_expiry_is_request_only_and_preserves_other_images() {
    use husk_llm::types::ImageRef;

    let fixed = ChatMessage::system("host");
    let context = context(&fixed);
    let probe = Arc::new(Probe {
        fail: AtomicBool::new(false),
        calls: Mutex::new(Vec::new()),
    });
    let provider = context.wrap(probe.clone());
    let expired =
        ImageRef::for_path("/private/device-observations/husk-observation-gone.png".into())
            .unwrap();
    let attachment = ImageRef::for_path("/workspace/chart.png".into()).unwrap();
    let history = vec![
        fixed,
        ChatMessage::user("inspect").with_images(vec![attachment.clone()]),
        assistant_calls(&["capture"]),
        ChatMessage::tool_result("capture", "receipt")
            .tool_result_with_images(vec![expired, attachment.clone()]),
    ];
    let original = history.clone();
    drop(
        provider
            .chat_stream("model", &history, None, 0.0, None, &ModelParams::default())
            .await
            .unwrap(),
    );
    let calls = probe.calls.lock().unwrap();
    let messages = &calls[0].messages;
    let result = messages.last().unwrap();
    assert_eq!(result.images, [attachment.clone()]);
    assert_eq!(
        messages
            .iter()
            .find(|m| m.role == Role::User)
            .unwrap()
            .images,
        [attachment]
    );
    assert_eq!(
        result.content.as_deref(),
        Some("receipt\n[device screenshot expired]")
    );
    assert!(!serde_json::to_string(messages)
        .unwrap()
        .contains("husk-observation-"));
    assert_eq!(history, original);
}

async fn assert_oversized_latest_round_is_rejected(mut messages: Vec<ChatMessage>, native: bool) {
    if !native {
        // A text-protocol wire copy has no structured calls left to find.
        agent_kernel::compaction::flatten_tool_calls_for_wire(&mut messages);
    }
    let context = context(&messages[0]);
    context.set_context_window(2_000);
    let original = messages.clone();
    let mut fitted = messages.clone();
    agent_kernel::compaction::sanitize_for_sample(&mut fitted, 1_800, true);
    assert_eq!(
        fitted, messages,
        "the history must fit before adding live state"
    );
    fitted.insert(1, ChatMessage::system(context.render()));
    assert!(
        agent_kernel::compaction::estimate_tokens(&fitted) > 1_800,
        "the complete mandatory set itself is over budget"
    );
    let probe = Arc::new(Probe {
        fail: AtomicBool::new(false),
        calls: Mutex::new(Vec::new()),
    });
    let error = context
        .wrap(probe.clone())
        .chat_stream("m", &messages, None, 0.0, None, &ModelParams::EMPTY)
        .await
        .err()
        .expect("the mandatory state/task/complete latest round cannot fit");
    assert!(error.to_string().contains("message budget"), "{error:#}");
    assert!(
        probe.calls.lock().unwrap().is_empty(),
        "budget failure must precede provider egress"
    );
    assert_eq!(messages, original, "fitting must not change caller history");
}

#[tokio::test]
async fn budget_fitting_never_hides_latest_round_before_a_notice_or_steer() {
    for native in [true, false] {
        for tail in [
            ChatMessage::host_notice("job finished"),
            ChatMessage::user_steer("continue carefully"),
        ] {
            let messages = vec![
                ChatMessage::system("fixed instructions"),
                ChatMessage::user("current task before the tool"),
                assistant_calls(&["latest-read"]),
                ChatMessage::tool_result("latest-read", "e".repeat(6_000)),
                tail,
            ];
            assert_oversized_latest_round_is_rejected(messages, native).await;
        }
    }
}

#[tokio::test]
async fn budget_fitting_never_hides_a_large_latest_result_before_a_short_sibling() {
    for native in [true, false] {
        let messages = vec![
            ChatMessage::system("fixed instructions"),
            ChatMessage::user("current task before both tools"),
            assistant_calls(&["latest-large", "latest-small"]),
            ChatMessage::tool_result("latest-large", "e".repeat(6_000)),
            ChatMessage::tool_result("latest-small", "short latest result"),
        ];
        assert_oversized_latest_round_is_rejected(messages, native).await;
    }
}

#[tokio::test]
async fn budget_fitting_drops_old_text_not_small_latest_results_and_preserves_history_order() {
    for native in [true, false] {
        for task_before_old_text in [true, false] {
            let fixed = ChatMessage::system("fixed instructions");
            let context = context(&fixed);
            context.set_context_window(2_000);
            let task = ChatMessage::user("current task");
            let survivor = ChatMessage::user_hidden("surviving historical context");
            let mut messages = vec![fixed];
            if task_before_old_text {
                messages.push(task.clone());
            } else {
                messages.push(ChatMessage::user("old task"));
            }
            let old_text = ChatMessage::assistant("o".repeat(6_000));
            messages.push(old_text.clone());
            if !task_before_old_text {
                messages.push(task.clone());
            }
            messages.push(survivor.clone());
            let start = messages.len();
            messages.extend([
                assistant_calls(&["latest-left", "latest-right"]),
                ChatMessage::tool_result("latest-left", "left evidence"),
                ChatMessage::tool_result("latest-right", "right evidence"),
                ChatMessage::host_notice("job finished"),
                ChatMessage::user_steer("continue carefully"),
            ]);
            if !native {
                agent_kernel::compaction::flatten_tool_calls_for_wire(&mut messages);
            }
            let original = messages.clone();
            assert!(agent_kernel::compaction::estimate_tokens(&messages) < 1_800);
            let mut with_state = messages.clone();
            with_state.insert(1, ChatMessage::system(context.render()));
            assert!(agent_kernel::compaction::estimate_tokens(&with_state) > 1_800);
            let probe = Arc::new(Probe {
                fail: AtomicBool::new(false),
                calls: Mutex::new(Vec::new()),
            });
            let _ = context
                .wrap(probe.clone())
                .chat_stream("m", &messages, None, 0.0, None, &ModelParams::EMPTY)
                .await
                .expect("old text is disposable: the complete latest round must fit");
            let calls = probe.calls.lock().unwrap();
            let wire = &calls[0].messages;
            assert!(wire.ends_with(&messages[start..]), "native={native}");
            let task_at = wire.iter().position(|m| *m == task).unwrap();
            let survivor_at = wire.iter().position(|m| *m == survivor).unwrap();
            assert!(
                task_at < survivor_at,
                "do not move the task past surviving history"
            );
            assert!(!wire.contains(&old_text));
            assert_eq!(wire[1].content.as_deref(), Some(context.render().as_str()));
            assert!(agent_kernel::compaction::estimate_tokens(wire) <= 1_800);
            assert_eq!(messages, original, "only the wire copy may be fitted");
        }
    }
}

#[test]
fn budget_fitting_accepts_the_mandatory_set_at_the_budget_boundary() {
    let fixed = ChatMessage::system("fixed instructions");
    let context = context(&fixed);
    let task = ChatMessage::user("fixed instructions");
    let round = vec![
        assistant_calls(&["latest"]),
        ChatMessage::tool_result("latest", "latest evidence"),
        ChatMessage::host_notice("job finished"),
    ];
    let mut mandatory = vec![
        fixed.clone(),
        ChatMessage::system(context.render()),
        task.clone(),
    ];
    mandatory.extend(round.clone());
    let required = agent_kernel::compaction::estimate_tokens(&mandatory);
    let window = (required * 10).div_ceil(9);
    context.set_context_window(window);
    let mut messages = vec![fixed, task, ChatMessage::assistant("old".repeat(2_000))];
    messages.extend(round);
    let wire = context
        .request_messages(messages.clone(), None, None, &RequestMemory::default())
        .expect("fitter hysteresis must not reject a mandatory set that fits");
    // The host creates a new state row on each request; only its timestamp is
    // nondeterministic. Every caller-owned message must match byte-for-byte.
    mandatory[1].ts = wire[1].ts;
    assert_eq!(wire, mandatory, "only disposable history should be removed");
    assert!(agent_kernel::compaction::estimate_tokens(&wire) <= window * 9 / 10);
    context.set_context_window(window - 2);
    assert!(context
        .request_messages(messages, None, None, &RequestMemory::default())
        .is_err());
}

#[tokio::test]
async fn budget_fitting_can_trim_an_old_round_of_the_current_task_and_keep_the_latest_round() {
    let fixed = ChatMessage::system("fixed instructions");
    let context = context(&fixed);
    context.set_context_window(2_000);
    let messages = vec![
        fixed,
        ChatMessage::user("current task before both sampling rounds"),
        assistant_calls(&["old-read"]),
        ChatMessage::tool_result("old-read", "o".repeat(6_000)),
        assistant_calls(&["latest-read"]),
        ChatMessage::tool_result("latest-read", "latest evidence"),
        ChatMessage::host_notice("job finished"),
    ];
    assert!(agent_kernel::compaction::estimate_tokens(&messages) < 1_800);
    let original = messages.clone();
    let probe = Arc::new(Probe {
        fail: AtomicBool::new(false),
        calls: Mutex::new(Vec::new()),
    });
    let _ = context
        .wrap(probe.clone())
        .chat_stream("m", &messages, None, 0.0, None, &ModelParams::EMPTY)
        .await
        .unwrap();
    let calls = probe.calls.lock().unwrap();
    let wire = &calls[0].messages;
    assert!(agent_kernel::compaction::estimate_tokens(wire) <= 1_800);
    assert!(wire.ends_with(&messages[4..]));
    assert_eq!(
        wire.iter().rfind(|m| husk_store::counts_as_turn(m)),
        Some(&messages[1])
    );
    assert!(!wire
        .iter()
        .any(|m| m.tool_call_id.as_deref() == Some("old-read")));
    assert!(!wire
        .iter()
        .flat_map(|m| m.tool_calls.iter().flatten())
        .any(|c| c.id == "old-read"));
    assert_eq!(wire[1].content.as_deref(), Some(context.render().as_str()));
    assert_eq!(messages, original);
}

#[tokio::test]
async fn an_oversized_complete_state_or_latest_task_is_rejected_before_egress() {
    let fixed = ChatMessage::system("fixed instructions");
    let context = context(&fixed);
    context.set_context_window(2_000);
    context.linked.set(
        (0..40)
            .map(|i| LinkedRoot {
                path: PathBuf::from(format!("/linked/{i}/{}", "r".repeat(200))),
                access: RootAccess::Read,
            })
            .collect(),
    );
    let messages = vec![fixed, ChatMessage::user("latest task")];
    let original = messages.clone();
    let probe = Arc::new(Probe {
        fail: AtomicBool::new(false),
        calls: Mutex::new(Vec::new()),
    });
    let provider = context.wrap(probe.clone());
    let error = provider
        .chat_stream("m", &messages, None, 0.0, None, &ModelParams::EMPTY)
        .await
        .err()
        .expect("the complete list cannot fit");
    assert!(error.to_string().contains("message budget"));
    assert!(
        probe.calls.lock().unwrap().is_empty(),
        "never send a truncated grant list"
    );
    assert_eq!(messages, original);
    // A model-window update must immediately reach this same foreground wrapper.
    context.set_context_window(20_000);
    let _ = provider
        .chat_stream("m", &messages, None, 0.0, None, &ModelParams::EMPTY)
        .await
        .unwrap();
    assert_eq!(
        probe.calls.lock().unwrap()[0].messages[1]
            .content
            .as_deref()
            .unwrap()
            .matches("(read-only)")
            .count(),
        40
    );
    probe.calls.lock().unwrap().clear();
    context.linked.set(vec![]);
    context.set_context_window(2_000);
    let mut large_task = messages.clone();
    large_task.push(ChatMessage::user("t".repeat(10_000)));
    assert!(provider
        .chat_stream("m", &large_task, None, 0.0, None, &ModelParams::EMPTY)
        .await
        .is_err());
    assert!(
        probe.calls.lock().unwrap().is_empty(),
        "do not discard the user's task to make room"
    );
}

#[test]
fn snapshot_removal_is_bounded_and_never_eats_rules_or_malformed_regions() {
    let rules = "\n\n## Rules\n<!-- mode -->user example<!-- /mode -->";
    let prompt = format!("fixed\n<!-- /mode -->\n<!-- mode -->old<!-- /mode -->{rules}");
    let cleaned = without_old_snapshots(&prompt);
    assert!(cleaned.starts_with("fixed\n<!-- /mode -->"));
    assert!(!cleaned.contains("old"));
    assert!(cleaned.ends_with(rules));
    assert_eq!(
        without_old_snapshots("fixed <!-- mode -->unclosed"),
        "fixed <!-- mode -->unclosed"
    );
}

#[test]
fn visual_reply_guidance_is_optional_and_keeps_mode_contracts() {
    use crate::prefs::ReplyDisplay::*;
    for mode in [
        AgentMode::Plan,
        AgentMode::Build,
        AgentMode::Goal,
        AgentMode::Office,
    ] {
        let plain = reply_guidance(Markdown, mode, None);
        assert!(!plain.contains("root =") && !plain.contains("Components ("));
        let guidance = reply_guidance(Auto, mode, None);
        assert_eq!(
            guidance.contains("Prefer adaptive"),
            mode == AgentMode::Office
        );
        let expected: &[&str] = match mode {
            AgentMode::Build => &["Compare"],
            AgentMode::Plan => &["Options"],
            AgentMode::Goal => &["Targets"],
            AgentMode::Office => &["Trend", "Share"],
        };
        for prompt in [&guidance, &reply_guidance(Visual, mode, None)] {
            assert!(prompt.len() < 9500, "visual prompt: {} bytes", prompt.len());
            for feature in [
                "openui-lang",
                "openui-patch",
                "Form(",
                "@ToAssistant",
                "session_stats",
                "TabItem(",
                "Series(",
            ] {
                assert!(prompt.contains(feature), "missing {feature}");
            }
            for name in visual_catalog().cards.keys() {
                assert_eq!(prompt.matches(&format!("- {name} (")).count(), 1);
            }
            let mut parts = prompt.split("```openui\n");
            assert!(parts.next().unwrap().contains("Illustrative answer"));
            for name in expected {
                let (root, prose) = parts.next().unwrap().split_once("\n```").unwrap();
                assert!(root.starts_with(&format!("root = {name}(")));
                assert!(
                    !prose.trim().is_empty(),
                    "missing interpretation after {name}"
                );
            }
            assert!(parts.next().is_none());
        }
        assert!(
            !guidance.contains("submit_plan"),
            "tool names belong to schema-dependent guidance"
        );
        assert_eq!(
            guidance.contains("sheet and period"),
            mode == AgentMode::Office
        );
    }
}

#[test]
fn optional_observations_never_displace_current_work_or_advertise_hidden_tools() {
    let required = vec![
        ChatMessage::system("required"),
        ChatMessage::user("current objective"),
    ];
    let mut view = required.clone();
    let overlay = RequestMemory {
        observations: vec![
            ("workspace", "workspace: \"app\"\n".into()),
            ("skill", "skill: \"hidden\"\n".into()),
            ("agent", "agent: \"hidden\"\n".into()),
            ("module", "m".repeat(20_000)),
        ],
        ..Default::default()
    };
    overlay.add_observations(
        &mut view,
        agent_kernel::compaction::estimate_tokens(&required),
        None,
    );
    assert_eq!(view, required);
    overlay.add_observations(&mut view, 4000, None);
    assert_eq!(view.first(), required.first());
    assert_eq!(view.last(), required.last());
    let hint = view[1].content.as_deref().unwrap();
    assert!(hint.contains("workspace:") && hint.contains("[budget limited]"));
    assert!(!hint.contains("hidden"));
    assert!(agent_kernel::compaction::estimate_tokens(&view) <= 4000);
}

#[tokio::test]
async fn device_skill_hints_follow_the_tools_on_each_request() {
    let live = context(&ChatMessage::system("required"));
    live.set_observations(vec![
        ("computer", "computer-control".into()),
        ("browser_snapshot", "browser-control".into()),
    ]);
    let overlay = live.request_memory(&[]).await.unwrap();
    for (names, desktop, browser) in [
        (vec!["skill"], false, false),
        (vec!["computer", "browser_snapshot"], false, false),
        (vec!["skill", "computer"], true, false),
        (vec!["skill", "browser_snapshot"], false, true),
        (vec!["skill", "browser_snapshot", "computer"], true, true),
    ] {
        let tools: Vec<_> = names
            .iter()
            .map(|name| serde_json::json!({"function":{"name":name}}))
            .collect();
        let mut view = Vec::new();
        overlay.add_observations(&mut view, 16_000, Some(&serde_json::Value::Array(tools)));
        let hint = view
            .first()
            .and_then(|m| m.content.as_deref())
            .unwrap_or("");
        assert_eq!(
            hint.contains("skill: \"computer-control\""),
            desktop,
            "{names:?}"
        );
        assert_eq!(
            hint.contains("skill: \"browser-control\""),
            browser,
            "{names:?}"
        );
    }
}

#[tokio::test]
async fn desktop_skill_follows_the_live_turn_without_a_skill_call() {
    use husk_device::control::{ControlScope, Target};
    let system = ChatMessage::system("required");
    let live = context(&system);
    *live.mode.write().unwrap() = "build".into();
    let scope = Arc::new(ControlScope::new(|| true));
    live.attach_control(scope.clone());
    live.set_observations(vec![("computer", "computer-control".into())]);
    let tools = serde_json::json!([{"function":{"name":"computer"}},{"function":{"name":"skill"}}]);
    let user = ChatMessage::user("/computer read");
    let body = crate::skill::computer_instructions();
    assert!(body.contains("content_pending") && body.contains("base_snapshot_id"));
    for command in ["/computer read", "/电脑控制 read"] {
        scope.begin(crate::control::requested(command));
        let history = vec![system.clone(), ChatMessage::user(command)];
        let overlay = live.request_memory(&history).await.unwrap();
        let wire = live
            .request_messages(history.clone(), Some(&tools), None, &overlay)
            .unwrap();
        assert_eq!(wire.last(), history.last());
        assert_eq!(wire[1].content.as_deref().unwrap().matches(body).count(), 1);
        assert!(!wire.iter().any(|m| m
            .content
            .as_deref()
            .is_some_and(|s| s.contains("skill: \"computer-control\""))));
    }
    scope.begin(Target::Auto);
    assert!(!live.render_for(Some(&tools)).contains(body));
    scope.check("screenshot", true).unwrap();
    let desktop = serde_json::json!([{"function":{"name":"computer"}}]);
    assert!(live.render_for(Some(&desktop)).contains(body));
    assert!(!live.render_for(None).contains(body));
    assert!(!live
        .render_for(Some(&serde_json::json!([{"function":{"name":"skill"}}])))
        .contains(body));
    *live.mode.write().unwrap() = "plan".into();
    assert!(!live.render_for(Some(&tools)).contains(body));
    *live.mode.write().unwrap() = "build".into();
    for target in [Target::Browser, Target::Inactive, Target::Auto] {
        scope.begin(target);
        assert!(!live
            .render_for_request(Some(&tools), user.content.as_deref())
            .contains(body));
    }
}

#[tokio::test]
async fn explicit_browser_inlines_only_the_visible_bundled_skill() {
    use husk_device::control::{ControlScope, Target};
    let system = ChatMessage::system("required");
    let live = context(&system);
    *live.mode.write().unwrap() = "build".into();
    let scope = Arc::new(ControlScope::new(|| true));
    live.attach_control(scope.clone());
    live.set_observations(vec![("browser_snapshot", "browser-control".into())]);
    let tools =
        serde_json::json!([{"function":{"name":"browser_snapshot"}},{"function":{"name":"skill"}}]);
    let command = "/browser 打开百度";
    scope.begin(crate::control::requested(command));
    let history = vec![system, ChatMessage::user(command)];
    let overlay = live.request_memory(&history).await.unwrap();
    let wire = live
        .request_messages(history.clone(), Some(&tools), None, &overlay)
        .unwrap();
    let body = crate::skill::browser_instructions();
    assert!(body.contains("# Browser control"));
    assert_eq!(wire.last(), history.last());
    let guidance = wire[1].content.as_deref().unwrap();
    assert_eq!(guidance.matches(body).count(), 1);
    assert!(guidance.contains("browser-control skill already loaded"));
    assert!(!guidance.contains(crate::skill::computer_instructions()));
    assert!(!wire.iter().any(|m| m
        .content
        .as_deref()
        .is_some_and(|s| s.contains("skill: \"browser-control\""))));
    assert!(!live.render_for(None).contains(body));
    assert!(!live
        .render_for(Some(&serde_json::json!([{"function":{"name":"skill"}}])))
        .contains(body));
    *live.mode.write().unwrap() = "plan".into();
    assert!(!live.render_for(Some(&tools)).contains(body));
    *live.mode.write().unwrap() = "build".into();
    for target in [Target::Desktop, Target::Inactive, Target::Auto] {
        scope.begin(target);
        assert!(!live.render_for(Some(&tools)).contains(body));
    }
    scope.check("browser_open", true).unwrap();
    assert!(!live.render_for(Some(&tools)).contains(body));
}

#[test]
fn desktop_batch_guidance_follows_the_current_request() {
    let line = crate::tool_text::entry("computer")
        .guidance
        .as_deref()
        .unwrap();
    assert!(line.contains("`actions`") && line.contains("`observe`"));
    assert!(line.contains("read each screen") && line.contains("newly visible content"));
    for (mode, tool, expected) in [
        (AgentMode::Build, "computer", 1),
        (AgentMode::Build, "browser_snapshot", 0),
        (AgentMode::Plan, "computer", 0),
    ] {
        let schema = serde_json::json!([{"function": {"name": tool}}]);
        let mut rendered = String::new();
        crate::capabilities::Capabilities::from_schema(Some(&schema)).guidance(
            mode,
            false,
            None,
            &mut rendered,
        );
        assert_eq!(rendered.matches(line).count(), expected, "{rendered}");
    }
}

#[test]
fn stale_build_schema_does_not_recommend_writes_in_plan() {
    let context = context(&ChatMessage::system("fixed"));
    let schema = crate::session::base_registries().0.request_schema();
    let state = context.render_for(Some(&schema));
    for hidden in [
        "bash",
        "serena",
        "delegate",
        "link_workspace",
        "bg_run",
        "apply_patch",
        "computer",
    ] {
        assert!(!state.contains(&format!("`{hidden}`")), "{state}");
    }
    assert!(state.contains("`skill`") && state.contains("`batch_execute`"));
}

#[test]
fn adaptive_hints_respect_format_and_keep_user_content_out_of_system() {
    assert_eq!(presentation_hint("比较趋势，只要表格"), Some(PLAIN_REPLY));
    assert_eq!(
        presentation_hint("plain text calculator"),
        Some(PLAIN_REPLY)
    );
    assert_eq!(
        presentation_hint("修复这个函数\n```ts\n// calculator"),
        None
    );
    assert_eq!(presentation_hint("你好"), None);
    for (user, expected) in [
        ("比较方案", "criteria"),
        ("比较方案让我选", "@ToAssistant"),
        ("让我筛选表格", "@Filter"),
        ("上张图改成蓝色", "patch"),
        ("查看工具状态", "Query"),
        ("预算模拟", "locally"),
        ("分析收入趋势", "time data"),
    ] {
        let hint = presentation_hint(&format!("{user} PRIVATE_VALUE")).unwrap();
        assert!(hint.contains(expected) && !hint.contains("PRIVATE_VALUE"));
        use crate::prefs::ReplyDisplay::*;
        for mode in [
            AgentMode::Build,
            AgentMode::Plan,
            AgentMode::Office,
            AgentMode::Goal,
        ] {
            let prompt = reply_guidance(Auto, mode, Some(hint));
            assert!(prompt.len() < 9500);
            assert!(prompt.contains(hint));
            assert_eq!(prompt.matches("```openui").count(), 1);
            assert_eq!(
                reply_guidance(Markdown, mode, Some(hint)),
                reply_guidance(Visual, mode, Some(PLAIN_REPLY))
            );
        }
    }
}
