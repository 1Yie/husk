//! Stage-4 acceptance: the full ReAct loop runs headless on a scripted provider —
//! prompt → stream → tool call → tool result injected → re-sample → final
//! answer. No network, no display server.

use std::sync::Arc;

use agent_ipc::{AgentState, UiEvent};
use agent_testkit::ScriptedProvider;
use husk_host::command::UiCommand;
use husk_host::session::{SessionActor, SessionConfig};
use husk_llm::types::StreamChunk;

fn collect_script_tool_call_then_answer() -> Vec<Vec<StreamChunk>> {
    // Script 1: model emits a tool call to `list_dir` + Done.
    let tool_args = serde_json::json!({"path": "."}).to_string();
    let script1 = vec![
        StreamChunk::ContentDelta("Let me look at the workspace.".into()),
        StreamChunk::ToolCallDelta {
            slot: 0,
            id: Some("call_1".into()),
            name: Some("list_dir".into()),
            args_delta: tool_args,
        },
        StreamChunk::Done {
            prompt_tokens: Some(10),
            completion_tokens: Some(5),
            cached_tokens: None,
        },
    ];
    // Script 2: after the tool result, model answers + Done.
    let script2 = vec![
        StreamChunk::ContentDelta("The workspace has 2 entries.".into()),
        StreamChunk::Done {
            prompt_tokens: Some(20),
            completion_tokens: Some(8),
            cached_tokens: None,
        },
    ];
    vec![script1, script2]
}

#[tokio::test]
async fn headless_react_loop_drives_tool_then_answers() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.txt"), "x").unwrap();
    std::fs::write(dir.path().join("b.txt"), "y").unwrap();

    let stub = ScriptedProvider::new();
    for script in collect_script_tool_call_then_answer() {
        stub.push_script(script);
    }

    let (mut actor, mut channels) = SessionActor::spawn(SessionConfig {
        workspace_root: dir.path().to_path_buf(),
        paths: agent_paths::AppPaths::for_tests("kernel"),
        provider: Arc::new(stub),
        model: "test-model".into(),
        temperature: 0.0,
        permission_mode: "default".into(),
        agent_mode: "build".into(),
        track_dirty: false,
        thinking_level: None,
        thinking_level_map: None,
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
        provider_name: "test".into(),
    });

    // Drive one prompt through the actor.
    actor
        .handle(UiCommand::Prompt {
            text: "list files".into(),
        })
        .await;

    // Collect everything the kernel emitted.
    channels.event_rx.close();
    let mut events = Vec::new();
    while let Some(ev) = channels.event_rx.recv().await {
        events.push(ev);
    }

    // State machine passed through Reasoning → ExecutingTool → Finished.
    let states: Vec<&AgentState> = events
        .iter()
        .filter_map(|e| match e {
            UiEvent::StateChanged(s) => Some(s),
            _ => None,
        })
        .collect();
    assert!(states.iter().any(|s| matches!(s, AgentState::Reasoning)));
    assert!(states
        .iter()
        .any(|s| matches!(s, AgentState::ExecutingTool { .. })));
    assert!(matches!(states.last(), Some(AgentState::Finished)));

    // The tool ran and its result went back to the model.
    let tool_started = events
        .iter()
        .any(|e| matches!(e, UiEvent::ToolCallStarted { name, .. } if name == "list_dir"));
    let tool_done = events.iter().any(
        |e| matches!(e, UiEvent::ToolCallFinished { name, ok: true, .. } if name == "list_dir"),
    );
    assert!(tool_started && tool_done);

    // Final assistant text arrived.
    assert!(events
        .iter()
        .any(|e| matches!(e, UiEvent::AssistantMessage(t) if t.contains("2 entries"))));

    assert!(events.iter().any(|e| matches!(
        e,
        UiEvent::Usage {
            completion_tokens: 8,
            ..
        }
    )));

    // History now holds: system, user, assistant(tool_call), tool result, assistant(answer).
    assert!(actor.history_len() >= 5);
}

#[tokio::test]
async fn system_prompt_is_rendered_with_workspace_and_git() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("marker.txt"), "x").unwrap();
    let stub = ScriptedProvider::new();
    stub.script_text("ok");

    let (mut actor, _c) = SessionActor::spawn(SessionConfig {
        workspace_root: dir.path().to_path_buf(),
        paths: agent_paths::AppPaths::for_tests("kernel"),
        provider: Arc::new(stub),
        model: "m".into(),
        temperature: 0.0,
        permission_mode: "default".into(),
        agent_mode: "build".into(),
        track_dirty: false,
        thinking_level: None,
        thinking_level_map: None,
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
        provider_name: "test".into(),
    });
    actor.handle(UiCommand::Prompt { text: "hi".into() }).await;
    let fixed = actor.history()[0].content.as_deref().unwrap();
    assert!(!fixed.contains("marker.txt"));
    assert!(fixed.starts_with("<!-- husk-system:v3 -->"));
    assert!(actor.history_len() >= 3);
}

#[tokio::test]
async fn steer_between_turns_becomes_a_prompt() {
    let dir = tempfile::tempdir().unwrap();
    let stub = ScriptedProvider::new();
    stub.script_text("first");
    stub.script_text("steered answer");

    let (mut actor, mut channels) = SessionActor::spawn(SessionConfig {
        workspace_root: dir.path().to_path_buf(),
        paths: agent_paths::AppPaths::for_tests("kernel"),
        provider: Arc::new(stub),
        model: "m".into(),
        temperature: 0.0,
        permission_mode: "default".into(),
        agent_mode: "build".into(),
        track_dirty: false,
        thinking_level: None,
        thinking_level_map: None,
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
        provider_name: "test".into(),
    });

    actor.handle(UiCommand::Prompt { text: "one".into() }).await;
    // Between turns a Steer acts like a Prompt.
    actor
        .handle(UiCommand::Steer {
            text: "actually do X".into(),
        })
        .await;

    channels.event_rx.close();
    let mut all = Vec::new();
    while let Some(ev) = channels.event_rx.recv().await {
        all.push(ev);
    }
    let texts: Vec<String> = all
        .iter()
        .filter_map(|e| match e {
            UiEvent::AssistantMessage(t) => Some(t.clone()),
            _ => None,
        })
        .collect();
    assert!(texts.iter().any(|t| t == "steered answer"));
}

/// The reload bug: reasoning was streamed live but never stored, so a
/// reopened session showed no 思考过程 at all. Each round's trace now rides
/// its own assistant row — including a tool-calling round, whose row carries
/// no visible text and whose trace is therefore the *only* thing that makes
/// the round's thinking replayable.
#[tokio::test]
async fn reasoning_traces_persist_for_replay() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.txt"), "x").unwrap();

    let stub = ScriptedProvider::new();
    // Round 1: think, then call a tool (no text of its own).
    stub.push_script(vec![
        StreamChunk::ReasoningDelta("先看看目录里".into()),
        StreamChunk::ReasoningDelta("有什么文件。".into()),
        StreamChunk::ToolCallDelta {
            slot: 0,
            id: Some("call_1".into()),
            name: Some("list_dir".into()),
            args_delta: serde_json::json!({"path": "."}).to_string(),
        },
        StreamChunk::Done {
            prompt_tokens: Some(10),
            completion_tokens: Some(4),
            cached_tokens: None,
        },
    ]);
    // Round 2: think, then answer.
    stub.push_script(vec![
        StreamChunk::ReasoningDelta("目录里有 a.txt。".into()),
        StreamChunk::ContentDelta("工作区有 1 个文件。".into()),
        StreamChunk::Done {
            prompt_tokens: Some(20),
            completion_tokens: Some(6),
            cached_tokens: None,
        },
    ]);

    let (mut actor, _c) = SessionActor::spawn(SessionConfig {
        workspace_root: dir.path().to_path_buf(),
        paths: agent_paths::AppPaths::for_tests("kernel"),
        provider: Arc::new(stub),
        model: "test-model".into(),
        temperature: 0.0,
        permission_mode: "default".into(),
        agent_mode: "build".into(),
        track_dirty: false,
        thinking_level: None,
        thinking_level_map: None,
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
        provider_name: "test".into(),
    });
    actor
        .handle(UiCommand::Prompt {
            text: "list files".into(),
        })
        .await;

    let traces: Vec<&str> = actor
        .history()
        .iter()
        .filter_map(|m| m.reasoning.as_deref())
        .collect();
    assert_eq!(
        traces,
        vec!["先看看目录里有什么文件。", "目录里有 a.txt。"],
        "each round keeps its own trace, in order"
    );

    let tool_round = actor
        .history()
        .iter()
        .find(|m| m.tool_calls.is_some() && m.content.is_none())
        .expect("the tool-calling round row");
    assert_eq!(
        tool_round.reasoning.as_deref(),
        Some("先看看目录里有什么文件。"),
        "a round with no text must still carry its trace — otherwise its          thinking block vanishes on reload"
    );
}

/// Subagents reach the model the same way skills do: a catalog row per
/// manifest (name, description, scope), rendered from the live directory so a
/// manifest added mid-session appears after the next turn. Without it
/// `agent: "<name>"` could only target names the model guessed.
#[tokio::test]
async fn subagent_catalog_is_in_the_prompt_and_refreshes() {
    let dir = tempfile::tempdir().unwrap();
    let write_agent = |name: &str, desc: &str| {
        let p = dir.path().join(".husk/agents");
        std::fs::create_dir_all(&p).unwrap();
        std::fs::write(
            p.join(format!("{name}.md")),
            format!("---\nname: {name}\ndescription: {desc}\n---\n\nYou are {name}.\n"),
        )
        .unwrap();
    };
    write_agent("helper", "project-local helper agent");

    let stub = Arc::new(ScriptedProvider::new());
    stub.script_text("ok");
    stub.script_text("ok");
    let (mut actor, _c) = SessionActor::spawn(SessionConfig {
        workspace_root: dir.path().to_path_buf(),
        // This test writes its manifest under `.husk/agents`, so the session
        // must resolve its workspace state dir to the same name.
        paths: agent_paths::AppPaths::new(dir.path().join("husk"), dir.path(), ".husk"),
        provider: stub.clone(),
        model: "m".into(),
        temperature: 0.0,
        permission_mode: "default".into(),
        agent_mode: "build".into(),
        track_dirty: false,
        thinking_level: None,
        thinking_level_map: None,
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
        provider_name: "test".into(),
    });

    actor
        .handle(UiCommand::Prompt {
            text: "hello".into(),
        })
        .await;
    let system = stub.seen_messages.lock().unwrap()[0].join(" ");
    assert!(
        system.contains("`helper`"),
        "catalog misses the manifest:\n{system}"
    );
    assert!(system.contains("project-local helper agent"), "{system}");
    assert!(system.contains("(project)"), "{system}");
    // Builtins are still listed so `agent: "review"` keeps working.
    assert!(
        system.contains("`review`") && system.contains("(built-in)"),
        "{system}"
    );

    // A manifest added mid-session shows up after the next turn.
    write_agent("later", "added while the session was open");
    actor.handle(UiCommand::Prompt { text: "hi".into() }).await;
    let system = stub.seen_messages.lock().unwrap()[1].join(" ");
    assert!(
        system.contains("`later`"),
        "catalog did not refresh:\n{system}"
    );
    assert!(system.contains("`helper`"), "{system}");
}

/// Skills reach the model by progressive disclosure: the request carries
/// a catalog (name + description) so it can *choose*, and the `skill` tool
/// fetches the body on demand. Without this the model never learned that any
/// skill existed — the feature was user-only (`$name` / `/name`).
#[tokio::test]
async fn skill_catalog_is_in_the_prompt_and_refreshes() {
    let dir = tempfile::tempdir().unwrap();
    let write_skill = |name: &str, desc: &str, body: &str| {
        let p = dir.path().join(".agents/skills").join(name);
        std::fs::create_dir_all(&p).unwrap();
        std::fs::write(
            p.join("SKILL.md"),
            format!("---\nname: {name}\ndescription: {desc}\n---\n\n{body}\n"),
        )
        .unwrap();
    };
    let demo_body = "Private steps for the stage-4 suite.";
    let later_body = "Use apply_patch to write skill-output.txt.";
    write_skill(
        "demo-skill",
        "a demo skill for the stage-4 suite",
        demo_body,
    );

    let stub = Arc::new(ScriptedProvider::new());
    stub.script_text("ok");
    stub.script_text("ok");
    let (mut actor, _c) = SessionActor::spawn(SessionConfig {
        workspace_root: dir.path().to_path_buf(),
        paths: agent_paths::AppPaths::for_tests("kernel"),
        provider: stub.clone(),
        model: "m".into(),
        temperature: 0.0,
        permission_mode: "default".into(),
        agent_mode: "build".into(),
        track_dirty: false,
        thinking_level: None,
        thinking_level_map: None,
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
        provider_name: "test".into(),
    });

    let system = actor.history()[0].content.clone().unwrap_or_default();
    assert!(!system.contains("demo-skill"));
    actor
        .handle(UiCommand::Prompt {
            text: "hello".into(),
        })
        .await;
    // The fixed instructions explain discovery. The disposable index carries
    // metadata only, and must agree with the tools offered on this request.
    let request = |i: usize| stub.seen_messages.lock().unwrap()[i].join("\n");
    let first = request(0);
    assert!(first.contains("`skill`") && first.contains("`skill(list=true"));
    assert!(stub.tool_names.lock().unwrap()[0]
        .iter()
        .any(|n| n == "skill"));
    assert!(first.contains("`demo-skill`") && first.contains("a demo skill for the stage-4 suite"));
    assert!(!first.contains(demo_body) && !first.contains("`later-skill`"));

    // A skill added mid-session must appear on the very next turn.
    write_skill("later-skill", "added after the session started", later_body);
    actor.handle(UiCommand::Prompt { text: "hi".into() }).await;
    let second = request(1);
    assert!(
        second.contains("`later-skill`") && second.contains("added after the session started"),
        "catalog did not refresh:\n{second}"
    );
    assert!(second.contains("`demo-skill`") && !second.contains(demo_body));
    assert!(!second.contains(later_body));

    // Reading the new procedure is allowed. Following its write instruction
    // still requires permission from the live gate.
    actor
        .handle(UiCommand::SetPermissionMode {
            mode: "readOnly".into(),
        })
        .await;
    for (name, args) in [
        ("skill", serde_json::json!({"name": "later-skill"})),
        (
            "apply_patch",
            serde_json::json!({
                "patch": "*** Begin Patch\n*** Add File: skill-output.txt\n+written\n*** End Patch\n"
            }),
        ),
    ] {
        stub.push_script(vec![
            StreamChunk::ToolCallDelta {
                slot: 0,
                id: Some(format!("call_{name}")),
                name: Some(name.into()),
                args_delta: args.to_string(),
            },
            StreamChunk::Done {
                prompt_tokens: None,
                completion_tokens: None,
                cached_tokens: None,
            },
        ]);
    }
    stub.script_text("done");
    tokio::time::timeout(
        std::time::Duration::from_secs(15),
        actor.handle(UiCommand::Prompt {
            text: "Inspect the new procedure".into(),
        }),
    )
    .await
    .expect("a read-only skill load and a denied write require no approval");
    assert!(!request(2).contains(later_body));
    assert!(request(3).contains(later_body));
    let denied = actor
        .history()
        .iter()
        .find(|m| m.tool_call_id.as_deref() == Some("call_apply_patch"))
        .expect("the write must reach the permission gate");
    assert_eq!(denied.is_error, Some(true));
    assert!(denied
        .content
        .as_deref()
        .unwrap_or_default()
        .contains("readOnly"));
    assert!(!dir.path().join("skill-output.txt").exists());
}

/// The composer's parked queue lives in the actor: `SetQueued` replaces it
/// (echoed via `QueuedPrompts`), and a finished `Prompt` turn drains each
/// parked entry as its own fresh prompt — one per turn, in order.
#[tokio::test]
async fn queued_prompts_drain_one_per_turn() {
    let dir = tempfile::tempdir().unwrap();
    let stub = ScriptedProvider::new();
    stub.script_text("answer p0");
    stub.script_text("answer q1");
    stub.script_text("answer q2");
    stub.script_text("first copy");
    stub.script_text("second copy");

    let (mut actor, mut channels) = SessionActor::spawn(SessionConfig {
        workspace_root: dir.path().to_path_buf(),
        paths: agent_paths::AppPaths::for_tests("kernel"),
        provider: Arc::new(stub),
        model: "m".into(),
        temperature: 0.0,
        permission_mode: "default".into(),
        agent_mode: "build".into(),
        track_dirty: false,
        thinking_level: None,
        thinking_level_map: None,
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
        provider_name: "test".into(),
    });

    actor
        .handle(UiCommand::SetQueued {
            expected: vec![],
            items: vec!["queued one".into(), "queued two".into()],
        })
        .await;
    actor
        .handle(UiCommand::Prompt {
            text: "direct prompt".into(),
        })
        .await;
    actor
        .handle(UiCommand::SetQueued {
            expected: vec!["queued one".into(), "queued two".into()],
            items: vec!["queued two".into()],
        })
        .await;
    assert!(actor.queue_writer().lock().unwrap().is_empty());
    actor
        .handle(UiCommand::SetQueued {
            expected: vec![],
            items: vec!["same".into()],
        })
        .await;
    actor
        .handle(UiCommand::Enqueue {
            text: "same".into(),
        })
        .await;

    channels.event_rx.close();
    let mut events = Vec::new();
    while let Some(ev) = channels.event_rx.recv().await {
        events.push(ev);
    }

    // Identical text still represents two independent turns.
    let prompts: Vec<&str> = events
        .iter()
        .filter_map(|e| match e {
            UiEvent::UserPrompt(t) => Some(t.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(
        prompts,
        ["direct prompt", "queued one", "queued two", "same", "same"]
    );

    // The queue emptied: echoes go [full list] → [one popped] → [empty].
    let queue_snapshots: Vec<&Vec<String>> = events
        .iter()
        .filter_map(|e| match e {
            UiEvent::QueuedPrompts { items } => Some(items),
            _ => None,
        })
        .collect();
    assert_eq!(queue_snapshots.len(), 7);
    assert_eq!(queue_snapshots[0].len(), 2);
    assert_eq!(queue_snapshots[1].len(), 1);
    assert!(queue_snapshots[2].is_empty());
    assert_eq!(queue_snapshots[3].as_slice(), ["same"]);
    assert_eq!(queue_snapshots[4].as_slice(), ["same", "same"]);
    assert_eq!(queue_snapshots[5].as_slice(), ["same"]);
    assert!(queue_snapshots[6].is_empty());
}

husk_store::isolate_test_storage!();
