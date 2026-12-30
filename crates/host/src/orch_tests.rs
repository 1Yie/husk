use super::*;
use crate::{
    command::UiCommand,
    session::{SessionActor, SessionConfig},
};
use agent_testkit::ScriptedProvider;
use husk_llm::{config::orch::RoleConfig, ToolCall};
use husk_llm::{ModelCost, ModelEntry, PromptCache, ProviderConfig, StreamChunk};
use std::time::Duration;

fn model(id: &str, reasoning: bool, rate: f64) -> ModelConfig {
    ModelConfig {
        id: id.into(),
        reasoning: Some(reasoning),
        context_window: Some(256000),
        prompt_cache: Some(PromptCache {
            short: Some(300),
            long: None,
        }),
        cost: Some(ModelCost {
            input: Some(rate),
            output: Some(rate),
            cache_read: Some(rate / 10.),
            cache_write: Some(rate * 1.25),
            tiers: vec![],
        }),
        ..Default::default()
    }
}
fn config() -> ProviderConfig {
    ProviderConfig {
        models: vec![
            ModelEntry::Detailed(model("main", true, 3.)),
            ModelEntry::Detailed(model("small", false, 1.)),
        ],
        ..Default::default()
    }
}
fn target(provider: &str, model: &str) -> Target {
    Target {
        provider: provider.into(),
        model: model.into(),
    }
}

pub(crate) fn policy(provider: &str, model: &str) -> OrchConfig {
    let roles = Function::ALL
        .into_iter()
        .map(|role| {
            (
                role,
                RoleConfig {
                    target: target(provider, model),
                    fallbacks: vec![],
                    effort: None,
                    tools: match role {
                        Function::Dispatch => ToolAccess::None,
                        Function::Execution => ToolAccess::Session,
                        _ => ToolAccess::ReadOnly,
                    },
                },
            )
        })
        .collect();
    OrchConfig {
        roles,
        delegation: false,
    }
}

fn app(p: OrchConfig) -> AppConfig {
    AppConfig {
        providers: [("test".into(), config()), ("other".into(), config())].into(),
        orch: Some(p),
        ..Default::default()
    }
}

fn spawn(
    dir: &std::path::Path,
    stub: Arc<ScriptedProvider>,
) -> (SessionActor, agent_kernel::channels::UiChannels<UiCommand>) {
    let (mut actor, channels) = SessionActor::spawn(SessionConfig {
        workspace_root: dir.into(),
        paths: agent_paths::AppPaths::for_tests("orch"),
        provider: stub.clone(),
        provider_name: "test".into(),
        model: "main".into(),
        temperature: 0.,
        permission_mode: "bypassPermissions".into(),
        agent_mode: "build".into(),
        track_dirty: false,
        thinking_level: None,
        thinking_level_map: None,
        context_window: None,
        compact_at: None,
        approval_timeout: None,
        question_timeout: None,
        model_input: vec![],
        model_params: None,
        memory_enabled: false,
        memory_distill: false,
        queued_prompts: vec![],
        plugins: None,
    });

    let p = policy("test", "main");
    actor.orch.configure_app(&app(p));
    *actor.orch.mode.write().unwrap() = Mode::On;
    for id in ["main", "small"] {
        actor
            .orch
            .providers
            .insert(target("test", id), stub.clone());
    }
    (actor, channels)
}

fn tool(stub: &ScriptedProvider, id: &str, name: &str, args: Value) {
    stub.push_script(vec![
        StreamChunk::ToolCallDelta {
            slot: 0,
            id: Some(id.into()),
            name: Some(name.into()),
            args_delta: args.to_string(),
        },
        StreamChunk::Done {
            prompt_tokens: Some(4000),
            completion_tokens: Some(30),
            cached_tokens: Some(1200),
        },
    ]);
}

fn discover(stub: &ScriptedProvider, id: &str) {
    tool(
        stub,
        id,
        "batch_execute",
        json!({"calls":[
            {"tool":"list_dir","args":{"path":"."}},
            {"tool":"smart_grep","args":{"pattern":"entrypoint"}}
        ]}),
    );
}

async fn run(actor: &mut SessionActor) {
    actor
        .handle(UiCommand::Prompt {
            text: "Find the relevant file and check the result".into(),
        })
        .await;
}

#[tokio::test]
async fn obsolete_handoffs_cannot_reject_a_normal_answer() {
    for stale in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let stub = Arc::new(ScriptedProvider::new());
        let (mut actor, _channels) = spawn(dir.path(), stub.clone());
        if stale {
            for i in 0..4 {
                tool(&stub, &format!("read-{i}"), "list_dir", json!({"path":"."}));
            }
        }
        tool(
            &stub,
            "legacy",
            "orch_next",
            json!({
                "revision":if stale {6} else {1}, "next":"reasoning",
                "approved":false,"reason":"inspect evidence",
                "pending":[{"id":"a","objective":"inspect"}]
            }),
        );
        stub.script_text("finished normally");
        run(&mut actor).await;
        assert_eq!(
            actor.history().last().unwrap().content.as_deref(),
            Some("finished normally"),
            "{:?}",
            actor.state()
        );
        assert_eq!(
            actor
                .history()
                .iter()
                .filter(|m| m.tool_call_id.as_deref() == Some("legacy"))
                .count(),
            1
        );
    }
}

#[test]
fn roles_roundtrip_and_old_policies_do_not_survive_a_save() {
    let mut p = policy("test", "main");
    let browse = p.roles.get_mut(&Function::Browse).unwrap();
    browse.target = target("other", "small");
    browse.fallbacks = vec![target("test", "main")];
    let cfg = app(p.clone());
    let dir = tempfile::tempdir().unwrap();
    for name in ["models.toml", "models.json"] {
        let path = dir.path().join(name);
        let mut old = serde_json::to_value(&cfg).unwrap();
        old["providers"]["test"]["models"][0]["orch_candidate"] = json!(true);
        old["providers"]["test"]["models"][0]["orch_phases"] = json!(["browse"]);
        old["providers"]["test"]["models"][0]["orch_strategy"] = json!("economy");
        old["orch"]["delegation"] = json!(false);
        old["orch"]["strategy"] = json!("economy");
        old["orch"]["roles"]["perspective"] =
            json!({"target":{"provider":"gone","model":"missing"}});
        old["orch"]["roles"]["browse"]["cost_limit_usd"] = json!(0.00001);
        old["orch"]["max_iterations"] = json!(1);
        old["orch"]["auto_validate"] = json!(true);
        let raw = if name.ends_with(".toml") {
            toml::to_string_pretty(&old).unwrap()
        } else {
            old.to_string()
        };
        std::fs::write(&path, raw).unwrap();
        let loaded = AppConfig::load(dir.path(), Some(&path)).unwrap();
        assert_eq!(loaded.orch.as_ref(), Some(&p));
        assert!(configured(&loaded));
        AppConfig::save_to(&path, &loaded).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        for field in [
            "perspective",
            "cost_limit_usd",
            "max_iterations",
            "auto_validate",
            "economy",
            "orch_strategy",
            "orch_candidate",
            "orch_phases",
            "delegation",
        ] {
            assert!(!text.contains(field), "{name}: {field}");
        }
        let mut saved = AppConfig::load(dir.path(), Some(&path)).unwrap();
        assert_eq!(saved.orch, Some(p.clone()));
        assert_eq!(saved.providers["test"].models, cfg.providers["test"].models);
        saved.orch = None;
        AppConfig::save_to(&path, &saved).unwrap();
        assert!(AppConfig::load(dir.path(), Some(&path))
            .unwrap()
            .orch
            .is_none());
    }
    for value in ["balanced", "economy", "quality", "on"] {
        assert_eq!(
            serde_json::from_value::<Mode>(json!(value)).unwrap(),
            Mode::On
        );
    }
    for value in ["off", "shadow"] {
        assert_eq!(
            serde_json::from_value::<Mode>(json!(value)).unwrap(),
            Mode::Off
        );
    }
    let mut legacy = cfg.clone();
    legacy.orch = None;
    assert!(!configured(&legacy));
    let mut invalid = cfg.clone();
    invalid.orch.as_mut().unwrap().delegation = true;
    assert!(!configured(&invalid));
    let mut invalid = cfg.clone();
    let mut overridden = model("main", true, 1.);
    overridden.sampling_params = Some(json!({"max_tokens": 1000000}));
    invalid.providers.get_mut("test").unwrap().models[0] = ModelEntry::Detailed(overridden);
    assert!(invalid
        .orch
        .as_ref()
        .unwrap()
        .validate(&invalid)
        .unwrap_err()
        .contains("输出限制"));
    let mut invalid = cfg.clone();
    invalid
        .orch
        .as_mut()
        .unwrap()
        .roles
        .remove(&Function::Dispatch);

    assert!(!configured(&invalid));
}

#[tokio::test]
async fn direct_reply_streams_once_without_an_internal_request_or_price_signal() {
    for rate in [None, Some(0.001), Some(100000.)] {
        let dir = tempfile::tempdir().unwrap();
        let stub = Arc::new(ScriptedProvider::new());
        let (mut actor, mut channels) = spawn(dir.path(), stub.clone());
        let mut p = policy("test", "main");
        p.roles
            .get_mut(&Function::Execution)
            .unwrap()
            .fallbacks
            .push(target("test", "small"));
        let mut cfg = app(p);
        let mut main = model("main", true, rate.unwrap_or_default());
        if rate.is_none() {
            main.cost = None;
        }
        cfg.providers.get_mut("test").unwrap().models[0] = main.into();
        actor.orch.configure_app(&cfg);
        stub.script_text("one answer");
        run(&mut actor).await;
        let calls = stub.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].0, "main");
        assert!(!stub.tool_names.lock().unwrap()[0]
            .iter()
            .any(|n| n == "orch_next" || n == "delegate"));
        let messages = stub.seen_messages.lock().unwrap();
        let text = messages[0].join("\n");
        assert!(!text.contains("orch_next") && !text.contains("remaining_usd"));
        assert_eq!(text.matches("Find the relevant file").count(), 1);
        assert_eq!(
            actor.history().last().unwrap().content.as_deref(),
            Some("one answer")
        );
        let mut deltas = String::new();
        let mut answers = Vec::new();
        while let Some(event) = channels.event_rx.try_recv() {
            match event {
                UiEvent::TextDelta { text, .. } => deltas.push_str(&text),
                UiEvent::AssistantMessage(answer) => answers.push(answer),
                UiEvent::Error(err) => panic!("{err}"),
                _ => {}
            }
        }
        assert_eq!(deltas, "one answer");
        assert_eq!(answers, ["one answer"]);
        assert!(!serde_json::to_string(&actor.orch.report())
            .unwrap()
            .contains("usd"));
    }
}

#[tokio::test]
async fn execution_deployment_window_triggers_compaction_before_routed_fitting() {
    let dir = tempfile::tempdir().unwrap();
    let stub = Arc::new(ScriptedProvider::new());
    let (mut actor, _channels) = spawn(dir.path(), stub.clone());
    let mut cfg = app(policy("test", "small"));
    let mut small = model("small", false, 1.);
    small.context_window = Some(20_000);
    cfg.providers.get_mut("test").unwrap().models[1] = small.into();
    actor.orch.configure_app(&cfg);
    // The initial schema excludes optional tools. Cross the compaction threshold
    // even with the smaller wire prefix.
    let early = (0..1900)
        .map(|i| format!("original evidence {i:05}"))
        .collect::<String>();
    stub.script_text(&early);
    run(&mut actor).await;
    stub.script_text("condensed evidence");
    stub.script_text("final response");
    run(&mut actor).await;
    let history = actor.history();
    assert!(
        history.iter().any(|m| m.content.as_ref() == Some(&early)),
        "calls: {:?} sizes: {:?}",
        stub.calls.lock().unwrap(),
        history
            .iter()
            .map(|m| m.content.as_ref().map(String::len))
            .collect::<Vec<_>>()
    );
    let marker = history
        .iter()
        .find(|m| m.notice == Some(husk_llm::types::NoticeKind::Compacted))
        .unwrap();
    let meta: Value = serde_json::from_str(marker.content.as_deref().unwrap()).unwrap();
    assert_eq!(meta["context_window"], 20_000);
    let calls = stub.calls.lock().unwrap();
    assert_eq!(
        calls
            .iter()
            .map(|c| (c.0.as_str(), c.2))
            .collect::<Vec<_>>(),
        [("small", true), ("main", false), ("small", true)]
    );
    let final_input = stub.seen_messages.lock().unwrap()[2].join("\n");
    assert!(final_input.contains("condensed evidence") && !final_input.contains(&early));
}

#[tokio::test]
async fn session_cost_follows_each_routed_deployment_once() {
    let dir = tempfile::tempdir().unwrap();
    let stub = Arc::new(ScriptedProvider::new());
    let (mut actor, mut channels) = spawn(dir.path(), stub.clone());
    let mut p = policy("test", "main");
    p.roles.get_mut(&Function::Browse).unwrap().target = target("test", "small");
    actor.orch.configure_app(&app(p));
    discover(&stub, "sources");
    stub.push_script(vec![
        StreamChunk::ContentDelta("done".into()),
        StreamChunk::Done {
            prompt_tokens: Some(1000),
            completion_tokens: Some(150),
            cached_tokens: None,
        },
    ]);
    run(&mut actor).await;
    let mut snapshots = vec![];
    while let Some(event) = channels.event_rx.try_recv() {
        if let UiEvent::Custom { kind, payload } = event {
            if kind == "husk:session_cost" {
                assert_eq!(payload["partial"], false);
                snapshots.push(payload["total"].as_f64().unwrap());
            }
        }
    }
    // Main: (2800 fresh + 30 output) * 3 + 1200 cached * 0.3.
    // Browse: (1000 fresh + 150 output) * 1.
    assert_eq!(snapshots.len(), 2);
    assert!((snapshots[0] - 0.00885).abs() < 1e-10);
    assert!((snapshots[1] - 0.01000).abs() < 1e-10);
}

#[tokio::test]
async fn repeated_read_reduces_evidence_copies_without_adding_requests_or_changing_history() {
    let marker = "one-distinct-evidence-fragment";
    for (mode, copies) in [(Mode::Off, vec![0, 1, 2, 3]), (Mode::On, vec![0, 1, 1, 1])] {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("source.txt"), marker).unwrap();
        let stub = Arc::new(ScriptedProvider::new());
        let (mut actor, _channels) = spawn(dir.path(), stub.clone());
        *actor.orch.mode.write().unwrap() = mode;
        for id in ["read-a", "read-b", "read-c"] {
            tool(&stub, id, "smart_read", json!({"path":"source.txt"}));
        }
        stub.script_text("answer");
        run(&mut actor).await;
        assert_eq!(
            actor.history().last().unwrap().content.as_deref(),
            Some("answer")
        );
        let messages = stub.seen_messages.lock().unwrap();
        let observed: Vec<_> = messages
            .iter()
            .map(|rows| rows.join("\n").matches(marker).count())
            .collect();
        assert_eq!(observed, copies, "{mode:?}");
        assert_eq!(
            actor
                .history()
                .iter()
                .filter(|row| row.role == Role::Tool
                    && row.content.as_deref().is_some_and(|s| s.contains(marker)))
                .count(),
            3
        );
    }
}

#[tokio::test]
async fn work_routes_between_deployments_in_one_history_without_control_calls() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("source.txt"), "shared-evidence").unwrap();
    let stub = Arc::new(ScriptedProvider::new());
    let other = Arc::new(ScriptedProvider::new());
    let (mut actor, _channels) = spawn(dir.path(), stub.clone());
    let mut p = policy("test", "main");
    p.roles.get_mut(&Function::Browse).unwrap().target = target("test", "small");
    p.roles.get_mut(&Function::Reasoning).unwrap().target = target("other", "main");
    p.roles.get_mut(&Function::Reasoning).unwrap().effort = Some("high".into());
    actor.orch.configure_app(&app(p));
    actor
        .orch
        .providers
        .insert(target("other", "main"), other.clone());
    discover(&stub, "locations");
    for id in ["first", "repeat"] {
        tool(&stub, id, "smart_read", json!({"path":"source.txt"}));
    }
    tool(&stub, "missing", "smart_read", json!({"path":"absent.txt"}));
    tool(
        &other,
        "corrected",
        "smart_read",
        json!({"path":"source.txt"}),
    );
    stub.script_text("done");
    run(&mut actor).await;
    let reports = actor.orch.report();
    assert_eq!(
        reports
            .iter()
            .map(|r| r["role"].as_str().unwrap())
            .collect::<Vec<_>>(),
        [
            "execution",
            "browse",
            "execution",
            "execution",
            "reasoning",
            "execution"
        ],
        "{:?}",
        actor.state()
    );
    assert_eq!(reports[1]["model"], "small");
    assert_eq!(reports[4]["provider"], "other");
    assert_eq!(
        other.reasoning_efforts.lock().unwrap()[0].as_deref(),
        Some("high")
    );
    let seen = other.seen_messages.lock().unwrap()[0].join("\n");
    assert_eq!(seen.matches("shared-evidence").count(), 1);
    assert_eq!(
        actor
            .history()
            .iter()
            .filter(|m| m
                .content
                .as_deref()
                .is_some_and(|v| v.contains("shared-evidence")))
            .count(),
        3
    );
    assert_eq!(reports[3]["read_hits"], 1);
    assert_eq!(reports[5]["read_hits"], 2);
    assert_eq!(
        actor
            .history()
            .iter()
            .filter(|m| m.role == Role::User)
            .count(),
        1
    );
    assert_eq!(
        actor
            .history()
            .iter()
            .filter(|m| m.role == Role::Tool)
            .count(),
        5
    );
    assert!(reports.iter().all(|r| r.get("child_id").is_none()));
    assert_eq!(actor.model_writer().read().unwrap().1, "main");
    assert_eq!(
        actor.history().last().unwrap().content.as_deref(),
        Some("done")
    );
}

#[tokio::test]
async fn ordinary_retries_use_the_role_backup_before_output_without_restarting() {
    let dir = tempfile::tempdir().unwrap();
    let stub = Arc::new(ScriptedProvider::new());
    let (mut actor, _channels) = spawn(dir.path(), stub.clone());
    let mut p = policy("test", "main");
    p.roles
        .get_mut(&Function::Execution)
        .unwrap()
        .fallbacks
        .push(target("test", "small"));
    actor.orch.configure_app(&app(p));
    for _ in 0..husk_llm::sampler::MAX_RETRIES {
        stub.push_script(vec![StreamChunk::Error(
            "provider HTTP 429: rate limit".into(),
        )]);
    }
    std::fs::write(dir.path().join("check"), "backup evidence").unwrap();
    tool(&stub, "read", "smart_read", json!({"path":"check"}));
    stub.script_text("recovered");
    run(&mut actor).await;
    let reports = actor.orch.report();
    assert_eq!(reports.len(), 3, "{:?} {reports:?}", actor.state());
    assert_eq!(reports[0]["retries"], husk_llm::sampler::MAX_RETRIES - 1);
    assert_eq!(reports[1]["model"], "small");
    assert_eq!(reports[1]["success"], true);
    assert_eq!(reports[2]["model"], "small");
    assert_eq!(reports[2]["switched"], false);
    if model("small", false, 1.)
        .prompt_cache
        .unwrap()
        .active_lifetime(None)
        .is_some()
    {
        assert!(reports[2]["estimated_cached"].as_u64().unwrap() > 0);
    }
    assert_eq!(
        actor.history().last().unwrap().content.as_deref(),
        Some("recovered")
    );
    assert_eq!(
        actor
            .history()
            .iter()
            .filter(|m| m.role == Role::User)
            .count(),
        1
    );
}

#[tokio::test]
async fn disabled_or_unconfigured_sessions_do_not_start_automatic_requests() {
    let dir = tempfile::tempdir().unwrap();
    let stub = Arc::new(ScriptedProvider::new());
    let (mut actor, _channels) = spawn(dir.path(), stub.clone());
    actor.orch.configure_app(&Default::default());
    run(&mut actor).await;
    assert!(stub.calls.lock().unwrap().is_empty());
    *actor.orch.mode.write().unwrap() = Mode::Off;
    stub.script_text("manual");
    run(&mut actor).await;
    assert_eq!(stub.calls.lock().unwrap().len(), 1);
    assert!(actor.orch.report().is_empty());
}

#[tokio::test]
async fn obsolete_limits_and_an_invalid_handoff_cannot_stop_an_ordinary_tool_group() {
    let dir = tempfile::tempdir().unwrap();
    let stub = Arc::new(ScriptedProvider::new());
    let (mut actor, _channels) = spawn(dir.path(), stub.clone());
    let mut legacy = serde_json::to_value(policy("test", "main")).unwrap();
    legacy["strategy"] = json!("economy");
    legacy["max_iterations"] = json!(1);
    legacy["termination"] = json!("on_failure");
    legacy["auto_validate"] = json!(true);
    legacy["budget_usd"] = json!(0.00000001);
    legacy["roles"]["execution"]["cost_limit_usd"] = json!(0.00000001);
    legacy["roles"]["execution"]["timeout_seconds"] = json!(0);
    actor
        .orch
        .configure_app(&app(serde_json::from_value(legacy).unwrap()));
    stub.push_script(vec![
        StreamChunk::ToolCallDelta {
            slot: 0,
            id: Some("missing".into()),
            name: Some("smart_read".into()),
            args_delta: json!({"path":"absent.txt"}).to_string(),
        },
        StreamChunk::ToolCallDelta {
            slot: 1,
            id: Some("legacy".into()),
            name: Some("orch_next".into()),
            args_delta: "{}".into(),
        },
        StreamChunk::ToolCallDelta {
            slot: 2,
            id: Some("list".into()),
            name: Some("list_dir".into()),
            args_delta: json!({"path":"."}).to_string(),
        },
        StreamChunk::Done {
            prompt_tokens: Some(4000),
            completion_tokens: Some(30),
            cached_tokens: None,
        },
    ]);
    tool(&stub, "inspect", "list_dir", json!({"path":"."}));
    stub.script_text("complete");
    run(&mut actor).await;
    assert_eq!(
        actor.history().last().unwrap().content.as_deref(),
        Some("complete")
    );
    for id in ["missing", "legacy", "list", "inspect"] {
        let rows: Vec<_> = actor
            .history()
            .iter()
            .filter(|m| m.tool_call_id.as_deref() == Some(id))
            .collect();
        assert_eq!(rows.len(), 1);
        assert_eq!(
            rows[0].is_error == Some(true),
            matches!(id, "missing" | "legacy"),
            "{id}"
        );
    }
}

#[tokio::test]
async fn manual_and_routed_turns_follow_the_same_plan_goal_and_project_policy() {
    use husk_llm::types::NoticeKind;
    for mode in ["plan", "goal", "build"] {
        for routing in [Mode::Off, Mode::On] {
            let dir = tempfile::tempdir().unwrap();
            let stub = Arc::new(ScriptedProvider::new());
            match mode {
                "plan" => {
                    tool(&stub, "inspect", "list_dir", json!({"path":"."}));
                    stub.script_text("draft");
                    stub.script_text("no deliverable");
                }
                "goal" => {
                    stub.script_text("initial");
                    tool(
                        &stub,
                        "blocked",
                        "goal_blocked",
                        json!({"reason":"missing decision"}),
                    );
                }
                _ => {
                    tool(
                        &stub,
                        "write",
                        "apply_patch",
                        json!({"patch":"*** Begin Patch\n*** Add File: loose/a.rs\n+fn a() {}\n*** End Patch\n"}),
                    );
                    stub.script_text("added it");
                }
            }
            let (mut actor, _channels) = spawn(dir.path(), stub.clone());
            *actor.agent_mode_writer().write().unwrap() = mode.into();
            *actor.orch.mode.write().unwrap() = routing;
            run(&mut actor).await;
            let nudges: Vec<_> = actor
                .history()
                .iter()
                .filter(|m| m.notice == Some(NoticeKind::Hidden))
                .filter_map(|m| m.content.as_deref())
                .collect();
            assert_eq!(
                nudges.len(),
                usize::from(mode != "build"),
                "{mode} {routing:?} {nudges:?}"
            );
            assert!(
                matches!(actor.state(), agent_ipc::AgentState::Finished),
                "{mode} {routing:?} {:?}",
                actor.state()
            );
            let calls = stub.calls.lock().unwrap().len();
            match mode {
                "plan" => {
                    assert_eq!(calls, 3);
                    assert!(nudges[0].contains("submit_plan"));
                    assert!(stub
                        .tool_names
                        .lock()
                        .unwrap()
                        .iter()
                        .all(|tools| tools.iter().any(|name| name == "submit_plan")));
                }
                "goal" => {
                    assert_eq!(calls, 2);
                    assert!(
                        nudges[0].contains(husk_coding::tool_catalog::PROMPTS.goal_nudge.as_str())
                    );
                    assert!(actor
                        .history()
                        .last()
                        .unwrap()
                        .content
                        .as_deref()
                        .unwrap()
                        .contains("missing decision"));
                }
                _ => {
                    assert_eq!(calls, 2);
                    assert!(dir.path().join("loose/a.rs").exists());
                }
            }
        }
    }
}

#[tokio::test]
async fn a_read_only_observation_returns_to_execution_and_respects_the_live_permission_gate() {
    use agent_kernel::permissions::PermissionMode;
    for allow in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("source"), "before\n").unwrap();
        let stub = Arc::new(ScriptedProvider::new());
        let (mut actor, _channels) = spawn(dir.path(), stub.clone());
        if !allow {
            actor
                .permissions_writer()
                .write()
                .unwrap()
                .set_mode(PermissionMode::DontAsk);
        }
        let mut p = policy("test", "main");
        p.roles.get_mut(&Function::Browse).unwrap().target = target("test", "small");
        actor.orch.configure_app(&app(p));
        discover(&stub, "list");
        tool(&stub, "read", "smart_read", json!({"path":"source"}));
        tool(
            &stub,
            "change",
            "apply_patch",
            json!({"patch":"*** Begin Patch\n*** Update File: source\n@@\n-before\n+after\n*** End Patch\n"}),
        );
        tool(&stub, "verify", "smart_read", json!({"path":"source"}));
        stub.script_text("reported");
        run(&mut actor).await;
        let tools = stub.tool_names.lock().unwrap();
        assert!(!tools[1].iter().any(|n| n == "apply_patch"));
        assert!(tools[2].iter().any(|n| n == "apply_patch"));
        let reports = actor.orch.report();
        assert_eq!(reports[1]["model"], "small");
        assert_eq!(reports[2]["model"], "main");
        let result = actor
            .history()
            .iter()
            .find(|m| m.tool_call_id.as_deref() == Some("change"))
            .unwrap();
        assert_eq!(result.is_error == Some(true), !allow, "{result:?}");
        let expected = if allow { "after" } else { "before" };
        assert_eq!(
            std::fs::read_to_string(dir.path().join("source"))
                .unwrap()
                .trim(),
            expected
        );
        assert!(actor
            .history()
            .iter()
            .any(|m| m.tool_call_id.as_deref() == Some("verify")
                && m.content.as_deref().is_some_and(|s| s.contains(expected))));
        assert_eq!(
            actor.history().last().unwrap().content.as_deref(),
            Some("reported")
        );
    }
}

#[tokio::test]
async fn read_only_roles_cannot_settle_the_host_contract_or_mutate_the_todo_list() {
    for (mode, name, args) in [
        (
            "plan",
            "submit_plan",
            json!({"summary":"early","steps":[{"title":"Inspect","files":[]}],"risks":[],"verification":[]}),
        ),
        ("goal", "goal_blocked", json!({"reason":"early"})),
        (
            "build",
            "todo",
            json!({"action":"create","content":"unauthorized"}),
        ),
        (
            "build",
            "batch_execute",
            json!({"calls":[{"tool":"apply_patch","args":{"patch":"*** Begin Patch\n*** Add File: unexpected.txt\n+bad\n*** End Patch"}}]}),
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let stub = Arc::new(ScriptedProvider::new());
        let (mut actor, _channels) = spawn(dir.path(), stub.clone());
        *actor.agent_mode_writer().write().unwrap() = mode.into();
        let mut p = policy("test", "main");
        p.roles.get_mut(&Function::Execution).unwrap().tools = ToolAccess::ReadOnly;
        actor.orch.configure_app(&app(p));
        tool(&stub, "forged", name, args);
        stub.script_text("denied");
        if mode != "build" {
            stub.script_text("denied");
        }
        run(&mut actor).await;
        let tools = stub.tool_names.lock().unwrap();
        for required in ["context_lookup", "skill"] {
            assert!(tools[0].iter().any(|n| n == required), "{mode}: {required}");
        }
        assert!(tools[0].iter().any(|n| n == "smart_read"));
        if name != "batch_execute" {
            assert!(!tools[0].iter().any(|n| n == name), "{mode}: {name}");
        }
        let result = actor
            .history()
            .iter()
            .find(|m| m.tool_call_id.as_deref() == Some("forged"))
            .unwrap();
        assert!(
            result.is_error == Some(true)
                || result
                    .content
                    .as_deref()
                    .unwrap_or_default()
                    .contains("rejected")
                || result
                    .content
                    .as_deref()
                    .unwrap_or_default()
                    .contains("not batchable"),
            "{mode}: {result:?}"
        );
        assert!(!dir.path().join("unexpected.txt").exists());
    }
}

#[tokio::test]
async fn real_search_and_patch_do_not_reuse_stale_evidence_or_replay_effects() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("evidence.txt");
    std::fs::write(&path, "old evidence\n").unwrap();
    let stub = Arc::new(ScriptedProvider::new());
    let (mut actor, _channels) = spawn(dir.path(), stub.clone());
    let mut p = policy("test", "main");
    p.roles
        .get_mut(&Function::Execution)
        .unwrap()
        .fallbacks
        .push(target("test", "small"));
    p.roles.get_mut(&Function::Browse).unwrap().tools = ToolAccess::Session;
    actor.orch.configure_app(&app(p));

    for id in ["q1", "q2"] {
        tool(
            &stub,
            id,
            "smart_grep",
            json!({"pattern":"evidence","path":"."}),
        );
    }
    tool(
        &stub,
        "write",
        "apply_patch",
        json!({"patch":"*** Begin Patch\n*** Update File: evidence.txt\n@@\n-old evidence\n+new evidence\n*** End Patch"}),
    );

    tool(
        &stub,
        "q3",
        "smart_grep",
        json!({"pattern":"evidence","path":"."}),
    );
    stub.script_text("complete");
    run(&mut actor).await;
    let reports = actor.orch.report();
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "new evidence\n",
        "{:?}",
        actor
            .history()
            .iter()
            .filter(|m| m.role == Role::Tool)
            .collect::<Vec<_>>()
    );
    assert_eq!(reports[2]["role"], "execution", "the query was repeated");
    assert_eq!(reports[2]["read_hits"], 1);
    assert_eq!(reports[4]["read_misses"], 2);
    assert_eq!(reports[4]["role"], "execution", "a check after a write");
    assert_eq!(
        actor
            .history()
            .iter()
            .filter(|m| m.tool_call_id.as_deref() == Some("write"))
            .count(),
        1
    );
    assert!(actor
        .history()
        .iter()
        .any(|m| m.tool_call_id.as_deref() == Some("q3")
            && m.content.as_deref().unwrap().contains("new evidence")));
}

#[test]
fn cached_observations_require_live_content_and_link_access() {
    use agent_capabilities::{LinkedRoot, LinkedRoots, RootAccess, WorkspaceCtx};
    let dir = tempfile::tempdir().unwrap();
    let link = tempfile::tempdir().unwrap();
    let roots = Arc::new(LinkedRoots::default());
    roots.set(vec![LinkedRoot {
        path: link.path().canonicalize().unwrap(),
        access: RootAccess::Read,
    }]);
    let mut ctx = ToolCtx::new().with_workspace(dir.path());
    ctx.install_linked_roots(roots.clone());
    let ctx = Arc::new(ctx);
    let path = link.path().join("evidence.txt");
    std::fs::write(&path, "answer A").unwrap();
    let args = json!({"path":path});
    let key = || context::read_key(&ctx, "smart_read", &args);
    let first = key().unwrap();
    assert_eq!(key(), Some(first.clone()));
    std::fs::write(&path, "answer B").unwrap();
    assert_ne!(key().unwrap(), first);
    roots.set(vec![]);
    assert_eq!(key(), None);
    let list = || context::read_key(&ctx, "list_dir", &json!({"path":"."}));
    let before = list().unwrap();
    std::fs::write(dir.path().join("new.txt"), "data").unwrap();
    assert_ne!(list().unwrap(), before);
}

#[tokio::test]
async fn explicit_delegation_stays_on_dispatch_and_shares_no_child_history() {
    let dir = tempfile::tempdir().unwrap();
    let stub = Arc::new(ScriptedProvider::new());
    let (mut actor, _channels) = spawn(dir.path(), stub.clone());
    let mut p = policy("test", "main");
    p.delegation = true;
    p.roles.get_mut(&Function::Dispatch).unwrap().tools = ToolAccess::Session;
    actor.orch.configure_app(&app(p));
    tool(
        &stub,
        "parent",
        "todo",
        json!({"action":"add","text":"Tasks"}),
    );
    tool(
        &stub,
        "child",
        "todo",
        json!({"action":"add","parent":1,"text":"inspect"}),
    );
    tool(
        &stub,
        "delegated",
        "delegate",
        json!({"task":"inspect","readonly":true}),
    );
    stub.script_text("independent result");
    stub.script_text("final");
    run(&mut actor).await;
    let reports = actor.orch.report();
    assert_eq!(
        reports[2]["role"],
        "dispatch",
        "{:?}",
        actor
            .history()
            .iter()
            .filter(|m| m.role == Role::Tool)
            .collect::<Vec<_>>()
    );
    assert!(reports[3]["child_id"].is_number(), "{reports:?}");
    assert!(!stub.tool_names.lock().unwrap()[3]
        .iter()
        .any(|n| n == "delegate" || n == "orch_next"));
    assert!(!actor
        .history()
        .iter()
        .any(|m| m.role == Role::Assistant && m.content.as_deref() == Some("independent result")));
    assert_eq!(
        actor.history().last().unwrap().content.as_deref(),
        Some("final")
    );
    assert!(agent_kernel::tools::delegate::active_children(actor.child_owner()).is_empty());
}

#[tokio::test]
async fn cancellation_closes_the_attempt_without_retry() {
    let dir = tempfile::tempdir().unwrap();
    let stub = Arc::new(ScriptedProvider::new());
    let (mut actor, _channels) = spawn(dir.path(), stub.clone());
    let mut p = policy("test", "main");
    p.roles
        .get_mut(&Function::Execution)
        .unwrap()
        .fallbacks
        .push(target("test", "small"));
    actor.orch.configure_app(&app(p));
    *stub.gate.lock().unwrap() = Some(Arc::new(tokio::sync::Notify::new()));
    let flag = actor.cancel_writer();
    let signal = async {
        {
            while stub.gate.lock().unwrap().is_some() {
                tokio::task::yield_now().await;
            }
            flag.store(true, std::sync::atomic::Ordering::Release);
        }
    };
    tokio::time::timeout(Duration::from_secs(4), async {
        tokio::join!(run(&mut actor), signal);
    })
    .await
    .unwrap();
    let reports = actor.orch.report();
    assert_eq!(reports.len(), 1);
    assert_eq!(reports[0]["success"], false);
    assert!(matches!(actor.state(), agent_ipc::AgentState::Failed(_)));
}

#[tokio::test]
async fn a_steer_while_sampling_invalidates_the_unexecuted_action() {
    let dir = tempfile::tempdir().unwrap();
    let stub = Arc::new(ScriptedProvider::new());
    let (mut actor, _channels) = spawn(dir.path(), stub.clone());
    let gate = Arc::new(tokio::sync::Notify::new());
    *stub.gate.lock().unwrap() = Some(gate.clone());
    tool(
        &stub,
        "old",
        "apply_patch",
        json!({"patch":"*** Begin Patch\n*** Add File: unwanted.txt\n+old\n*** End Patch"}),
    );
    stub.script_text("revised");
    let steering = actor.steer_writer();
    let update = async {
        while stub.gate.lock().unwrap().is_some() {
            tokio::task::yield_now().await;
        }
        steering
            .send("Read only, cancel the pending edit".into())
            .await
            .unwrap();
        gate.notify_one();
    };
    tokio::time::timeout(Duration::from_secs(4), async {
        tokio::join!(run(&mut actor), update);
    })
    .await
    .unwrap();
    assert!(!dir.path().join("unwanted.txt").exists());
    assert_eq!(
        actor.history().last().unwrap().content.as_deref(),
        Some("revised")
    );
    assert!(stub.seen_messages.lock().unwrap()[1]
        .iter()
        .any(|m| m.contains("cancel the pending edit")));
}

#[tokio::test]
async fn partial_stream_failure_does_not_switch_or_repeat_output() {
    let dir = tempfile::tempdir().unwrap();
    let stub = Arc::new(ScriptedProvider::new());
    let (mut actor, _channels) = spawn(dir.path(), stub.clone());
    let mut p = policy("test", "main");
    p.roles
        .get_mut(&Function::Execution)
        .unwrap()
        .fallbacks
        .push(target("test", "small"));
    actor.orch.configure_app(&app(p));
    stub.push_script(vec![
        StreamChunk::ContentDelta("partial".into()),
        StreamChunk::Error("provider HTTP 429: rate limit".into()),
    ]);
    run(&mut actor).await;
    assert!(matches!(actor.state(), agent_ipc::AgentState::Failed(_)));
    assert_eq!(stub.calls.lock().unwrap().len(), 1);
    assert!(actor
        .history()
        .iter()
        .any(|row| row.content.as_deref() == Some("partial")));
}

#[tokio::test]
async fn an_ineligible_browse_model_cannot_interrupt_an_image_task() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("input.png");
    std::fs::write(&path, vec![0u8; 1024]).unwrap();
    let stub = Arc::new(ScriptedProvider::new());
    let (mut actor, _channels) = spawn(dir.path(), stub.clone());
    let mut p = policy("test", "main");
    p.roles.get_mut(&Function::Browse).unwrap().target = target("test", "small");
    let mut cfg = app(p);
    let mut primary = model("main", true, 1.);
    primary.input = vec!["image".into()];
    cfg.providers.get_mut("test").unwrap().models[0] = primary.into();
    actor.orch.configure_app(&cfg);
    discover(&stub, "files");
    stub.script_text("checked");
    actor
        .handle(UiCommand::Prompt {
            text: format!("Inspect <attached-image path=\"{}\"/>", path.display()),
        })
        .await;
    assert_eq!(
        actor.history().last().unwrap().content.as_deref(),
        Some("checked"),
        "{:?}",
        actor.state()
    );
    let reports = actor.orch.report();
    assert_eq!(reports.len(), 2);
    assert!(reports
        .iter()
        .all(|r| r["role"] == "execution" && r["model"] == "main"));
}

#[tokio::test]
async fn project_investigation_uses_independent_sources_inside_batches() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("src")).unwrap();
    for file in ["intro", "src/index", "src/a", "src/b", "src/c", "src/d"] {
        std::fs::write(dir.path().join(file), format!("evidence-{file}")).unwrap();
    }
    let stub = Arc::new(ScriptedProvider::new());
    let (mut actor, _channels) = spawn(dir.path(), stub.clone());
    let mut p = policy("test", "main");
    p.roles.get_mut(&Function::Reasoning).unwrap().target = target("test", "small");
    actor.orch.configure_app(&app(p));

    tool(&stub, "map", "smart_read", json!({"path":"src/index"}));
    tool(
        &stub,
        "overview",
        "batch_execute",
        json!({"calls":[
            {"tool":"list_dir","args":{"path":"."}},
            {"tool":"smart_read","args":{"path":"intro"}},
            {"tool":"list_dir","args":{"path":"src"}},
            {"tool":"smart_read","args":{"path":"src/index"}}
        ]}),
    );
    let reads = ["src/a", "src/b", "src/c", "src/d"]
        .map(|path| json!({"tool":"smart_read","args":{"path":path,"start":1,"end":1}}));
    tool(&stub, "sources", "batch_execute", json!({"calls":reads}));
    stub.script_text("project summary");
    run(&mut actor).await;

    let reports = actor.orch.report();
    assert_eq!(reports.len(), 4, "{:?}", actor.state());
    assert!(reports.iter().all(|r| r.get("child_id").is_none()));
    let inputs = stub.seen_messages.lock().unwrap();
    assert_eq!(inputs.len(), 4);
    let last = inputs[3].join("\n");
    assert_eq!(last.matches("4 calls · 4 ok · 0 failed").count(), 2);
    for path in ["intro", "src/index", "src/a", "src/b", "src/c", "src/d"] {
        assert!(last.contains(&format!("evidence-{path}")), "{path}");
    }
    assert_eq!(
        reports
            .iter()
            .map(|r| r["role"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["execution", "execution", "reasoning", "reasoning"]
    );
    assert_eq!(reports[3]["model"], "small");
    assert_eq!(reports[3]["switched"], false);
}

#[tokio::test]
async fn incidental_lookups_and_repeated_or_failed_reads_keep_execution_available() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("source"), "one\ntwo\n").unwrap();
    let stub = Arc::new(ScriptedProvider::new());
    let (mut actor, _channels) = spawn(dir.path(), stub.clone());
    tool(&stub, "list", "list_dir", json!({"path":"."}));
    tool(
        &stub,
        "read",
        "batch_execute",
        json!({"calls":[
            {"tool":"smart_read","args":{"path":"source","start":1,"end":1}},
            {"name":"smart_read","arguments":{"path":"./source","start":2,"end":2}},
            {"tool":"smart_read","args":{"path":dir.path().join("source"),"start":1,"end":2}},
            {"tool":"smart_read","args":{"path":"missing"}},
            {"tool":"apply_patch","args":{"patch":"*** Begin Patch\n*** Add File: unexpected\n+bad\n*** End Patch"}}
        ]}),
    );
    tool(&stub, "search", "smart_grep", json!({"pattern":"two"}));
    tool(
        &stub,
        "change",
        "apply_patch",
        json!({"patch":"*** Begin Patch\n*** Update File: source\n@@\n-one\n+edited\n two\n*** End Patch"}),
    );
    stub.script_text("done");
    run(&mut actor).await;
    let reports = actor.orch.report();
    assert_eq!(
        reports
            .iter()
            .map(|r| r["role"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["execution"; 5]
    );
    let batch = stub.seen_messages.lock().unwrap()[2].join("\n");
    assert!(batch.contains("5 calls · 3 ok · 2 failed"));
    assert!(batch.contains("smart_read (error)") && batch.contains("apply_patch (rejected)"));
    assert!(stub.tool_names.lock().unwrap()[3]
        .iter()
        .any(|name| name == "apply_patch"));
    assert!(!dir.path().join("unexpected").exists());
    assert_eq!(
        std::fs::read_to_string(dir.path().join("source")).unwrap(),
        "edited\ntwo\n"
    );
}

#[tokio::test]
async fn batch_evidence_follows_the_authorized_call_after_hooks() {
    use agent_kernel::hooks::{AgentHook, HookChain};

    struct Rewrite;
    #[async_trait::async_trait]
    impl AgentHook for Rewrite {
        fn id(&self) -> &str {
            "review-reads"
        }

        async fn before_tool_execute(
            &self,
            _: &ToolCtx,
            call: &mut ToolCall,
        ) -> anyhow::Result<()> {
            if call.name == "smart_read" {
                let args: Value = serde_json::from_str(&call.arguments)?;
                match args["path"].as_str() {
                    Some("alias") => call.arguments = json!({"path":"actual"}).to_string(),
                    Some("denied") => anyhow::bail!("read denied"),
                    _ => {}
                }
            }
            Ok(())
        }
    }

    let dir = tempfile::tempdir().unwrap();
    for file in ["actual", "alias", "denied"] {
        std::fs::write(dir.path().join(file), format!("evidence-{file}")).unwrap();
    }
    let stub = Arc::new(ScriptedProvider::new());
    let (mut actor, _channels) = spawn(dir.path(), stub.clone());
    let hooks = HookChain::new();
    hooks.replace(vec![Arc::new(Rewrite)]);
    actor.set_hooks(hooks);
    let calls =
        ["actual", "alias", "denied"].map(|path| json!({"tool":"smart_read","args":{"path":path}}));
    tool(&stub, "sources", "batch_execute", json!({"calls":calls}));
    stub.script_text("one source");
    run(&mut actor).await;
    let input = stub.seen_messages.lock().unwrap()[1].join("\n");
    assert_eq!(input.matches("evidence-actual").count(), 2);
    assert!(input.contains("read denied"));
    assert!(!input.contains("evidence-alias") && !input.contains("evidence-denied"));
    assert_eq!(actor.orch.report()[1]["role"], "execution");
}

#[tokio::test]
async fn independent_queries_can_span_requests_but_do_not_follow_a_new_objective() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("src")).unwrap();
    let stub = Arc::new(ScriptedProvider::new());
    let (mut actor, _channels) = spawn(dir.path(), stub.clone());
    tool(&stub, "root", "list_dir", json!({"path":"."}));
    stub.script_text("first answer");
    run(&mut actor).await;

    tool(&stub, "subtree", "list_dir", json!({"path":"src"}));
    tool(&stub, "again", "list_dir", json!({"path":"./src"}));
    tool(
        &stub,
        "other",
        "smart_grep",
        json!({"pattern":"entrypoint"}),
    );
    stub.script_text("second answer");
    actor
        .handle(UiCommand::Prompt {
            text: "Investigate another objective".into(),
        })
        .await;
    assert_eq!(
        actor
            .orch
            .report()
            .iter()
            .map(|r| r["role"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["execution", "execution", "execution", "browse"]
    );
}

#[tokio::test]
async fn successive_reads_can_supply_independent_sources_for_the_same_task() {
    let dir = tempfile::tempdir().unwrap();
    for path in ["left", "right"] {
        std::fs::write(dir.path().join(path), format!("evidence-{path}")).unwrap();
    }
    let stub = Arc::new(ScriptedProvider::new());
    let (mut actor, _channels) = spawn(dir.path(), stub.clone());
    tool(&stub, "left", "smart_read", json!({"path":"left"}));
    tool(&stub, "again", "smart_read", json!({"path":"./left"}));
    tool(&stub, "lookup", "list_dir", json!({"path":"."}));
    tool(&stub, "right", "smart_read", json!({"path":"right"}));
    tool(
        &stub,
        "focus",
        "smart_read",
        json!({"path":"right","start":1,"end":1}),
    );
    tool(
        &stub,
        "implement",
        "apply_patch",
        json!({"patch":"*** Begin Patch\n*** Add File: choice\n+right\n*** End Patch\n"}),
    );
    stub.script_text("decision");
    run(&mut actor).await;
    let reports = actor.orch.report();
    assert_eq!(
        reports
            .iter()
            .map(|r| r["role"].as_str().unwrap())
            .collect::<Vec<_>>(),
        [
            "execution",
            "execution",
            "execution",
            "execution",
            "reasoning",
            "execution",
            "execution"
        ]
    );
    assert_eq!(
        std::fs::read_to_string(dir.path().join("choice")).unwrap(),
        "right\n"
    );
    let context = stub.seen_messages.lock().unwrap()[4].join("\n");
    assert!(context.contains("evidence-left") && context.contains("evidence-right"));
}

#[tokio::test]
async fn verifying_a_change_keeps_execution_for_multiple_sources_and_queries() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("before"), "original").unwrap();
    let stub = Arc::new(ScriptedProvider::new());
    let (mut actor, _channels) = spawn(dir.path(), stub.clone());
    tool(
        &stub,
        "change",
        "apply_patch",
        json!({"patch":"*** Begin Patch\n*** Add File: after\n+updated\n*** End Patch\n"}),
    );
    tool(
        &stub,
        "compare",
        "batch_execute",
        json!({"calls":[
            {"tool":"smart_read","args":{"path":"before"}},
            {"tool":"smart_read","args":{"path":"after"}}
        ]}),
    );
    discover(&stub, "check");
    tool(
        &stub,
        "finish",
        "apply_patch",
        json!({"patch":"*** Begin Patch\n*** Add File: verified\n+done\n*** End Patch\n"}),
    );
    stub.script_text("complete");
    run(&mut actor).await;
    let reports = actor.orch.report();
    assert_eq!(reports[2]["role"], "execution");
    assert_eq!(reports[3]["role"], "execution");
    assert!(dir.path().join("verified").is_file());
}

#[tokio::test]
async fn independent_sources_in_one_group_supply_reasoning_without_a_handoff_request() {
    let dir = tempfile::tempdir().unwrap();
    let stub = Arc::new(ScriptedProvider::new());
    let (mut actor, _channels) = spawn(dir.path(), stub.clone());
    let mut p = policy("test", "main");
    p.roles.get_mut(&Function::Reasoning).unwrap().target = target("test", "small");
    actor.orch.configure_app(&app(p));
    std::fs::create_dir(dir.path().join("src")).unwrap();
    for path in ["left", "right"] {
        std::fs::write(dir.path().join(path), format!("evidence-{path}")).unwrap();
    }
    let mut group = Vec::new();
    for (slot, (name, path)) in [
        ("smart_read", "right"),
        ("list_dir", "src"),
        ("smart_read", "left"),
        ("list_dir", "."),
    ]
    .into_iter()
    .enumerate()
    {
        group.push(StreamChunk::ToolCallDelta {
            slot,
            id: Some(format!("observation-{slot}")),
            name: Some(name.into()),
            args_delta: json!({"path":path}).to_string(),
        });
    }
    group.push(StreamChunk::Done {
        prompt_tokens: Some(100),
        completion_tokens: Some(10),
        cached_tokens: None,
    });
    stub.push_script(group);
    stub.script_text("decision");
    run(&mut actor).await;
    let reports = actor.orch.report();
    assert_eq!(reports.len(), 2);
    assert_eq!(reports[1]["role"], "reasoning");
    assert_eq!(reports[1]["model"], "small");
    let context = stub.seen_messages.lock().unwrap()[1].join("\n");
    assert!(context.contains("evidence-left") && context.contains("evidence-right"));
    assert_eq!(
        actor.history().last().unwrap().content.as_deref(),
        Some("decision")
    );
}

#[tokio::test]
async fn required_images_exclude_text_only_and_undersized_targets_before_sampling() {
    for supports_image in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("input.png");
        std::fs::write(&path, vec![0u8; 96 * 1024]).unwrap();
        let stub = Arc::new(ScriptedProvider::new());
        let (mut actor, _channels) = spawn(dir.path(), stub.clone());
        let mut p = policy("test", "main");
        p.roles
            .get_mut(&Function::Execution)
            .unwrap()
            .fallbacks
            .push(target("test", "small"));
        let mut cfg = app(p);
        let mut primary = model("main", true, 3.);
        if supports_image {
            primary.input = vec!["image".into()];
            primary.input_limits = Some(husk_llm::config::InputLimits {
                max_request_bytes: Some(120 * 1024),
                ..Default::default()
            });
        }
        let mut alternative = model("small", false, 1.);
        alternative.input = vec!["image".into()];
        cfg.providers.get_mut("test").unwrap().models = vec![
            ModelEntry::Detailed(primary),
            ModelEntry::Detailed(alternative),
        ];
        actor.orch.configure_app(&cfg);
        stub.script_text("checked");
        actor
            .handle(UiCommand::Prompt {
                text: format!(
                    "Check the image <attached-image path=\"{}\"/>",
                    path.display()
                ),
            })
            .await;
        let calls = stub.calls.lock().unwrap();
        assert_eq!(calls.len(), 1, "{:?}", actor.state());
        assert_eq!(calls[0].0, "small", "supports_image={supports_image}");
        assert!(actor.history().iter().any(|m| m.images.len() == 1));
    }
}

#[test]
fn script_history_keeps_error_images_and_excludes_stale_calls_in_routed_views() {
    let mut views = Views::default();
    let tgt = target("test", "main");
    let mut ask = ChatMessage::assistant("");
    ask.tool_calls = Some(vec![ToolCall {
        id: "s".into(),
        name: "codemode".into(),
        arguments: "{}".into(),
    }]);
    ask.provider_state = Some(husk_llm::ProviderState {
        origin: "test".into(),
        model: "main".into(),
        data: json!([{"id":"s","name":"codemode","arguments":"{}","signature":"opaque"}])
            .to_string(),
    });
    let mut result = ChatMessage::tool_result_err("s", "Empty program");
    result
        .images
        .push(husk_llm::types::ImageRef::for_path("proof.png".into()).unwrap());
    let mut stale = ChatMessage::assistant("Checking the next file.");
    stale.tool_calls = Some(vec![ToolCall {
        id: "s".into(),
        name: "archived_script_result".into(),
        arguments: r#"{"input_omitted":true}"#.into(),
    }]);
    let rows = [
        ChatMessage::user("inspect"),
        ask,
        result.clone(),
        stale,
        ChatMessage::tool_result_err("s", "unknown tool 'archived_script_result'"),
    ];
    views.issuer = Some(tgt.clone());
    views.sync(&rows).unwrap();
    let mut vision = model("main", true, 1.);
    vision.input.push("image".into());
    let view = views
        .project(
            &rows,
            Function::Execution,
            &tgt,
            &vision,
            &None,
            &None,
            None,
            &Default::default(),
        )
        .unwrap();
    assert_eq!(view.messages.len(), 3);
    let report = &view.messages[1];
    assert_eq!(report.notice, Some(husk_llm::types::NoticeKind::Host));
    assert_eq!(report.is_error, Some(true));
    assert!(report.content.as_deref().unwrap().contains("Empty program"));
    assert_eq!(report.images, result.images);
    assert_eq!(view.messages[2].content, rows[3].content);
    assert!(view
        .messages
        .iter()
        .all(|m| m.tool_calls.is_none() && m.tool_call_id.is_none() && m.provider_state.is_none()));
    assert_eq!(view.input, estimate_tokens(&view.messages) as u64);
    assert_eq!(rows[1].tool_calls.as_ref().unwrap()[0].name, "codemode");
}

#[test]
fn routed_device_observation_expiry_precedes_image_and_budget_checks() {
    let mut views = Views::default();
    let target = target("test", "main");
    let mut deployment = model("main", false, 1.);
    deployment.input = vec!["text".into()];
    deployment.context_window = Some(900);
    let mut call = ChatMessage::assistant("").with_model_reasoning("main", "source".into());
    call.tool_calls = Some(vec![ToolCall {
        id: "shot".into(),
        name: "screenshot".into(),
        arguments: "{}".into(),
    }]);
    let image = husk_llm::types::ImageRef::for_path(
        "/profile/device-observations/husk-observation-missing.png".into(),
    )
    .unwrap();
    let history = [
        ChatMessage::system("host"),
        ChatMessage::user("inspect"),
        call,
        ChatMessage::tool_result("shot", "receipt").tool_result_with_images(vec![image]),
    ];
    views.issuer = Some(target.clone());
    views.sync(&history).unwrap();
    let mut projected = history.clone();
    crate::device::Slot::default().project_observations(&mut projected);
    let view = views
        .project(
            &projected,
            Function::Execution,
            &target,
            &deployment,
            &None,
            &None,
            None,
            &Default::default(),
        )
        .unwrap();
    assert_eq!(view.messages, projected);
    assert_eq!(view.messages[2].reasoning.as_deref(), Some("source"));
    assert!(view.messages[3].images.is_empty());
    assert_eq!(history[3].images.len(), 1);
}

#[tokio::test]
async fn late_window_frame_reselects_the_model_once_and_updates_the_matching_preview() {
    use agent_kernel::permissions::PermissionGate;
    use base64::{engine::general_purpose::STANDARD, Engine as _};
    let dir = tempfile::tempdir().unwrap();
    let slot = Arc::new(crate::device::Slot::default());
    let (link, mut history) = slot.test_pending_action(dir.path()).await;
    let path = dir.path().join("input.png");
    image::DynamicImage::new_rgb8(2, 2).save(&path).unwrap();
    let bytes = std::fs::read(&path).unwrap();
    history[1]
        .images
        .push(husk_llm::types::ImageRef::for_path(path).unwrap());
    let (events, mut rx) = UiSink::channel();
    let context = LiveContext::new(
        dir.path(),
        Arc::new(RwLock::new("build".into())),
        Arc::new(RwLock::new(PermissionGate::from_mode_str(
            "bypassPermissions",
        ))),
        Default::default(),
        256000,
        Arc::downgrade(&slot),
        events.clone(),
    );
    let mut orch = Session::default();
    let mut p = policy("test", "main");
    p.roles
        .get_mut(&Function::Execution)
        .unwrap()
        .fallbacks
        .push(target("test", "small"));
    let mut cfg = app(p);
    let mut first = model("main", true, 1.);
    first.input = vec!["image".into()];
    first.input_limits = Some(husk_llm::config::InputLimits {
        images: Some(husk_llm::ImageLimits {
            max_per_request: Some(1),
            ..Default::default()
        }),
        ..Default::default()
    });
    let mut second = model("small", false, 1.);
    second.input = vec!["image".into()];
    cfg.providers.get_mut("test").unwrap().models =
        vec![ModelEntry::Detailed(first), ModelEntry::Detailed(second)];
    orch.configure_app(&cfg);
    *orch.mode.write().unwrap() = Mode::On;
    for id in ["main", "small"] {
        orch.providers
            .insert(target("test", id), Arc::new(ScriptedProvider::new()));
    }
    let mut router = orch
        .start(events, None, "preview", context, None, None, 1)
        .unwrap();
    let registry = ToolRegistry::default();
    let lease = crate::device::Lease::new(link.clone());
    let (result, ()) = tokio::time::timeout(Duration::from_secs(2), async {
        tokio::join!(router.select(&history,None,&registry,"build"), async {
            let id = loop {
                let claim = lease.wait_for_request().await.unwrap();
                if let Some(id) = claim["request"].as_u64() { break id }
            };
            let request = link.poll(Some(id)).unwrap();
            assert_eq!(request["name"],husk_device::WINDOW_UPDATE);
            let digest = husk_device::output::hash(&bytes);
            link.chunk(id,0,&STANDARD.encode(&bytes)).unwrap();
            link.stage_image(id,&digest).unwrap();
            let text = "[device screenshot]\nwindow of \"Reader\", image: 2x2. Use app=\"Reader\" and snapshot_id=14 with computer.";
            link.complete(id,Ok(text.into()),Some(&digest),0,false).unwrap();
        })
    }).await.expect("a second refresh would time out");
    let chosen = result.unwrap().unwrap();
    assert_eq!(chosen.model, "small");
    assert_eq!(chosen.messages.iter().flat_map(|m| &m.images).count(), 2);
    assert!(history[3].images.is_empty());
    assert!(link.poll(None).unwrap().is_null());
    let shot = chosen
        .messages
        .iter()
        .find(|m| m.role == Role::Tool)
        .unwrap();
    let mut seen = 0;
    while let Some(event) = rx.try_recv() {
        if let UiEvent::Custom { kind, payload } = event {
            if kind == "tool.images" {
                assert_eq!(payload["call_id"], "click");
                assert_eq!(payload["images"], json!(shot.images));
                assert_eq!(payload["device_receipt"], json!(shot.content));
                seen += 1;
            }
        }
    }
    assert_eq!(seen, 1);
    let mut display = json!(history);
    slot.display_previews(display.as_array_mut().unwrap());
    assert_eq!(display[3]["images"], json!(shot.images));
    assert_eq!(display[3]["content"], json!(shot.content));
}

#[test]
fn routed_single_image_budget_cannot_send_a_delta_without_its_base() {
    let root = tempfile::tempdir().unwrap();
    let slot = crate::device::Slot::default();
    let mut rows = slot.test_observation_chain(root.path());
    let mut views = Views::default();
    views.sync(&rows).unwrap();
    slot.project_observations(&mut rows);
    assert!(!slot.needs_request_keyframe(&rows));
    let mut deployment = model("main", true, 1.);
    deployment.input = vec!["image".into()];
    deployment.input_limits = Some(husk_llm::config::InputLimits {
        images: Some(husk_llm::ImageLimits {
            max_per_request: Some(1),
            ..Default::default()
        }),
        ..Default::default()
    });
    let mut view = views
        .project(
            &rows,
            Function::Execution,
            &target("test", "main"),
            &deployment,
            &None,
            &None,
            None,
            &Default::default(),
        )
        .unwrap();
    assert_eq!(view.messages.iter().flat_map(|m| &m.images).count(), 1);
    assert!(slot.needs_request_keyframe(&view.messages));
    slot.remove_orphan_deltas(&mut view.messages);
    assert!(view.messages.iter().all(|row| row.images.is_empty()));
    assert_eq!(rows.iter().flat_map(|m| &m.images).count(), 3);
}

#[test]
fn small_projection_preserves_whole_tool_groups_and_reuses_only_matching_prefixes() {
    let mut views = Views::default();
    let m = model("main", true, 1.);
    let tgt = target("test", "main");
    let mut read = ChatMessage::assistant("");
    read.tool_calls = Some(vec![ToolCall {
        id: "c".into(),
        name: "smart_read".into(),
        arguments: "{}".into(),
    }]);
    let mut source = vec![
        ChatMessage::system("system"),
        ChatMessage::user("objective"),
        read,
        ChatMessage::tool_result("c", "original-evidence ".repeat(2000)),
        ChatMessage::assistant("decision"),
    ];
    views.sync(&source).unwrap();
    let project = |views: &Views, rows: &[ChatMessage], w, tools| {
        let mut model = m.clone();
        model.context_window = Some(w);
        views
            .project(
                rows,
                Function::Execution,
                &tgt,
                &model,
                &None,
                &tools,
                Some("workspace"),
                &Default::default(),
            )
            .unwrap()
    };
    let small = project(&views, &source, 1800, None);
    assert!(!small
        .messages
        .iter()
        .any(|m| m.tool_calls.is_some() || m.tool_call_id.is_some()));
    let big = project(&views, &source, 128000, None);
    assert!(big.messages.iter().any(|m| m
        .content
        .as_deref()
        .is_some_and(|s| s.contains("original-evidence"))));
    let mut prefix = big.prefix;
    prefix.tokens = big.input;
    views.prefixes.insert(tgt.clone(), prefix);
    assert_eq!(
        project(&views, &source, 128000, None).hit > 0,
        m.prompt_cache
            .as_ref()
            .unwrap()
            .active_lifetime(m.compat.as_ref())
            .is_some()
    );
    assert_eq!(
        project(&views, &source, 128000, Some(json!(["new"]))).hit,
        0
    );
    views.issuer = Some(tgt.clone());
    source
        .push(ChatMessage::assistant("public").with_model_reasoning("main", "private".to_string()));
    views.sync(&source).unwrap();
    let same = project(&views, &source, 128000, None);
    assert!(same
        .messages
        .iter()
        .any(|m| m.reasoning.as_deref() == Some("private")));
    let other = views
        .project(
            &source,
            Function::Execution,
            &target("other", "main"),
            &m,
            &None,
            &None,
            Some("workspace"),
            &Default::default(),
        )
        .unwrap();
    assert_eq!(other.hit, 0);
    assert!(other
        .messages
        .iter()
        .any(|m| m.content.as_deref() == Some("public") && m.reasoning.is_none()));
    source[1] = ChatMessage::user("updated");
    views.sync(&source).unwrap();
    assert_eq!(project(&views, &source, 128000, None).hit, 0);
}

#[tokio::test]
async fn routed_recall_and_search_are_request_only_and_follow_the_memory_switch() {
    let dir = tempfile::tempdir().unwrap();
    let stub = Arc::new(ScriptedProvider::new());
    let (mut actor, _channels) = spawn(dir.path(), stub.clone());
    let data = husk_store::app_data_dir().unwrap();
    std::fs::create_dir_all(&data).unwrap();
    let store =
        husk_context::memory::MemoryStore::open(&data.join("memory.db"), dir.path()).unwrap();
    let fact = "zzorchprobe alpha convention";
    store.upsert_fact(fact, 0.6).unwrap();
    actor
        .handle(UiCommand::SetMemory {
            enabled: true,
            distill: false,
        })
        .await;
    tool(
        &stub,
        "search",
        "memory_search",
        json!({"query":"zzorchprobe"}),
    );
    stub.script_text("found");
    actor
        .handle(UiCommand::Prompt {
            text: "zzorchprobe alpha".into(),
        })
        .await;
    assert!(actor
        .history()
        .iter()
        .any(|m| m.content.as_deref() == Some(husk_coding::remember::SEARCH_REFERENCE)));
    assert!(actor.history().iter().all(|m| !m
        .content
        .as_deref()
        .unwrap_or_default()
        .contains(fact)));
    actor
        .handle(UiCommand::SetMemory {
            enabled: false,
            distill: false,
        })
        .await;
    stub.script_text("done");
    run(&mut actor).await;
    let seen = stub.seen_messages.lock().unwrap();
    assert_eq!(seen.len(), 3);
    assert!(seen[0].join(" ").contains(fact));
    assert!(seen[1]
        .iter()
        .any(|s| s.contains("Search data only:") && s.contains(fact)));
    assert!(!seen[2].join(" ").contains(fact));
    for messages in seen.iter() {
        let text = messages.join(" ");
        assert_eq!(text.matches("## Current session state").count(), 1);
        assert!(!text.contains(husk_coding::remember::SEARCH_REFERENCE));
    }
}

#[test]
fn routed_budget_counts_resolved_searches_and_pins_preferences_before_optional_facts() {
    let mut views = Views::default();
    let mut call = ChatMessage::assistant("");
    call.tool_calls = Some(vec![ToolCall {
        id: "search".into(),
        name: "memory_search".into(),
        arguments: "{}".into(),
    }]);
    let history = [
        ChatMessage::system("host"),
        ChatMessage::user("task"),
        call,
        ChatMessage::tool_result("search", husk_coding::remember::SEARCH_REFERENCE),
    ];
    views.sync(&history).unwrap();
    let mut model = model("main", true, 1.);
    model.context_window = Some(1800);
    let project = |memory: &crate::live_context::RequestMemory| {
        views.project(
            &history,
            Function::Execution,
            &target("test", "main"),
            &model,
            &None,
            &None,
            Some("state"),
            memory,
        )
    };
    let row = |label: &str, text: &str| {
        ChatMessage::user_hidden(format!(
            "{}\n{label}\n{text}\n</memory-context>",
            crate::session::MEMORY_CONTEXT_OPEN
        ))
    };
    let large = "large ".repeat(3000);
    let mut memory = crate::live_context::RequestMemory::default();
    memory.rows.push(row("Optional facts", &large));
    memory.rows.push(row("Confirmed preferences", "preference"));
    let view = project(&memory).unwrap();
    assert!(view.messages.contains(&memory.rows[1]));
    assert!(!view.messages.contains(&memory.rows[0]));
    memory
        .searches
        .insert(3, ChatMessage::tool_result("search", &large));
    assert!(project(&memory).is_err());
    memory.searches.clear();
    memory.rows[1] = row("Confirmed preferences", &large);
    assert!(project(&memory).is_err());
}

#[tokio::test]
async fn batch_queries_preserve_siblings_and_reject_unsafe_shell_arguments() {
    let dir = tempfile::tempdir().unwrap();
    assert!(std::process::Command::new("git")
        .args(["init", "-q"])
        .current_dir(dir.path())
        .status()
        .unwrap()
        .success());
    assert!(std::process::Command::new("git")
        .args([
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.invalid",
            "-c",
            "core.hooksPath=/dev/null",
            "commit",
            "--no-gpg-sign",
            "--allow-empty",
            "-qm",
            "batch-query-fixture",
        ])
        .current_dir(dir.path())
        .status()
        .unwrap()
        .success());
    let stub = Arc::new(ScriptedProvider::new());
    let (mut actor, _channels) = spawn(dir.path(), stub.clone());
    tool(
        &stub,
        "queries",
        "batch_execute",
        json!({"calls":[
            {"tool":"bash","args":{"command":"pwd"}},
            {"tool":"bash","args":{"command":"git status; touch unexpected.txt"}},
            {"tool":"bash","args":{"command":"pwd","persistent":true}},
            {"tool":"list_dir","args":{"path":"."}},
            {"tool":"bash","args":{"command":"git diff --output=unexpected.txt"}},
            {"args":{"command":"pwd"}},
            {"tool":"bash","args":{"command":"git status -sb"}},
            {"tool":"bash","args":{"command":"git diff --stat"}},
            {"tool":"bash","args":{"command":"git log -8 --oneline"}},
            {"tool":"bash","args":{"command":"git log --oneline -12"}},
            {"tool":"bash","args":{"command":"git log -8 --output=unexpected.txt"}},
            {"tool":"bash","args":{"command":"git diff --stat HEAD"}},
            {"tool":"bash","args":{"command":"git diff --stat -- 'read me.md'"}},
            {"tool":"bash","args":{"command":"echo 'git reset --hard'"}},
            {"tool":"bash","args":{"command":"echo 'left | right'"}},
            {"tool":"bash","args":{"command":"git log --author 'Test' --since=2000-01-01 --max-count=8 --oneline"}}
        ]}),
    );
    stub.script_text("done");
    run(&mut actor).await;
    let history = actor.history();
    let result = history
        .iter()
        .find(|m| m.tool_call_id.as_deref() == Some("queries"))
        .unwrap()
        .content
        .as_deref()
        .unwrap();
    for expected in [
        "[0] bash (ok",
        "[1] bash (rejected",
        "[2] bash (rejected",
        "[3] list_dir (ok",
        "[4] bash (rejected",
        "[5] (unnamed) (rejected",
        "[6] bash (ok",
        "[7] bash (ok",
        "[8] bash (ok",
        "[9] bash (ok",
        "[10] bash (rejected",
        "[11] bash (ok",
        "[12] bash (ok",
        "[13] bash (ok",
        "[14] bash (ok",
        "[15] bash (ok",
        "left | right",
        "batch-query-fixture",
    ] {
        assert!(result.contains(expected), "{result}");
    }
    assert!(!dir.path().join("unexpected.txt").exists());
}

#[test]
fn manual_and_orch_retain_the_same_mandatory_evidence() {
    use crate::live_context::{confirmed_preference, require_supported_input, RequestMemory};
    let mut call = ChatMessage::assistant("");
    call.tool_calls = Some(
        ["a", "b"]
            .map(|id| ToolCall {
                id: id.into(),
                name: "smart_read".into(),
                arguments: "{}".into(),
            })
            .to_vec(),
    );
    let task = ChatMessage::user("current task").with_images(vec![husk_llm::types::ImageRef {
        path: "image.png".into(),
        media_type: "image/png".into(),
    }]);
    let steer = ChatMessage::user_steer("keep both results");
    let mut memory = RequestMemory::default();
    memory.rows.push(ChatMessage::user_hidden(format!(
        "{}\nConfirmed preferences\nanswer in Chinese\n</memory-context>",
        crate::session::MEMORY_CONTEXT_OPEN
    )));
    let mut model = model("main", true, 1.);
    model.context_window = Some(8192);
    let history = vec![
        ChatMessage::system("host"),
        ChatMessage::user("old"),
        ChatMessage::assistant("discard ".repeat(20000)),
        task.clone(),
        steer.clone(),
        call,
        ChatMessage::tool_result("a", "left"),
        ChatMessage::tool_result("b", "right"),
    ];
    let mut views = Views::default();
    views.sync(&history).unwrap();
    for supports in [false, true] {
        model.input = if supports {
            vec!["image".into()]
        } else {
            vec![]
        };
        let routed = views.project(
            &history,
            Function::Execution,
            &target("test", "main"),
            &model,
            &None,
            &None,
            None,
            &memory,
        );
        let mut manual = history.clone();
        RequestMemory::insert_rows(&mut manual, memory.rows.clone());
        let budget = agent_kernel::compaction::message_budget(8192, None, None);
        let result = require_supported_input(&manual, supports).and_then(|_| {
            agent_kernel::compaction::fit_request(
                &mut manual,
                budget,
                supports,
                confirmed_preference,
            )
        });
        assert_eq!(result.is_ok(), supports);
        assert_eq!(routed.is_ok(), supports);
        if let Ok(routed) = routed {
            for view in [&manual, &routed.messages] {
                assert!(
                    view.contains(&task) && view.contains(&steer) && view.contains(&memory.rows[0])
                );
                assert_eq!(
                    view.iter()
                        .filter_map(|m| m.tool_call_id.as_deref())
                        .collect::<Vec<_>>(),
                    ["a", "b"]
                );
                assert!(view
                    .iter()
                    .any(|m| m.tool_calls.as_ref().is_some_and(|c| c.len() == 2)));
                assert!(!view.contains(&history[2]));
            }
        }
    }
}
