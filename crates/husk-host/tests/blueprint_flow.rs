//! Blueprint acceptance: the system prompt carries the node index only when
//! `.blueprint/` exists, the `blueprint` tool is offered in plan mode, and a
//! turn whose writes break a blueprint rule buys exactly one hidden rework
//! round plus a persisted report.

use std::sync::Arc;

use agent_ipc::UiEvent;
use agent_llm::types::{NoticeKind, StreamChunk};
use agent_testkit::ScriptedProvider;
use husk_host::command::UiCommand;
use husk_host::session::{SessionActor, SessionConfig};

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

fn write(root: &std::path::Path, rel: &str, text: &str) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
}

fn system_prompt(actor: &SessionActor) -> String {
    actor.history()[0].content.clone().unwrap_or_default()
}

fn hidden_texts(actor: &SessionActor) -> Vec<String> {
    actor
        .history()
        .iter()
        .filter(|m| m.notice == Some(NoticeKind::Hidden))
        .filter_map(|m| m.content.clone())
        .collect()
}

#[tokio::test]
async fn no_blueprint_dir_means_no_index_and_no_check() {
    let dir = tempfile::tempdir().unwrap();
    let stub = Arc::new(ScriptedProvider::new().with_script(tool_call(
        "apply_patch",
        serde_json::json!({"patch": "*** Begin Patch\n*** Add File: loose/a.rs\n+fn a() {}\n*** End Patch\n"}),
    )));
    stub.script_text("done");
    let (mut actor, _ch) = spawn(dir.path(), stub.clone(), "build");

    assert!(system_prompt(&actor).contains("architecture layer off"));
    actor
        .handle(UiCommand::Prompt {
            text: "add a".into(),
        })
        .await;
    assert_eq!(stub.calls.lock().unwrap().len(), 2, "no rework round");
    assert!(hidden_texts(&actor).is_empty());
}

#[tokio::test]
async fn index_in_prompt_and_tool_in_plan_mode() {
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        ".blueprint/core.md",
        "+++\nowns = [\"src/**\"]\n+++\nCore engine.\n",
    );
    let stub = Arc::new(ScriptedProvider::new());
    stub.script_text("ok");
    let (mut actor, _ch) = spawn(dir.path(), stub.clone(), "plan");

    let prompt = system_prompt(&actor);
    assert!(
        prompt.contains("- core — Core engine. [src/**]"),
        "{prompt}"
    );
    actor
        .handle(UiCommand::Prompt {
            text: "where?".into(),
        })
        .await;
    let names = stub.tool_names.lock().unwrap()[0].clone();
    assert!(names.contains(&"blueprint".to_string()), "{names:?}");

    // A node added between turns reaches the next request's prompt.
    write(
        dir.path(),
        ".blueprint/ui.md",
        "+++\nowns = [\"web/**\"]\n+++\nThe web shell.\n",
    );
    stub.script_text("ok");
    actor
        .handle(UiCommand::Prompt {
            text: "again".into(),
        })
        .await;
    assert!(system_prompt(&actor).contains("- ui — The web shell."));
}

/// An unowned new file is a blueprint error: one hidden rework nudge, then
/// (still broken) the turn ends with the report event and a persisted row.
#[tokio::test]
async fn rule_violation_buys_one_rework_round_then_reports() {
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        ".blueprint/core.md",
        "+++\nowns = [\"src/**\"]\n+++\nCore engine.\n",
    );
    let stub = Arc::new(ScriptedProvider::new().with_script(tool_call(
        "apply_patch",
        serde_json::json!({"patch": "*** Begin Patch\n*** Add File: loose/a.rs\n+fn a() {}\n*** End Patch\n"}),
    )));
    stub.script_text("added it");
    // Rework round: the model answers without fixing.
    stub.script_text("left as is");
    let (mut actor, mut ch) = spawn(dir.path(), stub.clone(), "build");

    actor
        .handle(UiCommand::Prompt {
            text: "add a".into(),
        })
        .await;

    assert_eq!(
        stub.calls.lock().unwrap().len(),
        3,
        "exactly one rework round"
    );
    let hidden = hidden_texts(&actor);
    assert_eq!(hidden.len(), 1, "{hidden:?}");
    assert!(hidden[0].contains("loose/a.rs"), "{}", hidden[0]);

    ch.event_rx.close();
    let mut report = None;
    let (mut report_at, mut final_at) = (None, None);
    let mut idx = 0;
    while let Some(ev) = ch.event_rx.recv().await {
        match ev {
            UiEvent::Custom { kind, payload } if kind == "blueprint_report" => {
                report = Some((
                    payload["errors"].as_u64().unwrap(),
                    payload["text"].as_str().unwrap().to_string(),
                ));
                report_at = Some(idx);
            }
            UiEvent::AssistantMessage(_) => final_at = Some(idx),
            _ => {}
        }
        idx += 1;
    }
    // The report lands behind the final message (the reverse of the plan card).
    assert!(
        report_at.unwrap() > final_at.unwrap(),
        "report must follow the final message"
    );
    let (errors, text) = report.expect("blueprint_report emitted");
    assert_eq!(errors, 1);
    assert!(text.contains("belongs to no node"), "{text}");
    assert!(
        actor
            .history()
            .iter()
            .any(|m| m.notice == Some(NoticeKind::Error)
                && m.content
                    .as_deref()
                    .is_some_and(|c| c.contains("loose/a.rs"))),
        "report row persisted"
    );
}

/// A rework that fixes the violation (here: claiming the path in the node)
/// ends the turn cleanly — no report. The fix goes through `blueprint_edit`:
/// the patch tools refuse `.blueprint/` paths.
#[tokio::test]
async fn fixed_violation_ends_clean() {
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        ".blueprint/core.md",
        "+++\nowns = [\"src/**\"]\n+++\nCore engine.\n",
    );
    let stub = Arc::new(ScriptedProvider::new().with_script(tool_call(
        "apply_patch",
        serde_json::json!({"patch": "*** Begin Patch\n*** Add File: loose/a.rs\n+fn a() {}\n*** End Patch\n"}),
    )));
    stub.script_text("added it");
    stub.push_script(tool_call(
        "blueprint_edit",
        serde_json::json!({"action": "update", "node": "core", "owns": ["src/**", "loose/**"], "reason": "claim loose/"}),
    ));
    stub.script_text("claimed loose/ in core");
    let (mut actor, mut ch) = spawn(dir.path(), stub.clone(), "build");

    actor
        .handle(UiCommand::Prompt {
            text: "add a".into(),
        })
        .await;

    assert_eq!(stub.calls.lock().unwrap().len(), 4);
    assert!(
        std::fs::read_to_string(dir.path().join(".blueprint/core.md"))
            .unwrap()
            .contains("loose/**"),
        "the staged edit committed"
    );
    ch.event_rx.close();
    while let Some(ev) = ch.event_rx.recv().await {
        assert!(
            !matches!(&ev, UiEvent::Custom { kind, .. } if kind == "blueprint_report"),
            "clean turn must not report: {ev:?}"
        );
    }
}

/// Goal mode: a `goal_complete` declared over a blueprint error is
/// withdrawn — the model is pushed back and has to declare again.
#[tokio::test]
async fn goal_completion_is_reopened_on_violation() {
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        ".blueprint/core.md",
        "+++\nowns = [\"src/**\"]\n+++\nCore engine.\n",
    );
    let stub = Arc::new(ScriptedProvider::new().with_script(tool_call(
        "apply_patch",
        serde_json::json!({"patch": "*** Begin Patch\n*** Add File: loose/a.rs\n+fn a() {}\n*** End Patch\n"}),
    )));
    stub.push_script(tool_call(
        "goal_complete",
        serde_json::json!({"summary": "added a"}),
    ));
    // Rework round: no fix, no declaration → the goal contract pushes back…
    stub.script_text("hmm");
    // …and the model declares the blocker this time.
    stub.push_script(tool_call(
        "goal_blocked",
        serde_json::json!({"reason": "needs an owner decision"}),
    ));
    let (mut actor, _ch) = spawn(dir.path(), stub.clone(), "goal");

    actor
        .handle(UiCommand::Prompt {
            text: "add a".into(),
        })
        .await;

    let hidden = hidden_texts(&actor);
    assert!(hidden[0].contains("完成宣告已撤回"), "{hidden:?}");
    assert!(
        hidden.iter().any(|h| h.contains("目标尚未宣告完成")),
        "the re-opened goal was pushed back: {hidden:?}"
    );
    assert_eq!(stub.calls.lock().unwrap().len(), 4);
    assert!(actor.history().iter().any(|m| m
        .content
        .as_deref()
        .is_some_and(|text| text.contains("目标受阻"))));
}

#[tokio::test]
async fn repeated_invalid_goal_claim_reports_failed_validation() {
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        ".blueprint/core.md",
        "+++\nowns = [\"src/**\"]\n+++\nCore engine.\n",
    );
    let stub = Arc::new(ScriptedProvider::new().with_script(tool_call(
        "apply_patch",
        serde_json::json!({"patch": "*** Begin Patch\n*** Add File: loose/a.rs\n+fn a() {}\n*** End Patch\n"}),
    )));
    stub.push_script(tool_call(
        "goal_complete",
        serde_json::json!({"summary": "added a"}),
    ));
    stub.push_script(tool_call(
        "goal_complete",
        serde_json::json!({"summary":"still no owner"}),
    ));
    let (mut actor, _ch) = spawn(dir.path(), stub.clone(), "goal");
    actor
        .handle(UiCommand::Prompt {
            text: "add a".into(),
        })
        .await;
    assert_eq!(stub.calls.lock().unwrap().len(), 3);
    assert!(actor
        .history()
        .iter()
        .any(|m| m.role == agent_llm::Role::Assistant
            && m.content
                .as_deref()
                .is_some_and(|t| t.contains("目标验收未通过"))));
}

/// `bash` writes never reach the hunk tracker; the turn-start file snapshot
/// still catches a file it created outside every node.
#[tokio::test]
async fn bash_created_file_outside_every_node_is_caught() {
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        ".blueprint/core.md",
        "+++\nowns = [\"src/**\"]\n+++\nCore engine.\n",
    );
    let stub = Arc::new(ScriptedProvider::new().with_script(tool_call(
        "bash",
        serde_json::json!({"command": "mkdir -p loose && echo x > loose/b.rs"}),
    )));
    stub.script_text("made it");
    stub.script_text("left as is");
    let (mut actor, _ch) = spawn(dir.path(), stub.clone(), "build");

    actor
        .handle(UiCommand::Prompt {
            text: "make b".into(),
        })
        .await;

    let hidden = hidden_texts(&actor);
    assert_eq!(hidden.len(), 1, "{hidden:?}");
    assert!(hidden[0].contains("loose/b.rs"), "{}", hidden[0]);
}

const APP_NODE: &str = "+++\nowns = [\"app/**\"]\nforbidden_deps = [\"tauri*\"]\n+++\nApp.\n";

/// `cargo add`-style edit: bash rewrites an EXISTING manifest to pull in a
/// forbidden dependency. The file was not created, so only the baseline's
/// mtime/size diff can see it.
#[tokio::test]
async fn bash_edit_of_existing_manifest_is_caught() {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), ".blueprint/app.md", APP_NODE);
    write(
        dir.path(),
        "app/Cargo.toml",
        "[package]\nname = \"app\"\n[dependencies]\n",
    );
    write(dir.path(), "app/src/lib.rs", "");
    let stub = Arc::new(ScriptedProvider::new().with_script(tool_call(
        "bash",
        serde_json::json!({"command": "printf 'tauri = \"2\"\\n' >> app/Cargo.toml"}),
    )));
    stub.script_text("added tauri");
    stub.script_text("left as is");
    let (mut actor, _ch) = spawn(dir.path(), stub.clone(), "build");

    actor
        .handle(UiCommand::Prompt {
            text: "add tauri".into(),
        })
        .await;

    let hidden = hidden_texts(&actor);
    assert_eq!(hidden.len(), 1, "{hidden:?}");
    assert!(hidden[0].contains("tauri"), "{}", hidden[0]);
    assert_eq!(stub.calls.lock().unwrap().len(), 3, "one rework round");
}

/// A violation that already existed before the turn is not this turn's to
/// fix: an unrelated new file in the same node must not buy a rework round.
#[tokio::test]
async fn preexisting_violation_does_not_block_unrelated_edit() {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), ".blueprint/app.md", APP_NODE);
    write(
        dir.path(),
        "app/Cargo.toml",
        "[package]\nname = \"app\"\n[dependencies]\ntauri = \"2\"\n",
    );
    let stub = Arc::new(ScriptedProvider::new().with_script(tool_call(
        "apply_patch",
        serde_json::json!({"patch": "*** Begin Patch\n*** Add File: app/src/b.rs\n+fn b() {}\n*** End Patch\n"}),
    )));
    stub.script_text("added b");
    let (mut actor, _ch) = spawn(dir.path(), stub.clone(), "build");

    actor
        .handle(UiCommand::Prompt {
            text: "add b".into(),
        })
        .await;

    assert_eq!(stub.calls.lock().unwrap().len(), 2, "no rework round");
    assert!(hidden_texts(&actor).is_empty());
}

/// The switch is per session: a session switched off sees no index, runs no
/// turn-end check, and a bad write in it is not reworked — while the same
/// workspace's default session still is.
#[tokio::test]
async fn switch_off_session_skips_index_and_check() {
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        ".blueprint/core.md",
        "+++\nowns = [\"src/**\"]\n+++\nCore engine.\n",
    );
    let stub = Arc::new(ScriptedProvider::new().with_script(tool_call(
        "apply_patch",
        serde_json::json!({"patch": "*** Begin Patch\n*** Add File: loose/a.rs\n+fn a() {}\n*** End Patch\n"}),
    )));
    stub.script_text("added it");
    let (mut actor, _ch) = spawn(dir.path(), stub.clone(), "build");

    actor
        .handle(UiCommand::SetBlueprintEnabled { enabled: false })
        .await;

    assert!(system_prompt(&actor).contains("architecture layer off"));
    assert!(!system_prompt(&actor).contains("- core —"));

    actor
        .handle(UiCommand::Prompt {
            text: "add a".into(),
        })
        .await;

    assert_eq!(stub.calls.lock().unwrap().len(), 2, "no rework round");
    assert!(hidden_texts(&actor).is_empty());
}

/// Switching a live session back on re-renders its index at once, so the
/// next request already carries the nodes.
#[tokio::test]
async fn switch_on_renders_index_immediately() {
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        ".blueprint/core.md",
        "+++\nowns = [\"src/**\"]\n+++\nCore engine.\n",
    );
    let stub = Arc::new(ScriptedProvider::new());
    stub.script_text("ok");
    let (mut actor, _ch) = spawn(dir.path(), stub.clone(), "build");

    actor
        .handle(UiCommand::SetBlueprintEnabled { enabled: false })
        .await;
    assert!(!system_prompt(&actor).contains("- core —"));

    actor
        .handle(UiCommand::SetBlueprintEnabled { enabled: true })
        .await;
    assert!(system_prompt(&actor).contains("- core — Core engine. [src/**]"));
}

/// A patch against a node file is refused and the tool result names
/// `blueprint_edit` — the model is redirected, and the file is untouched, so
/// the turn needs no rework round.
#[tokio::test]
async fn a_patch_on_a_node_file_is_refused_and_redirected() {
    let dir = tempfile::tempdir().unwrap();
    let node = "+++\nowns = [\"src/**\"]\n+++\nCore engine.\n";
    write(dir.path(), ".blueprint/core.md", node);
    let stub = Arc::new(ScriptedProvider::new().with_script(tool_call(
        "apply_patch",
        serde_json::json!({"patch": "*** Begin Patch\n*** Update File: .blueprint/core.md\n@@\n-owns = [\"src/**\"]\n+owns = [\"src/**\", \"loose/**\"]\n*** End Patch\n"}),
    )));
    stub.script_text("understood");
    let (mut actor, _ch) = spawn(dir.path(), stub.clone(), "build");

    actor
        .handle(UiCommand::Prompt {
            text: "claim loose/".into(),
        })
        .await;

    assert_eq!(stub.calls.lock().unwrap().len(), 2, "no rework round");
    assert_eq!(
        std::fs::read_to_string(dir.path().join(".blueprint/core.md")).unwrap(),
        node,
        "the node file is untouched"
    );
    assert!(
        actor.history().iter().any(|m| m
            .content
            .as_deref()
            .is_some_and(|c| c.contains("blueprint_edit"))),
        "the refusal teaches the alternative"
    );
    assert!(hidden_texts(&actor).is_empty());
}
