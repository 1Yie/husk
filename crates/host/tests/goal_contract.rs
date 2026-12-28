//! Goal contract: in `goal` mode a turn that goes quiet without declaring a
//! completion or a blocker is pushed back to work, but only a bounded number
//! of times. These tests pin that cap so the turn loop can be restructured
//! without changing how often the model is nudged.
use std::sync::Arc;

use agent_ipc::UiEvent;
use husk_host::command::UiCommand;
use husk_host::session::{SessionActor, SessionConfig};
use husk_llm::types::NoticeKind;

use agent_testkit::ScriptedProvider;
use husk_llm::types::StreamChunk;

fn tool_call(name: &str, args: serde_json::Value) -> Vec<StreamChunk> {
    vec![
        StreamChunk::ToolCallDelta {
            slot: 0,
            id: Some("call_1".into()),
            name: Some(name.into()),
            args_delta: args.to_string(),
        },
        StreamChunk::Done {
            prompt_tokens: Some(5),
            completion_tokens: Some(5),
            cached_tokens: None,
        },
    ]
}

fn spawn(
    dir: &std::path::Path,
    stub: Arc<ScriptedProvider>,
    agent_mode: &str,
) -> (
    SessionActor,
    agent_kernel::channels::UiChannels<husk_host::command::UiCommand>,
) {
    SessionActor::spawn(SessionConfig {
        workspace_root: dir.to_path_buf(),
        paths: agent_paths::AppPaths::for_tests("kernel"),
        provider: stub,
        model: "test-model".into(),
        temperature: 0.0,
        permission_mode: "bypassPermissions".into(),
        agent_mode: agent_mode.into(),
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
    })
}

fn hidden_texts(actor: &SessionActor) -> Vec<String> {
    actor
        .history()
        .iter()
        .filter(|m| m.notice == Some(NoticeKind::Hidden))
        .filter_map(|m| m.content.clone())
        .filter(|c| c.contains(husk_coding::tool_catalog::PROMPTS.goal_nudge.as_str()))
        .collect()
}

/// A model that never declares and never blocks is nudged exactly
/// `MAX_GOAL_FOLLOWUPS` times, then the turn is allowed to end.
#[tokio::test]
async fn undeclared_goal_is_nudged_up_to_the_cap_then_released() {
    let dir = tempfile::tempdir().unwrap();
    // Every sampling round answers in prose and calls no tool.
    let stub = Arc::new(ScriptedProvider::new());
    for _ in 0..20 {
        stub.script_text("still thinking");
    }
    let (mut actor, mut ch) = spawn(dir.path(), stub.clone(), "goal");

    actor
        .handle(UiCommand::Prompt {
            text: "make progress".into(),
        })
        .await;

    // One initial round plus one per nudge.
    const CAP: usize = 8;
    assert_eq!(hidden_texts(&actor).len(), CAP, "nudge count");
    assert_eq!(stub.calls.lock().unwrap().len(), CAP + 1, "sampling rounds");

    // The turn did finish: the terminal state was reached.
    ch.event_rx.close();
    let mut finished = false;
    while let Some(ev) = ch.event_rx.recv().await {
        if matches!(ev, UiEvent::AssistantMessage(_)) {
            finished = true;
        }
    }
    assert!(finished, "the released turn must end with an answer");
    assert!(actor.history().iter().any(|m| m
        .content
        .as_deref()
        .is_some_and(|t| t.contains("尚未声明完成或阻塞"))));
}

#[tokio::test]
async fn first_declaration_ends_the_turn_and_pairs_later_calls() {
    let dir = tempfile::tempdir().unwrap();
    let stub = Arc::new(ScriptedProvider::new());
    let mut script = tool_call(
        "goal_blocked",
        serde_json::json!({"reason":"missing decision"}),
    );
    script.insert(
        1,
        StreamChunk::ToolCallDelta {
            slot: 1,
            id: Some("late".into()),
            name: Some("goal_complete".into()),
            args_delta: serde_json::json!({"summary":"overwritten"}).to_string(),
        },
    );
    stub.push_script(script);
    let (mut actor, _ch) = spawn(dir.path(), stub.clone(), "goal");
    actor.handle(UiCommand::Prompt { text: "run".into() }).await;
    assert_eq!(stub.calls.lock().unwrap().len(), 1);
    assert!(actor
        .history()
        .iter()
        .any(|m| m.tool_call_id.as_deref() == Some("late")));
    assert!(actor
        .history()
        .last()
        .unwrap()
        .content
        .as_deref()
        .unwrap()
        .contains("missing decision"));
}

#[tokio::test]
async fn missing_or_blank_evidence_keeps_goal_open_for_correction() {
    for args in [
        serde_json::json!({"summary":"premature"}),
        serde_json::json!({"summary":"premature","reported_evidence":"  "}),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let stub = Arc::new(ScriptedProvider::new());
        stub.push_script(tool_call("goal_complete", args));
        let mut retry = tool_call(
            "goal_complete",
            serde_json::json!({"summary":"done","reported_evidence":"checked both files"}),
        );
        if let StreamChunk::ToolCallDelta { id, .. } = &mut retry[0] {
            *id = Some("corrected".into());
        }
        stub.push_script(retry);
        let (mut actor, _ch) = spawn(dir.path(), stub.clone(), "goal");
        actor.handle(UiCommand::Prompt { text: "run".into() }).await;
        assert_eq!(stub.calls.lock().unwrap().len(), 2);
        let history = actor.history();
        let report = history.last().unwrap().content.as_deref().unwrap();
        assert!(report.contains("模型自报") && report.contains("checked both files"));
        assert!(!report.contains("premature"));
    }
}

husk_store::isolate_test_storage!();
