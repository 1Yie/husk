//! Office-mode acceptance: the schema the model is offered carries the
//! `office_*` document tools ON TOP of the full programming set, the mode
//! round-trips through `from_str`/`as_str`, and the prompt block names the
//! office contract. Mirrors `plan_mode.rs` — spawn a real SessionActor in
//! office mode and read the tool names the provider stub saw.

use std::sync::Arc;

use agent_testkit::ScriptedProvider;
use husk_host::command::UiCommand;
use husk_host::mode::AgentMode;
use husk_host::session::{SessionActor, SessionConfig};
use husk_llm::types::StreamChunk;

fn spawn(
    dir: &std::path::Path,
    mode: &str,
    stub: Arc<ScriptedProvider>,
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
        permission_mode: "default".into(),
        agent_mode: mode.into(),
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

/// Office mode offers the `office_*` tools AND keeps the full programming set
/// (the mode is a document-production contract on top of build, not a cut-down
/// toolbox).
#[tokio::test]
async fn office_schema_offers_document_tools_plus_full_set() {
    let dir = tempfile::tempdir().unwrap();
    let stub = Arc::new(ScriptedProvider::new());
    stub.script_text("做一个表格。");
    let (mut actor, _ch) = spawn(dir.path(), "office", stub.clone());

    actor
        .handle(UiCommand::Prompt {
            text: "新建一个 xlsx".into(),
        })
        .await;

    let names = stub
        .tool_names
        .lock()
        .unwrap()
        .first()
        .cloned()
        .expect("a request went out");
    // The 16 active office document tools (resident-mode open/save/close omitted).
    for t in [
        "office_create",
        "office_get",
        "office_query",
        "office_set",
        "office_add",
        "office_remove",
        "office_move",
        "office_batch",
        "office_merge",
        "office_import",
        "office_view",
        "office_validate",
        "office_help",
        "office_skill",
        "office_raw",
        "office_exec",
        "image_search",
        "web_download",
        "view_image",
    ] {
        assert!(names.contains(&t.to_string()), "missing {t}: {names:?}");
    }
    // Core workspace/shell tools remain available for data prep and conversion.
    for t in [
        "smart_read",
        "apply_patch",
        "fuzzy_patch",
        "bash",
        "smart_grep",
    ] {
        assert!(names.contains(&t.to_string()), "missing {t}: {names:?}");
    }
    // Dead resident lifecycle tools, pure code-repo tools, and goal/plan contracts are absent.
    for absent in [
        "office_open",
        "office_save",
        "office_close",
        "serena",
        "smart_test_runner",
        "service",
        "submit_plan",
        "goal_complete",
        "goal_blocked",
    ] {
        assert!(
            !names.contains(&absent.to_string()),
            "{absent} leaked into office mode: {names:?}"
        );
    }
}

/// Build mode must NOT offer the office tools — they stay scoped to the
/// office registry so the programming modes aren't polluted.
#[tokio::test]
async fn build_schema_has_no_office_tools() {
    let dir = tempfile::tempdir().unwrap();
    let stub = Arc::new(ScriptedProvider::new());
    stub.script_text("写代码。");
    let (mut actor, _ch) = spawn(dir.path(), "build", stub.clone());

    actor.handle(UiCommand::Prompt { text: "hi".into() }).await;

    let names = stub
        .tool_names
        .lock()
        .unwrap()
        .first()
        .cloned()
        .expect("a request went out");
    for t in [
        "office_create",
        "office_batch",
        "office_merge",
        "image_search",
        "web_download",
        "view_image",
    ] {
        assert!(
            !names.contains(&t.to_string()),
            "{t} leaked into build mode: {names:?}"
        );
    }
}

/// The mode string/label/contract round-trips consistently.
#[test]
fn office_mode_str_roundtrip() {
    let m = AgentMode::from_str("office");
    assert_eq!(m, AgentMode::Office);
    assert_eq!(m.as_str(), "office");
    assert!(m.prompt_block().contains("office"));
    assert!(m.prompt_block().contains(".docx"));
    assert!(m.prompt_block().contains(".xlsx"));
    assert!(m.prompt_block().contains(".pptx"));
    assert!(!m.prompt_block().contains("dashi-ppt"));
    assert!(!m.prompt_block().contains("Gate 3"));
}

/// When `officecli` is unavailable on this host, office mode omits `office_*`
/// document tools while keeping asset tools and warning the model explicitly.
#[tokio::test]
async fn office_degrades_cleanly_when_officecli_is_unavailable() {
    let dir = tempfile::tempdir().unwrap();
    let stub = Arc::new(ScriptedProvider::new());
    stub.script_text("无法使用 officecli。");
    let (mut actor, _ch) = spawn(dir.path(), "office", stub.clone());
    actor.set_office_cli_available(false);

    actor
        .handle(UiCommand::Prompt {
            text: "帮我做一份 PPT".into(),
        })
        .await;

    let names = stub
        .tool_names
        .lock()
        .unwrap()
        .first()
        .cloned()
        .expect("a request went out");
    assert!(
        names.iter().all(|n| !n.starts_with("office_")),
        "office_* tools must be omitted when officecli is unavailable: {names:?}"
    );
    for kept in [
        "image_search",
        "web_download",
        "view_image",
        "smart_read",
        "bash",
    ] {
        assert!(
            names.contains(&kept.to_string()),
            "missing {kept}: {names:?}"
        );
    }
    let messages = stub
        .seen_messages
        .lock()
        .unwrap()
        .first()
        .cloned()
        .expect("messages recorded");
    let live_state = messages
        .iter()
        .find(|c| c.contains("## Current session state"))
        .expect("live context message");
    assert!(
        live_state.contains("`officecli` is not installed"),
        "expected unavailable notice in live context: {live_state}"
    );
}

/// Delegated subagents in office mode inherit office/asset tools (respecting
/// readonly filtering), while build-mode children stay free of office tools.
#[tokio::test]
async fn office_subagent_inherits_office_and_asset_tools() {
    for (mode, cli) in [("office", true), ("office", false), ("build", true)] {
        check_child_mode(mode, cli).await;
    }
}

async fn check_child_mode(mode: &str, cli: bool) {
    let dir = tempfile::tempdir().unwrap();
    let stub = Arc::new(ScriptedProvider::new());
    // Parent calls delegate (readonly child), child replies, parent replies.
    stub.push_script(vec![
        StreamChunk::ToolCallDelta {
            slot: 0,
            id: Some("call_del".into()),
            name: Some("delegate".into()),
            args_delta: serde_json::json!({
                "task": "Inspect workspace",
                "readonly": true
            })
            .to_string(),
        },
        StreamChunk::Done {
            prompt_tokens: None,
            completion_tokens: None,
            cached_tokens: None,
        },
    ]);
    stub.script_text("child done");
    stub.script_text("parent done");

    let paths =
        agent_paths::AppPaths::new(dir.path().join("config"), dir.path().join("data"), ".husk");
    let (mut actor, _ch) = SessionActor::spawn(SessionConfig {
        workspace_root: dir.path().to_path_buf(),
        paths,
        provider: stub.clone(),
        model: "test-model".into(),
        temperature: 0.0,
        permission_mode: "bypassPermissions".into(),
        agent_mode: "office".into(),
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
    *actor.agent_mode_writer().write().unwrap() = mode.into();
    actor.set_office_cli_available(false);
    actor.set_office_cli_available(cli);
    actor.set_subagent_model(None);
    tokio::time::timeout(
        std::time::Duration::from_secs(5),
        actor.handle(UiCommand::Prompt {
            text: "请子代理检查文档".into(),
        }),
    )
    .await
    .expect("office subagent turn should complete promptly");

    let calls = stub.tool_names.lock().unwrap();
    assert!(
        calls.len() >= 2,
        "expected parent + child requests: {}",
        calls.len()
    );
    let child_tools = &calls[1];
    for expected_ro in [
        "office_get",
        "office_query",
        "office_view",
        "image_search",
        "view_image",
    ] {
        assert!(
            child_tools.contains(&expected_ro.to_string())
                == (mode == "office" && (cli || !expected_ro.starts_with("office_"))),
            "readonly office child missing {expected_ro}: {child_tools:?}"
        );
    }
    for forbidden_mut in ["office_create", "office_batch", "web_download", "bash"] {
        assert!(
            !child_tools.contains(&forbidden_mut.to_string()),
            "readonly office child must not have {forbidden_mut}: {child_tools:?}"
        );
    }
}

/// Run the compiled test next to the packaged husk-officecli, with no
/// officecli on PATH. This exercises discovery, session wiring and real writes.
#[tokio::test]
#[ignore = "requires the desktop OfficeCLI sidecar beside the test executable"]
async fn bundled_officecli_creates_documents() {
    assert!(!agent_tools_office::office::is_available());
    assert!(husk_host::office::officecli_available());
    #[cfg(target_os = "macos")]
    husk_host::sandbox_prefs::set(husk_host::sandbox_prefs::SandboxLimits {
        enabled: Some(true),
        ..Default::default()
    });
    let dir = tempfile::tempdir().unwrap();
    let stub = Arc::new(ScriptedProvider::new());
    let files = ["文档 A.docx", "表格 B.xlsx", "演示 C.pptx"];
    for (index, file) in files.iter().enumerate() {
        stub.push_script(vec![
            StreamChunk::ToolCallDelta {
                slot: 0,
                id: Some(format!("call_{index}")),
                name: Some("office_create".into()),
                args_delta: serde_json::json!({ "file": file }).to_string(),
            },
            StreamChunk::Done {
                prompt_tokens: None,
                completion_tokens: None,
                cached_tokens: None,
            },
        ]);
    }
    stub.script_text("done");
    let (mut actor, _ch) = spawn(dir.path(), "office", stub.clone());
    actor
        .handle(UiCommand::SetPermissionMode {
            mode: "bypassPermissions".into(),
        })
        .await;
    tokio::time::timeout(
        std::time::Duration::from_secs(45),
        actor.handle(UiCommand::Prompt {
            text: "Create three Office documents".into(),
        }),
    )
    .await
    .unwrap();
    for file in files {
        let bytes = std::fs::read(dir.path().join(file)).unwrap_or_else(|err| {
            let messages = stub.seen_messages.lock().unwrap();
            let response = messages.last().and_then(|m| m.last());
            panic!("{file}: {err}, last tool response: {response:?}")
        });
        assert!(bytes.starts_with(b"PK\x03\x04"), "{file}");
    }
}

husk_store::isolate_test_storage!();
