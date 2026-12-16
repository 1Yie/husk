//! Metadata and batch guarantees for the tool set Husk actually assembles.

use agent_capabilities::WorkspaceCtx;
use std::sync::Arc;

use agent_kernel::engine::{Engine, EngineIo};
use agent_kernel::invocation::InvocationRequest;
use agent_kernel::tools::registry::ToolClass;
use agent_kernel::tools::ToolCtx;
use husk_host::session::base_registries;

#[test]
fn eligibility_matrix() {
    let reg = base_registries().0;
    for (name, observation) in [
        ("smart_read", true),
        ("list_dir", true),
        ("smart_grep", true),
        ("web_fetch", true),
        ("bash", false),
        ("apply_patch", false),
        ("fuzzy_patch", false),
        ("smart_test_runner", false),
        ("serena", false),
        ("skill", false),
        ("memory_search", true),
        ("delegate", false),
        ("ask_question", false),
        ("todo", false),
        ("batch_execute", false),
    ] {
        let spec = reg.spec(name).unwrap_or_else(|| panic!("{name} missing"));
        assert_eq!(spec.class == ToolClass::Observation, observation, "{name}");
    }
}

#[test]
fn staged_flag_matches_the_registry() {
    let reg = base_registries().0;
    let schema = reg.request_schema();
    let specs: Vec<_> = schema
        .as_array()
        .unwrap()
        .iter()
        .map(|s| reg.spec(s["function"]["name"].as_str().unwrap()).unwrap())
        .collect();
    let mut staged: Vec<_> = specs.iter().filter(|s| s.staged).map(|s| s.name).collect();
    staged.sort();
    assert_eq!(staged, ["apply_patch", "blueprint_edit", "fuzzy_patch"]);
    for name in staged {
        let spec = reg.spec(name).unwrap();
        assert!(!spec.readonly, "staged writer {name} must not be readonly");
        assert_eq!(spec.class, ToolClass::WorkspaceMutation);
    }
    let serena = reg.spec("serena").unwrap();
    assert_eq!(serena.class, ToolClass::WorkspaceMutation);
    assert!(!serena.staged, "serena must not write before approval");
}

/// A node file has one writer. The patch tools refuse `.blueprint/` paths and
/// name `blueprint_edit`, so a model cannot hand-edit a frontmatter block the
/// loader would then reject.
#[tokio::test]
async fn patch_tools_refuse_blueprint_paths() {
    let reg = base_registries().0;
    let dir = tempfile::tempdir().unwrap();
    let ctx = Arc::new(ToolCtx::new().with_workspace(dir.path()));

    let err = reg
        .dispatch(
            "apply_patch",
            serde_json::json!({"patch": "*** Begin Patch\n*** Update File: .blueprint/core.md\n@@\n-a\n+b\n*** End Patch\n"}),
            ctx.clone(),
        )
        .await
        .unwrap_err();
    assert!(err.to_string().contains("blueprint_edit"), "{err}");

    let err = reg
        .dispatch(
            "fuzzy_patch",
            serde_json::json!({"path": ".blueprint/core.md", "search": "a", "replace": "b"}),
            ctx,
        )
        .await
        .unwrap_err();
    assert!(err.to_string().contains("blueprint_edit"), "{err}");

    // Everything else still reaches the wrapped tool: the refusal is scoped to
    // the blueprint directory, not a blanket ban on patching.
    let dir2 = tempfile::tempdir().unwrap();
    std::fs::write(dir2.path().join("a.rs"), "fn a() {}\n").unwrap();
    let ctx2 = Arc::new(ToolCtx::new().with_workspace(dir2.path()));
    let out = reg
        .dispatch(
            "fuzzy_patch",
            serde_json::json!({"path": "a.rs", "search": "fn a()", "replace": "fn b()"}),
            ctx2,
        )
        .await
        .unwrap();
    assert!(out.content.contains("patched a.rs"), "{}", out.content);
}

#[test]
fn registry_carries_screenshot_and_computer() {
    let r = base_registries().0;
    assert!(r.spec("screenshot").is_some());
    assert!(r.spec("computer").is_some());
    assert!(r.is_readonly("screenshot"));
    assert!(!r.is_readonly("computer"));
}

#[test]
fn children_exclude_parent_capabilities() {
    let (_, child) = base_registries();
    for name in [
        "delegate",
        "remember",
        "memory_search",
        "computer",
        "ask_question",
        "goal_complete",
        "goal_blocked",
        "submit_plan",
    ] {
        assert!(child.spec(name).is_none(), "child must not hold {name}");
    }
    assert!(child.spec("smart_read").is_some());
    assert!(child.spec("bash").is_some());
}

#[test]
fn network_flag_only_on_fetch() {
    let reg = base_registries().0;
    for (name, want) in [
        ("web_fetch", true),
        ("smart_read", false),
        ("list_dir", false),
        ("smart_grep", false),
        ("batch_execute", false),
    ] {
        assert_eq!(reg.spec(name).unwrap().network, want, "{name}");
    }
}

/// Good items run, a shapeless item is rejected alone, and every section is reported.
#[tokio::test]
async fn a_real_batch_runs_and_isolates_a_shapeless_item() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.rs"), "fn a() {}\n").unwrap();
    let reg = Arc::new(base_registries().0);
    let ctx = ToolCtx::new().with_workspace(dir.path());
    let mut engine = Engine::new(
        Arc::new(agent_testkit::ScriptedProvider::new()),
        reg,
        Arc::new(ctx),
        "test",
        0.0,
    );
    let (ui_tx, _ui_rx) = agent_kernel::channels::UiSink::channel();
    let (_steer_tx, steer_rx) = tokio::sync::mpsc::channel(4);
    let (_notice_tx, notice_rx) = tokio::sync::mpsc::channel(4);
    let io = EngineIo {
        ui_tx,
        steer_rx,
        notice_rx,
        cancel: Default::default(),
    };
    let turn = engine.begin_invocation_turn();
    let out = engine
        .invocation_gateway(&io, &turn, None)
        .invoke(InvocationRequest::new(agent_llm::types::ToolCall {
            id: "batch".into(),
            name: "batch_execute".into(),
            arguments: serde_json::json!({"calls": [
                {"tool": "list_dir", "args": {"path": "."}},
                {"name": "smart_read", "arguments": {"path": "a.rs"}},
                {"path": "orphan.rs"}
            ]})
            .to_string(),
        }))
        .await;
    assert!(
        out.ok(),
        "a bad item must not fail the batch: {:?}: {}",
        out.status,
        out.content,
    );
    let text = out.content;
    assert!(text.contains("list_dir (ok"), "{text}");
    assert!(text.contains("smart_read (ok"), "{text}");
    assert!(text.contains("rejected"), "{text}");
    assert!(text.contains("could not be parsed"), "{text}");
}

/// Batching stays available alongside scripts without dictating tool choice.
#[test]
fn husk_batch_keeps_its_description_and_signature_inference() {
    let reg = base_registries().0;
    let description = reg.spec("batch_execute").unwrap().schema["description"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(!description.contains("DEFAULT way"));
    let example = description
        .split_once("Example: ")
        .unwrap()
        .1
        .split_once(". Up to")
        .unwrap()
        .0;
    let example: serde_json::Value = serde_json::from_str(example).unwrap();
    let calls = example["calls"].as_array().unwrap();
    assert!(calls.len() >= 2);
    for call in calls {
        let tool = reg.spec(call["tool"].as_str().unwrap()).unwrap();
        assert_eq!(tool.class, ToolClass::Observation);
        assert!(call["args"].is_object());
    }
    assert!(description.contains("No mutations"));
    assert!(description.contains("nested batches"));
}

#[tokio::test]
async fn husk_batch_infers_nameless_items_from_their_arguments() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.rs"), "fn needle() {}\n").unwrap();
    let reg = Arc::new(base_registries().0);
    let ctx = ToolCtx::new().with_workspace(dir.path());
    let mut engine = Engine::new(
        Arc::new(agent_testkit::ScriptedProvider::new()),
        reg,
        Arc::new(ctx),
        "test",
        0.0,
    );
    let (ui_tx, _ui_rx) = agent_kernel::channels::UiSink::channel();
    let (_steer_tx, steer_rx) = tokio::sync::mpsc::channel(4);
    let (_notice_tx, notice_rx) = tokio::sync::mpsc::channel(4);
    let io = EngineIo {
        ui_tx,
        steer_rx,
        notice_rx,
        cancel: Default::default(),
    };
    let turn = engine.begin_invocation_turn();
    let out = engine
        .invocation_gateway(&io, &turn, None)
        .invoke(InvocationRequest::new(agent_llm::types::ToolCall {
            id: "batch".into(),
            name: "batch_execute".into(),
            arguments: serde_json::json!({"calls": [{"pattern": "needle", "max_hits": 5}]})
                .to_string(),
        }))
        .await;
    assert!(out.ok(), "{:?}: {}", out.status, out.content);
    assert!(out.content.contains("smart_grep (ok"), "{}", out.content);
}

#[tokio::test]
async fn batch_requires_an_invocation_gateway() {
    let dir = tempfile::tempdir().unwrap();
    let registry = Arc::new(base_registries().0);
    let ctx = Arc::new(ToolCtx::new().with_workspace(dir.path()));
    let error = registry
        .dispatch(
            "batch_execute",
            serde_json::json!({"calls": [{"tool": "list_dir", "args": {"path": "."}}]}),
            ctx,
        )
        .await
        .err()
        .expect("a direct batch must fail without a gateway");
    assert!(
        error.to_string().contains("requires an invocation gateway"),
        "{error}"
    );
}
