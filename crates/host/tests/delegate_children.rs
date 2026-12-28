//! `delegate` — parallel read-only fan-out, end to end: real child engines,
//! scripted provider, no network.

use agent_capabilities::{WorkspaceCtx, WorkspacePaths};
use agent_testkit::ScriptedProvider;

use std::sync::Arc;

/// The steer registry is process-wide, so every test that runs a child takes
/// this lock. Without it a steer test can pick up, or be blocked by, a child
/// another test started, and the outcome depends on scheduling.
static DELEGATE_SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

use agent_kernel::channels::UiSink;
use agent_kernel::tools::delegate::{ChildRoute, SubagentSpawner};
use agent_kernel::tools::{ToolCtx, ToolRegistry};

fn registry() -> ToolRegistry {
    husk_host::session::base_registries().0
}

fn spawner(provider: Arc<dyn husk_llm::LlmProvider>) -> SubagentSpawner {
    let full = husk_host::session::base_registries().1;
    let readonly = full.readonly_only();
    let route = Arc::new(std::sync::RwLock::new(ChildRoute {
        provider,
        model: "test-model".into(),
        temperature: 0.0,
        context_window: 256_000,
        thinking_level: None,
        thinking_level_map: None,
        model_params: husk_llm::ModelParams::default(),
        model_input: Vec::new(),
        models: std::collections::HashMap::new(),
    }));
    SubagentSpawner::new(route, Arc::new(full), Arc::new(readonly))
        .with_host(Arc::new(husk_host::subagents::HuskSubagents))
}

fn ctx_with(dir: &std::path::Path, spawner: SubagentSpawner) -> Arc<ToolCtx> {
    let mut ctx = ToolCtx::new().with_workspace(dir);
    ctx.install_paths(agent_paths::AppPaths::new(dir, dir, ".husk"));
    ctx.install_subagent(spawner);
    Arc::new(ctx)
}

#[tokio::test]
async fn parallel_tasks_run_together_and_merge_in_input_order() {
    let _serial = DELEGATE_SERIAL.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let provider = Arc::new(ScriptedProvider::new());
    provider.script_text("alpha report");
    provider.script_text("beta report");
    let ctx = ctx_with(dir.path(), spawner(provider.clone()));

    let spec = registry().spec("delegate").unwrap();
    let out = (spec.exec)(
        serde_json::json!({"tasks": ["inspect alpha", "inspect beta"], "readonly": true}),
        ctx,
    )
    .await
    .expect("parallel delegation must succeed");

    assert!(out.content.contains("2 ok, 0 failed"), "{}", out.content);
    assert!(
        out.content.contains("alpha report") && out.content.contains("beta report"),
        "{}",
        out.content
    );
    assert!(
        out.content.contains("── [0] ok") && out.content.contains("── [1] ok"),
        "{}",
        out.content
    );
    // One provider call per child — the fan-out really ran both.
    assert_eq!(provider.calls.lock().unwrap().len(), 2);
}

/// The approval story the tool promises: parallel children are read-only, so a
/// single approval can never cover several writers.
#[tokio::test]
async fn write_capable_parallel_tasks_are_refused_before_anything_spawns() {
    let _serial = DELEGATE_SERIAL.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let provider = Arc::new(ScriptedProvider::new());
    let ctx = ctx_with(dir.path(), spawner(provider.clone()));

    let spec = registry().spec("delegate").unwrap();
    let err = (spec.exec)(
        serde_json::json!({"tasks": ["write one", "write two"]}),
        ctx,
    )
    .await
    .expect_err("non-readonly tasks must be refused");

    assert!(format!("{err}").contains("readonly: true"), "{err}");
    assert_eq!(provider.calls.lock().unwrap().len(), 0, "nothing may spawn");
}

/// Each child gets its own card in the parent's stream (nested under `delegate`),
/// so a fan-out is visible instead of being one silent wait.
#[tokio::test]
async fn every_child_emits_a_nested_card() {
    let _serial = DELEGATE_SERIAL.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let provider = Arc::new(ScriptedProvider::new());
    provider.script_text("one");
    provider.script_text("two");
    let (sink, mut rx) = UiSink::channel();
    let mut ctx = ToolCtx::new().with_workspace(dir.path());
    ctx.install_paths(agent_paths::AppPaths::new(dir.path(), dir.path(), ".husk"));
    ctx.install_subagent(spawner(provider));
    ctx.install_ui(sink);

    let spec = registry().spec("delegate").unwrap();
    let _ = (spec.exec)(
        serde_json::json!({"tasks": ["alpha", "beta"], "readonly": true}),
        Arc::new(ctx),
    )
    .await
    .expect("parallel delegation");

    let mut started = Vec::new();
    let mut finished = Vec::new();
    let mut text: Vec<(Option<String>, String)> = Vec::new();
    let mut reasoning: Vec<Option<String>> = Vec::new();
    while let Some(ev) = rx.try_recv() {
        match ev {
            agent_ipc::events::UiEvent::ToolCallStarted { name, parent, .. } => {
                started.push((name, parent))
            }
            agent_ipc::events::UiEvent::ToolCallFinished {
                name, ok, parent, ..
            } => finished.push((name, ok, parent)),
            agent_ipc::events::UiEvent::TextDelta {
                text: t, parent, ..
            } => text.push((parent, t)),
            agent_ipc::events::UiEvent::ReasoningDelta { parent, .. } => reasoning.push(parent),
            _ => {}
        }
    }
    assert_eq!(started.len(), 2, "{started:?}");
    assert_eq!(finished.len(), 2, "{finished:?}");
    for (name, parent) in &started {
        assert_eq!(parent.as_deref(), Some("delegate"), "{name}");
    }
    assert!(
        started.iter().any(|(n, _)| n == "subagent #1"),
        "{started:?}"
    );
    assert!(
        started.iter().any(|(n, _)| n == "subagent #2"),
        "{started:?}"
    );
    assert!(finished.iter().all(|(_, ok, _)| *ok), "{finished:?}");

    // The children's prose arrives tagged with their own labels, so the UI can
    // stream it under the right capsule instead of into the turn's draft.
    let mut per_child: std::collections::BTreeMap<String, String> = Default::default();
    for (parent, t) in &text {
        let parent = parent.clone().expect("child text must carry its label");
        per_child.entry(parent).or_default().push_str(t);
    }
    assert_eq!(per_child.len(), 2, "{text:?}");
    let mut bodies: Vec<&str> = per_child.values().map(String::as_str).collect();
    bodies.sort_unstable();
    assert_eq!(bodies, vec!["one", "two"], "{text:?}");
    assert!(text.iter().all(|(p, _)| p.is_some()), "{text:?}");
    assert!(
        reasoning.iter().all(|p| p.as_deref().is_none_or(|_| true)),
        "{reasoning:?}"
    );
}

/// A spawner whose route the test can rewrite mid-flight, the way a session's
/// `SetModel` does. Returns the shared route so the test can hot-swap it.
fn spawner_with_route(
    provider: Arc<dyn husk_llm::LlmProvider>,
) -> (SubagentSpawner, Arc<std::sync::RwLock<ChildRoute>>) {
    let full = husk_host::session::base_registries().1;
    let readonly = full.readonly_only();
    let route = Arc::new(std::sync::RwLock::new(ChildRoute {
        provider,
        model: "model-a".into(),
        temperature: 0.0,
        context_window: 256_000,
        thinking_level: Some("high".into()),
        thinking_level_map: None,
        model_params: husk_llm::ModelParams::default(),
        model_input: Vec::new(),
        models: std::collections::HashMap::new(),
    }));
    let spawner = SubagentSpawner::new(route.clone(), Arc::new(full), Arc::new(readonly))
        .with_host(Arc::new(husk_host::subagents::HuskSubagents));
    (spawner, route)
}

/// Writes a `.husk/agents/<name>.md` manifest under the workspace root.
fn manifest(dir: &std::path::Path, name: &str, frontmatter: &str) {
    let agents = dir.join(".husk/agents");
    std::fs::create_dir_all(&agents).unwrap();
    std::fs::write(
        agents.join(format!("{name}.md")),
        format!("---\nname: {name}\ndescription: test\n{frontmatter}---\n\nBODY\n"),
    )
    .unwrap();
}

/// A `tools:` allowlist must narrow the child's real request, not just parse.
/// The child's `tools` schema is the only thing the model can call, so that is
/// what has to shrink.
#[tokio::test]
async fn manifest_tools_allowlist_narrows_the_child_request() {
    let _serial = DELEGATE_SERIAL.lock().await;
    let dir = tempfile::tempdir().unwrap();
    manifest(dir.path(), "scout", "tools: [smart_read, smart_grep]\n");
    let provider = Arc::new(ScriptedProvider::new());
    provider.script_text("found it");
    let (spawner, _route) = spawner_with_route(provider.clone());
    let ctx = ctx_with(dir.path(), spawner);

    let spec = registry().spec("delegate").unwrap();
    (spec.exec)(
        serde_json::json!({"task": "look around", "agent": "scout"}),
        ctx,
    )
    .await
    .expect("allowlisted child must run");

    let system = first_system(&provider);
    for advertised in ["`smart_grep`", "`smart_read`"] {
        assert!(system.contains(advertised), "{system}");
    }
    for absent in ["serena_list_tools", "batch_execute", "`blueprint`"] {
        assert!(!system.contains(absent), "{system}");
    }
    let names = provider.tool_names.lock().unwrap();
    let mut seen = names[0].clone();
    seen.sort();
    assert_eq!(
        seen,
        vec!["smart_grep".to_string(), "smart_read".to_string()],
        "{seen:?}"
    );
}

/// A `tools:` entry that names no real tool is refused before anything spawns,
/// so the author learns about the typo instead of getting a silently weaker child.
#[tokio::test]
async fn unknown_tool_in_manifest_is_refused_before_spawning() {
    let _serial = DELEGATE_SERIAL.lock().await;
    let dir = tempfile::tempdir().unwrap();
    manifest(dir.path(), "typo", "tools: [raed]\n");
    let provider = Arc::new(ScriptedProvider::new());
    let (spawner, _route) = spawner_with_route(provider.clone());
    let ctx = ctx_with(dir.path(), spawner);

    let spec = registry().spec("delegate").unwrap();
    let err = (spec.exec)(serde_json::json!({"task": "go", "agent": "typo"}), ctx)
        .await
        .expect_err("unknown tool name must be refused");

    assert!(format!("{err}").contains("raed"), "{err}");
    assert_eq!(provider.calls.lock().unwrap().len(), 0, "nothing may spawn");
}

/// The builtin `review` is read-only by registry: even with no `readonly: true`
/// on the call, its child must not be offered any write tool.
#[tokio::test]
async fn builtin_review_child_is_offered_no_write_tools() {
    let _serial = DELEGATE_SERIAL.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let provider = Arc::new(ScriptedProvider::new());
    provider.script_text("no issues");
    let (spawner, _route) = spawner_with_route(provider.clone());
    let ctx = ctx_with(dir.path(), spawner);

    let spec = registry().spec("delegate").unwrap();
    (spec.exec)(
        serde_json::json!({"task": "review it", "agent": "review"}),
        ctx,
    )
    .await
    .expect("review must run");

    let names = provider.tool_names.lock().unwrap();
    for write in ["fuzzy_patch", "apply_patch", "bash"] {
        assert!(
            !names[0].iter().any(|n| n == write),
            "review offered `{write}`: {:?}",
            names[0]
        );
    }
    assert!(names[0].iter().any(|n| n == "smart_read"), "{:?}", names[0]);
}

/// Hot-swap reaches children: a child started after the route changes runs on
/// the new model and carries the new reasoning level. A child already in flight
/// keeps the snapshot it started with (covered by the same route read).
#[tokio::test]
async fn child_follows_hot_swapped_model_and_thinking_level() {
    let _serial = DELEGATE_SERIAL.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let provider = Arc::new(ScriptedProvider::new());
    provider.script_text("first");
    provider.script_text("second");
    let (spawner, route) = spawner_with_route(provider.clone());
    let ctx = ctx_with(dir.path(), spawner);
    let spec = registry().spec("delegate").unwrap();

    (spec.exec)(serde_json::json!({"task": "one"}), ctx.clone())
        .await
        .expect("first child");

    {
        let mut r = route.write().unwrap();
        r.model = "model-b".into();
        r.thinking_level = Some("low".into());
    }
    (spec.exec)(serde_json::json!({"task": "two"}), ctx)
        .await
        .expect("second child");

    let calls = provider.calls.lock().unwrap();
    assert_eq!(calls[0].0, "model-a");
    assert_eq!(calls[1].0, "model-b");
    let efforts = provider.reasoning_efforts.lock().unwrap();
    assert_eq!(efforts[0].as_deref(), Some("high"));
    assert_eq!(efforts[1].as_deref(), Some("low"));
}

/// A spawner whose provider declares `model-a` (the parent's) and `model-b`
/// (a cheaper model with a smaller window), so manifests can name either.
fn spawner_with_models(
    provider: Arc<dyn husk_llm::LlmProvider>,
) -> (SubagentSpawner, Arc<std::sync::RwLock<ChildRoute>>) {
    let (spawner, route) = spawner_with_route(provider);
    route.write().unwrap().models.insert(
        "model-b".into(),
        agent_kernel::tools::delegate::ChildModel {
            context_window: 8_000,
            thinking_level_map: None,
            model_params: husk_llm::ModelParams::default(),
            model_input: vec!["text".into()],
        },
    );
    (spawner, route)
}

/// A manifest `model:` must reach the child's request, and the child must carry
/// that model's own window rather than the parent's.
#[tokio::test]
async fn manifest_model_override_reaches_the_child_request() {
    let _serial = DELEGATE_SERIAL.lock().await;
    let dir = tempfile::tempdir().unwrap();
    manifest(dir.path(), "cheap", "model: model-b\n");
    let provider = Arc::new(ScriptedProvider::new());
    provider.script_text("ok");
    let (spawner, _route) = spawner_with_models(provider.clone());
    let ctx = ctx_with(dir.path(), spawner);

    let spec = registry().spec("delegate").unwrap();
    (spec.exec)(serde_json::json!({"task": "scan", "agent": "cheap"}), ctx)
        .await
        .expect("declared model must run");

    let calls = provider.calls.lock().unwrap();
    assert_eq!(calls[0].0, "model-b");
}

/// A `model:` the provider does not declare is refused before spawning, so a
/// typo cannot quietly run the child on the parent's model.
#[tokio::test]
async fn undeclared_manifest_model_is_refused_before_spawning() {
    let _serial = DELEGATE_SERIAL.lock().await;
    let dir = tempfile::tempdir().unwrap();
    manifest(dir.path(), "ghost", "model: model-zzz\n");
    let provider = Arc::new(ScriptedProvider::new());
    let (spawner, _route) = spawner_with_models(provider.clone());
    let ctx = ctx_with(dir.path(), spawner);

    let spec = registry().spec("delegate").unwrap();
    let err = (spec.exec)(serde_json::json!({"task": "go", "agent": "ghost"}), ctx)
        .await
        .expect_err("undeclared model must be refused");

    assert!(format!("{err}").contains("model-zzz"), "{err}");
    assert_eq!(provider.calls.lock().unwrap().len(), 0, "nothing may spawn");
}

/// `thinking:` must be a known level; an unknown one is refused, and a known one
/// replaces the parent's level for that child only.
#[tokio::test]
async fn manifest_thinking_is_validated_and_applied() {
    let _serial = DELEGATE_SERIAL.lock().await;
    let dir = tempfile::tempdir().unwrap();
    manifest(dir.path(), "shallow", "thinking: low\n");
    manifest(dir.path(), "garbled", "thinking: ultra\n");
    let provider = Arc::new(ScriptedProvider::new());
    provider.script_text("ok");
    let (spawner, _route) = spawner_with_models(provider.clone());
    let ctx = ctx_with(dir.path(), spawner);
    let spec = registry().spec("delegate").unwrap();

    let err = (spec.exec)(
        serde_json::json!({"task": "x", "agent": "garbled"}),
        ctx.clone(),
    )
    .await
    .expect_err("unknown thinking level must be refused");
    assert!(format!("{err}").contains("ultra"), "{err}");
    assert_eq!(provider.calls.lock().unwrap().len(), 0, "nothing may spawn");

    (spec.exec)(serde_json::json!({"task": "x", "agent": "shallow"}), ctx)
        .await
        .expect("known level must run");
    let efforts = provider.reasoning_efforts.lock().unwrap();
    assert_eq!(efforts[0].as_deref(), Some("low"));
}

/// A steer delivered to a running child reaches the model on its next request,
/// as the user's interruption. The provider holds the child on its first request,
/// so the child is genuinely mid-turn while the steer is sent, and steering is
/// drained before the next request.
#[tokio::test]
async fn steer_reaches_a_running_child_on_its_next_request() {
    use husk_llm::types::StreamChunk;
    let _serial = DELEGATE_SERIAL.lock().await;

    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("notes.txt"), "hello").unwrap();
    let provider = Arc::new(ScriptedProvider::new());
    provider.push_script(vec![
        StreamChunk::ToolCallDelta {
            slot: 0,
            id: Some("call_1".into()),
            name: Some("smart_read".into()),
            args_delta: r#"{"path":"notes.txt"}"#.into(),
        },
        StreamChunk::Done {
            prompt_tokens: None,
            completion_tokens: None,
            cached_tokens: None,
        },
    ]);
    provider.script_text("done");
    let gate = Arc::new(tokio::sync::Notify::new());
    *provider.gate.lock().unwrap() = Some(gate.clone());
    let ctx = ctx_with(dir.path(), spawner(provider.clone()));
    let owner = ctx.child_owner().unwrap();

    let run = tokio::spawn(async move {
        let spec = registry().spec("delegate").unwrap();
        (spec.exec)(serde_json::json!({"task": "read notes"}), ctx).await
    });

    // The child registers before its first request, and the gate holds that
    // request, so the id is stable here. Bounded so a stuck child fails loudly.
    let id = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            if let Some(id) = agent_kernel::tools::delegate::active_children(owner)
                .first()
                .copied()
            {
                return id;
            }
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("child never registered a steer channel");
    agent_kernel::tools::delegate::steer_child(owner, id, "use the other file".into())
        .expect("running child must accept a steer");

    // Release the held request; the steer is drained before the next one.
    gate.notify_one();
    run.await.unwrap().expect("child must finish");

    let seen = provider.seen_messages.lock().unwrap();
    let last = seen.last().expect("a second request was made");
    assert!(
        last.iter()
            .any(|m| m.contains("The user interrupted: use the other file")),
        "steer missing from the next request: {last:?}"
    );
}

/// A steer to a child that already finished is refused rather than queued, so
/// it cannot sit unread in a channel nobody drains.
#[tokio::test]
async fn steer_to_a_finished_child_is_refused() {
    let _serial = DELEGATE_SERIAL.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let provider = Arc::new(ScriptedProvider::new());
    provider.script_text("all done");
    let ctx = ctx_with(dir.path(), spawner(provider));
    let owner = ctx.child_owner().unwrap();
    let spec = registry().spec("delegate").unwrap();
    (spec.exec)(serde_json::json!({"task": "quick"}), ctx)
        .await
        .expect("child must finish");

    assert!(agent_kernel::tools::delegate::active_children(owner).is_empty());
    let err = agent_kernel::tools::delegate::steer_child(owner, 999, "late".into())
        .expect_err("no such running child");
    assert!(err.contains("no running subagent"), "{err}");
}

/// Writes a project `AGENTS.md` the child would inherit under the default rule.
fn project_rules(dir: &std::path::Path) {
    std::fs::write(dir.join("AGENTS.md"), "RULE-FROM-REPO: run cargo fmt").unwrap();
}

/// The first request's system message, which carries any inherited repo rules.
fn first_system(provider: &ScriptedProvider) -> String {
    provider.seen_messages.lock().unwrap()[0].join("\n")
}

/// A writing child (`readonly` absent) inherits the repo rules by default.
#[tokio::test]
async fn writing_child_inherits_repo_rules_by_default() {
    let _serial = DELEGATE_SERIAL.lock().await;
    let dir = tempfile::tempdir().unwrap();
    project_rules(dir.path());
    manifest(dir.path(), "builder", "");
    let provider = Arc::new(ScriptedProvider::new());
    provider.script_text("ok");
    let ctx = ctx_with(dir.path(), spawner(provider.clone()));

    let spec = registry().spec("delegate").unwrap();
    (spec.exec)(
        serde_json::json!({"task": "fix it", "agent": "builder"}),
        ctx,
    )
    .await
    .expect("writer must run");

    assert!(first_system(&provider).contains("RULE-FROM-REPO"));
}

/// A read-only child does not inherit repo rules by default, so an independent
/// investigation is not steered by them.
#[tokio::test]
async fn readonly_child_does_not_inherit_repo_rules_by_default() {
    let _serial = DELEGATE_SERIAL.lock().await;
    let dir = tempfile::tempdir().unwrap();
    project_rules(dir.path());
    manifest(dir.path(), "scout", "readonly: true\n");
    let provider = Arc::new(ScriptedProvider::new());
    provider.script_text("ok");
    let ctx = ctx_with(dir.path(), spawner(provider.clone()));

    let spec = registry().spec("delegate").unwrap();
    (spec.exec)(serde_json::json!({"task": "look", "agent": "scout"}), ctx)
        .await
        .expect("scout must run");

    assert!(!first_system(&provider).contains("RULE-FROM-REPO"));
}

/// An explicit `context_files: true` in the manifest overrides the read-only
/// default, and the contract still comes first.
#[tokio::test]
async fn manifest_context_files_overrides_the_readonly_default() {
    let _serial = DELEGATE_SERIAL.lock().await;
    let dir = tempfile::tempdir().unwrap();
    project_rules(dir.path());
    manifest(
        dir.path(),
        "auditor",
        "readonly: true\ncontext_files: true\n",
    );
    let provider = Arc::new(ScriptedProvider::new());
    provider.script_text("ok");
    let ctx = ctx_with(dir.path(), spawner(provider.clone()));

    let spec = registry().spec("delegate").unwrap();
    (spec.exec)(
        serde_json::json!({"task": "audit", "agent": "auditor"}),
        ctx,
    )
    .await
    .expect("auditor must run");

    let system = first_system(&provider);
    assert!(system.contains("RULE-FROM-REPO"), "{system}");
    assert!(
        system.starts_with("You are a delegated subagent"),
        "contract must lead: {system}"
    );
}

/// Every child leaves a readable transcript under `.husk/subagents/`, named after
/// the session and the child that wrote it: one JSON message per line, ending
/// with the answer the parent was given.
#[tokio::test]
async fn child_transcript_is_saved_as_jsonl() {
    let _serial = DELEGATE_SERIAL.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let provider = Arc::new(ScriptedProvider::new());
    provider.script_text("the transcript answer");
    // A session id, because the file name must carry one: ids restart with each
    // process while the directory outlives it, so the session is half the name.
    let mut ctx = ToolCtx::new().with_workspace(dir.path()).with_session(7);
    ctx.install_paths(agent_paths::AppPaths::new(dir.path(), dir.path(), ".husk"));
    ctx.install_subagent(spawner(provider));
    let ctx = Arc::new(ctx);

    let spec = registry().spec("delegate").unwrap();
    (spec.exec)(serde_json::json!({"task": "record me"}), ctx)
        .await
        .expect("child must finish");

    let subs = husk_host::subagents::transcript_dir(&dir.path().join(".husk"));
    let names: Vec<String> = std::fs::read_dir(&subs)
        .expect("transcript directory exists")
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names.len(), 1, "{names:?}");
    assert!(names[0].starts_with("s7-c"), "{names:?}");
    assert!(names[0].ends_with(".jsonl"), "{names:?}");

    let child: u64 = names[0]
        .strip_prefix("s7-c")
        .and_then(|rest| rest.strip_suffix(".jsonl"))
        .expect("the file is named after exactly the session and the child")
        .parse()
        .expect("a numeric child id");
    let file =
        husk_host::subagents::find_transcript(&subs, 7, child).expect("the child's own transcript");
    assert!(
        husk_host::subagents::find_transcript(&subs, 8, child).is_none(),
        "another session must not read this child's transcript"
    );

    let text = std::fs::read_to_string(&file).unwrap();
    let lines: Vec<serde_json::Value> = text
        .lines()
        .map(|l| serde_json::from_str(l).expect("each line is a JSON message"))
        .collect();
    assert!(lines.len() >= 2, "{lines:?}");
    let last = lines.last().unwrap();
    assert!(last.to_string().contains("the transcript answer"), "{last}");
}

/// Two providers: `main` (the parent's, serving `model-a` and `model-b`) and
/// `cheap`. Children see the parent's bare ids and every `provider/model`.
fn two_provider_config() -> husk_llm::AppConfig {
    toml::from_str(
        r#"
        [providers.main]
        kind = "anthropic"
        base_url = "https://example.invalid"
        models = ["model-a", { id = "model-b", context_window = 8000 }]

        [providers.cheap]
        kind = "openai_completions"
        base_url = "https://example.invalid"
        models = ["small"]
        "#,
    )
    .unwrap()
}

/// The global subagent default replaces the parent's model for an unnamed
/// child, and a manifest `model:` still wins over the default.
#[tokio::test]
async fn subagent_default_model_applies_and_manifest_model_wins() {
    let _serial = DELEGATE_SERIAL.lock().await;
    let dir = tempfile::tempdir().unwrap();
    manifest(dir.path(), "pinned", "model: main/model-a\n");
    let provider = Arc::new(ScriptedProvider::new());
    provider.script_text("default ran");
    provider.script_text("pinned ran");
    let (spawner, route) = spawner_with_route(provider.clone());
    husk_host::child_route::install(
        &mut route.write().unwrap(),
        &two_provider_config(),
        "main",
        provider.clone(),
        Some(&("main".to_string(), "model-b".to_string())),
        None,
        "1:/tmp/workspace",
    );
    assert!(route.read().unwrap().models.contains_key("cheap/small"));
    let ctx = ctx_with(dir.path(), spawner);
    let spec = registry().spec("delegate").unwrap();

    (spec.exec)(serde_json::json!({"task": "scan"}), ctx.clone())
        .await
        .expect("default model must run");
    (spec.exec)(serde_json::json!({"task": "scan", "agent": "pinned"}), ctx)
        .await
        .expect("qualified manifest model must run");

    let calls = provider.calls.lock().unwrap();
    // The parent's provider receives its own bare ids, never the qualified key.
    assert_eq!(calls[0].0, "model-b");
    assert_eq!(calls[1].0, "model-a");
}

/// `background: true` hands back the child's id instead of waiting, and the
/// report arrives through the child notifier — the parent turn keeps going.
#[tokio::test]
async fn a_background_child_returns_at_once_and_reports_as_a_notice() {
    let _serial = DELEGATE_SERIAL.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let provider = Arc::new(ScriptedProvider::new());
    provider.script_text("background report");

    let (notice_tx, mut notice_rx) = tokio::sync::mpsc::channel::<String>(4);
    let mut ctx = ToolCtx::new().with_workspace(dir.path());
    ctx.install_paths(agent_paths::AppPaths::new(dir.path(), dir.path(), ".husk"));
    ctx.install_subagent(spawner(provider.clone()));
    agent_kernel::tools::delegate::install_child_notifier(&mut ctx, move |text| {
        notice_tx.try_send(text).is_ok()
    });

    let spec = registry().spec("delegate").unwrap();
    let out = (spec.exec)(
        serde_json::json!({"task": "check the parser", "background": true}),
        Arc::new(ctx),
    )
    .await
    .expect("a background delegation must return");

    assert!(
        out.content.contains("is running in the background"),
        "the call handed back a report instead of a child id: {}",
        out.content
    );
    assert!(out.content.contains("child_id"), "{}", out.content);

    let notice = tokio::time::timeout(std::time::Duration::from_secs(10), notice_rx.recv())
        .await
        .expect("the child's report must arrive as a notice")
        .expect("notice channel stays open");
    assert!(
        notice.contains("finished in the background"),
        "the notice does not read as a background finish: {notice}"
    );
    assert!(notice.contains("background report"), "{notice}");
}

/// A background child that parks on its parent stays visible with its
/// background marker, and one stop action ends it.
#[tokio::test]
async fn a_parked_background_child_is_listed_and_stopped_with_the_session() {
    let dir = tempfile::tempdir().unwrap();
    let provider = Arc::new(ScriptedProvider::new());
    provider.push_script(vec![
        husk_llm::types::StreamChunk::ToolCallDelta {
            slot: 0,
            id: Some("call_ask".into()),
            name: Some("ask_parent".into()),
            args_delta: r#"{"question":"which branch?"}"#.into(),
        },
        husk_llm::types::StreamChunk::Done {
            prompt_tokens: None,
            completion_tokens: None,
            cached_tokens: None,
        },
    ]);

    let mut ctx = ToolCtx::new().with_workspace(dir.path());
    ctx.install_paths(agent_paths::AppPaths::new(dir.path(), dir.path(), ".husk"));
    ctx.install_subagent(spawner(provider));
    let owner = ctx.child_owner().unwrap();

    // Spawn under the serial lock, then release it: the child is identified by
    // its own id below, so waiting for it cannot disturb a sibling test.
    let id = {
        let _serial = DELEGATE_SERIAL.lock().await;
        let spec = registry().spec("delegate").unwrap();
        let out = (spec.exec)(
            serde_json::json!({"task": "check the parser", "background": true}),
            Arc::new(ctx),
        )
        .await
        .expect("a background delegation must return");
        child_id_of(&out.content)
    };

    // The child parks on its parent; it must read as a live *background* child.
    let mut found = None;
    for _ in 0..200 {
        found = agent_kernel::tools::delegate::active_child_infos(owner)
            .into_iter()
            .find(|c| c.child_id == id);
        if found.is_some() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    let child = found.expect("the background child must be listed while it runs");
    assert!(child.background, "it must be listed as a background child");
    assert_eq!(child.label, "subagent");

    assert!(
        agent_kernel::tools::delegate::abort_children(owner) >= 1,
        "one stop action must end the background child"
    );
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    assert!(
        !agent_kernel::tools::delegate::active_child_infos(owner)
            .iter()
            .any(|c| c.child_id == id),
        "the stopped child is still listed"
    );
}

/// The child id a `delegate` reply names, for tests that must follow one child.
fn child_id_of(reply: &str) -> u64 {
    reply
        .split("child_id ")
        .nth(1)
        .and_then(|rest| rest.split(|c: char| !c.is_ascii_digit()).next())
        .and_then(|digits| digits.parse().ok())
        .unwrap_or_else(|| panic!("the reply names no child id: {reply}"))
}

/// A `tasks` batch already runs its siblings detached, so `background` on top of
/// it would mean two waiting models for one call.
#[tokio::test]
async fn background_with_parallel_tasks_is_refused() {
    let _serial = DELEGATE_SERIAL.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let provider = Arc::new(ScriptedProvider::new());
    let ctx = ctx_with(dir.path(), spawner(provider.clone()));

    let spec = registry().spec("delegate").unwrap();
    let err = (spec.exec)(
        serde_json::json!({"tasks": ["a", "b"], "readonly": true, "background": true}),
        ctx,
    )
    .await
    .expect_err("background plus tasks must be refused");

    assert!(format!("{err}").contains("background"), "{err}");
    assert_eq!(provider.calls.lock().unwrap().len(), 0, "nothing may spawn");
}

husk_store::isolate_test_storage!();
