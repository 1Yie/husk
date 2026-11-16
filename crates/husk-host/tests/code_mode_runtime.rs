#![cfg(target_os = "macos")]

use std::{
    path::PathBuf,
    sync::{atomic::AtomicBool, Arc},
    time::Duration,
};

use agent_capabilities::{LinkedRoots, SandboxCtx, WorkspaceCtx};
use agent_kernel::{
    code_mode::EngineStrategy,
    engine::{Engine, EngineIo},
    hooks::HookChain,
    permissions::PermissionGate,
    tools::registry::{ToolClass, ToolContext, ToolCtx, ToolRegistry, ToolResult, ToolSpec},
};
use agent_llm::{ChatMessage, StreamChunk};
use agent_sandbox::{
    snapshot::{SnapshotBudget, SnapshotPreference},
    spawn::{ExecutionKind, IsolatedSpawn, MemoryEnforcement},
};
use agent_store::{ExecutionLimits, ExecutionScope, ExecutionStatus, SessionMeta, SessionStore};
use agent_testkit::ScriptedProvider;
use husk_host::code_mode::{HostCodeModeConfig, HostCodeModeHandler, UserPublicationDecision};
use serde_json::{json, Value};

fn config(storage_root: PathBuf) -> HostCodeModeConfig {
    HostCodeModeConfig {
        worker: IsolatedSpawn {
            executable: std::env::var_os("HUSK_TEST_CODE_MODE_WORKER")
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from(env!("CARGO_BIN_EXE_husk-code-mode-worker"))),
            linux_launcher: None,
            linux_cgroup_parent: None,
            args: Vec::new(),
            root: None,
            kind: ExecutionKind::Worker,
            read_only: vec!["/usr/lib".into(), "/System/Library".into()],
            deny_read: Vec::new(),
            deny_write: Vec::new(),
            env: Vec::new(),
            max_memory_bytes: 256 * 1024 * 1024,
            max_processes: 1,
            memory_enforcement: MemoryEnforcement::MonitoredRss,
            tool_policy: None,
        },
        storage_root,
        snapshot_budget: SnapshotBudget {
            max_bytes: 1024 * 1024,
            max_entries: 128,
            max_depth: 16,
        },
        snapshot_preference: SnapshotPreference::PrivateCopy,
        limits: agent_code_mode::CodeModeLimits {
            max_tool_calls: 8,
            max_pending: 8,
            ..Default::default()
        },
        audit_limits: ExecutionLimits::default(),
        drain_timeout: Duration::from_secs(2),
    }
}

struct Harness {
    _temp: tempfile::TempDir,
    root: PathBuf,
    store: Arc<SessionStore>,
    ctx: Arc<ToolCtx>,
    host: Arc<HostCodeModeHandler>,
    provider: Arc<ScriptedProvider>,
    engine: Engine,
    io: EngineIo,
    events: agent_kernel::channels::UiReceiver,
    history: Vec<ChatMessage>,
    child_results: Vec<Value>,
    grants: Arc<LinkedRoots>,
}

impl Harness {
    fn restart_handler(&mut self) {
        let host = Arc::new(
            HostCodeModeHandler::new(
                config(self.root.parent().unwrap().join("private")),
                self.store.clone(),
                1,
                &self.ctx,
                HookChain::new(),
                None,
            )
            .unwrap(),
        );
        self.engine.set_code_mode_handler(host.clone());
        self.host = host;
    }

    fn new() -> Self {
        Self::with_child(None)
    }

    fn with_child(child_provider: Option<Arc<ScriptedProvider>>) -> Self {
        use std::os::unix::fs::PermissionsExt;
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().canonicalize().unwrap();
        let root = base.join("workspace");
        let storage = base.join("private");
        std::fs::create_dir(&root).unwrap();
        std::fs::create_dir(&storage).unwrap();
        std::fs::set_permissions(&storage, std::fs::Permissions::from_mode(0o700)).unwrap();
        std::fs::write(root.join("file"), "original").unwrap();
        let store = Arc::new(SessionStore::open_at(&root, &base.join("store")).unwrap());
        store
            .upsert_meta(SessionMeta {
                id: 1,
                ..Default::default()
            })
            .unwrap();
        let (ui_tx, events) = agent_kernel::channels::UiSink::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let mut ctx = ToolCtx::new()
            .with_workspace(&root)
            .with_cancel(cancel.clone());
        ctx.install_sandbox(Arc::new(agent_sandbox::MacSandboxExec));
        let grants = Arc::new(LinkedRoots::default());
        ctx.install_linked_roots(grants.clone());
        agent_tools_shell::services::install_registry(&mut ctx);
        ctx.install_ui(ui_tx.clone());
        let mut registry = ToolRegistry::new();
        registry.register(ToolSpec {
            name: "write_private",
            schema: json!({"description":"Write the test file","parameters":{"type":"object",
                "properties":{"text":{"type":"string"},"path":{"type":"string"}},"required":["text"],"additionalProperties":false}}),
            readonly: false, class: ToolClass::WorkspaceMutation, network: false, staged: false,
            review: None, cancel_aware: false,
            exec: Arc::new(|args, ctx| Box::pin(async move {
                let io = ctx.workspace_io()?;
                io.stage_write(std::path::Path::new(args["path"].as_str().unwrap_or("file")))?
                    .apply(Some(args["text"].as_str().unwrap().as_bytes()), true)?;
                Ok(ToolResult::text("RAW_CAPABILITY_OUTPUT"))
            })),
        });
        registry.register(ToolSpec {
            name: "read_private",
            schema: json!({"description":"Read the test private file","parameters":{"type":"object",
                "properties":{},"additionalProperties":false}}),
            readonly: true,
            class: ToolClass::Observation,
            network: false,
            staged: false,
            review: None,
            cancel_aware: false,
            exec: Arc::new(|_, ctx| {
                Box::pin(async move {
                    assert_eq!(
                        std::fs::read_to_string(ctx.root()?.join("file")).unwrap(),
                        "original"
                    );
                    let text = ctx
                        .workspace_io()?
                        .read_to_string(std::path::Path::new("file"))?;
                    Ok(ToolResult::text(text))
                })
            }),
        });
        registry.register(ToolSpec {
            name: "prepare_partial",
            schema: json!({"parameters":{"type":"object","properties":{},"additionalProperties":false}}),
            readonly: false, class: ToolClass::WorkspaceMutation, network: false, staged: false,
            review: None, cancel_aware: false,
            exec: Arc::new(|_, ctx| Box::pin(async move {
                let lease = ctx.workspace_lease().unwrap();
                let private = lease.working_root(lease.roots().next().unwrap()).unwrap();
                std::fs::set_permissions(private.join("nested"),
                    std::fs::Permissions::from_mode(0o755)).unwrap();
                for (path, bytes) in [("a", b"published-a".as_slice()), ("nested/b", b"unpublished-b".as_slice())] {
                    ctx.workspace_io()?.stage_write(std::path::Path::new(path))?.apply(Some(bytes), true)?;
                }
                Ok(ToolResult::text("prepared"))
            })),
        });
        registry.register(agent_tools_shell::bash::spec::<ToolCtx>());
        registry.register(agent_tools_shell::services::spec::<ToolCtx>());
        if let Some(child_provider) = child_provider {
            use agent_kernel::tools::delegate::{ChildRoute, SubagentSpawner};
            ctx.install_subagent(
                SubagentSpawner::new(
                    Arc::new(std::sync::RwLock::new(ChildRoute {
                        provider: child_provider,
                        model: "child".into(),
                        temperature: 0.0,
                        context_window: 100_000,
                        thinking_level: None,
                        thinking_level_map: None,
                        model_params: Default::default(),
                        model_input: vec![],
                        models: Default::default(),
                    })),
                    Arc::new(registry.clone()),
                    Arc::new(registry.filtered(|s| s.readonly)),
                )
                .with_scoped_services(Arc::new(husk_host::code_mode::scoped_child_services))
                .with_parent_gate(Arc::new(std::sync::RwLock::new(
                    PermissionGate::from_mode_str("bypassPermissions"),
                ))),
            );
            registry.register(agent_kernel::tools::delegate::spec());
        }
        let ctx = Arc::new(ctx);
        let host = Arc::new(
            HostCodeModeHandler::new(
                config(storage),
                store.clone(),
                1,
                &ctx,
                HookChain::new(),
                None,
            )
            .unwrap(),
        );
        let provider = Arc::new(ScriptedProvider::new());
        let mut engine = Engine::new(
            provider.clone(),
            Arc::new(registry),
            ctx.clone(),
            "test",
            0.0,
        );
        assert_eq!(engine.strategy(), EngineStrategy::ReAct);
        engine.set_code_mode_handler(host.clone());
        engine.set_strategy(EngineStrategy::CodeMode);
        engine.set_permissions(PermissionGate::from_mode_str("bypassPermissions"));
        Self {
            _temp: temp,
            root,
            store,
            ctx,
            host,
            provider,
            engine,
            io: EngineIo {
                ui_tx,
                steer_rx: tokio::sync::mpsc::channel(4).1,
                notice_rx: tokio::sync::mpsc::channel(4).1,
                cancel,
            },
            events,
            history: Vec::new(),
            child_results: Vec::new(),
            grants,
        }
    }

    fn script(&self, code: &str, params: Value) {
        self.provider.push_script(vec![
            StreamChunk::ToolCallDelta {
                slot: 0,
                id: Some(format!("control-{}", self.history.len())),
                name: Some("code_mode".into()),
                args_delta: json!({"code":code,"params":params}).to_string(),
            },
            StreamChunk::Done {
                prompt_tokens: None,
                completion_tokens: None,
                cached_tokens: None,
            },
        ]);
        self.provider.script_text("finished");
    }

    async fn run(&mut self, code: &str, params: Value) -> Value {
        self.script(code, params);
        tokio::time::timeout(
            Duration::from_secs(15),
            self.engine
                .run_turn(&mut self.io, &mut self.history, "run".into()),
        )
        .await
        .unwrap()
        .unwrap();
        let mut result = None;
        while let Some(event) = self.events.try_recv() {
            if let agent_ipc::UiEvent::ToolCallFinished {
                name,
                content,
                child_id,
                ..
            } = event
            {
                if name == "code_mode" {
                    let value = serde_json::from_str(&content).unwrap_or_else(|error| {
                        panic!("Code Mode result ({child_id:?}): {content}; {error}")
                    });
                    if child_id.is_some() {
                        self.child_results.push(value);
                    } else {
                        result = Some(value);
                    }
                }
            }
        }
        result.expect("outer Code Mode result")
    }
}

fn child_program(code: &str) -> Arc<ScriptedProvider> {
    let provider = Arc::new(ScriptedProvider::new());
    provider.push_script(vec![
        StreamChunk::ToolCallDelta {
            slot: 0,
            id: Some("child-control".into()),
            name: Some("code_mode".into()),
            args_delta: json!({"code":code,"params":null}).to_string(),
        },
        StreamChunk::Done {
            prompt_tokens: None,
            completion_tokens: None,
            cached_tokens: None,
        },
    ]);
    provider.script_text("child finished");
    provider
}

#[tokio::test]
async fn delegated_code_mode_borrows_private_bytes_and_parent_publishes() {
    let child = child_program(
        "const before = await tools.call('read_private', {}); \
         if (before !== 'parent private') throw Error('child missed parent bytes'); \
         await tools.call('write_private', {text:'child private'}); return before;",
    );
    let mut h = Harness::with_child(Some(child));
    let result = h
        .run(
            "await tools.call('write_private', {text:'parent private'}); \
         await tools.call('delegate', {task:'update the private file'}); \
         const after = await tools.call('read_private', {}); \
         if (after !== 'child private') throw Error('parent missed child bytes'); return after;",
            Value::Null,
        )
        .await;
    assert_eq!(result["invocation"], "completed", "{result}");
    assert_eq!(result["view"]["publication"], "published", "{result}");
    assert_eq!(
        std::fs::read_to_string(h.root.join("file")).unwrap(),
        "child private"
    );
    assert_eq!(h.child_results.len(), 1, "{:?}", h.child_results);
    let child_id = h.child_results[0]["execution_id"].as_str().unwrap();
    assert_ne!(child_id, result["execution_id"].as_str().unwrap());
    assert_eq!(
        h.store
            .execution_info(ExecutionScope {
                session_id: 1,
                execution_id: child_id,
                agent_id: h.child_results[0]["agent_id"].as_str().unwrap(),
            })
            .unwrap()
            .status,
        ExecutionStatus::Completed
    );
    let status = h.host.status(&h.ctx).await.unwrap();
    assert_eq!(status["drain_pending"], false, "{status}");
    assert_eq!(status["view"]["publication"], "none", "{status}");
}

#[tokio::test]
async fn child_failure_survives_parent_success_until_host_user_decision() {
    for decision in [
        UserPublicationDecision::Publish,
        UserPublicationDecision::Discard,
    ] {
        let child = child_program(
            "await tools.call('write_private', {text:'failed child bytes'}); throw Error('child failed');",
        );
        let mut h = Harness::with_child(Some(child));
        let result = h
            .run(
                "await tools.call('write_private', {text:'parent private'}); \
             try { await tools.call('delegate', {task:'update the private file'}); } catch (_) {} \
             return 'parent succeeded';",
                Value::Null,
            )
            .await;
        assert_eq!(result["invocation"], "completed", "{result}");
        assert_eq!(
            result["view"]["publication"], "awaiting_user_decision",
            "{result}"
        );
        let status = h.host.status(&h.ctx).await.unwrap();
        assert_eq!(status["requires_user_decision"], true, "{status}");
        assert_eq!(
            std::fs::read_to_string(h.root.join("file")).unwrap(),
            "original"
        );
        let resolved = h
            .host
            .resolve(
                &h.ctx,
                status["view_id"].as_str().unwrap(),
                status["revision"].as_u64().unwrap(),
                decision,
            )
            .await
            .unwrap();
        assert_eq!(
            resolved["publication"],
            match decision {
                UserPublicationDecision::Publish => "published",
                UserPublicationDecision::Discard => "discarded",
            },
            "{resolved}"
        );
        assert_eq!(
            std::fs::read_to_string(h.root.join("file")).unwrap(),
            match decision {
                UserPublicationDecision::Publish => "failed child bytes",
                UserPublicationDecision::Discard => "original",
            }
        );
    }
}

#[tokio::test]
async fn healthy_service_blocks_publication_until_explicit_stop_via_gateway() {
    let mut h = Harness::new();
    let result = h.run(
        "return await tools.call('bash', {command:'printf healthy > file; while :; do :; done',persistent:true});",
        Value::Null,
    ).await;
    assert_eq!(result["invocation"], "completed", "{result}");
    assert_eq!(result["view"]["publication"], "pending", "{result}");
    let status = h.host.status(&h.ctx).await.unwrap();
    let stop = &status["view"]["stop_operations"][0];
    assert_eq!(stop["tool"], "service", "{status}");
    assert_eq!(
        std::fs::read_to_string(h.root.join("file")).unwrap(),
        "original"
    );
    let slot = h
        .ctx
        .service::<agent_tools_shell::services::ServiceRegistrySlot>()
        .unwrap();
    assert!(slot.0.services().await.iter().any(|service| service.active));
    let result = h
        .run(
            "return await tools.call('service', params);",
            stop["args"].clone(),
        )
        .await;
    assert_eq!(result["invocation"], "completed", "{result}");
    assert_eq!(result["view"]["publication"], "published", "{result}");
    assert_eq!(
        std::fs::read_to_string(h.root.join("file")).unwrap(),
        "healthy"
    );
    assert!(!slot.0.services().await.iter().any(|service| service.active));
}

#[tokio::test]
async fn parent_cancel_drains_delegated_worker_and_keeps_both_terminal_audits() {
    let child = child_program(
        "await tools.call('write_private', {text:'cancelled child bytes'}); \
         await tools.call('bash', {command:'sleep 30'});",
    );
    let mut h = Harness::with_child(Some(child));
    h.script(
        "await tools.call('delegate', {task:'run a cancellable child'});",
        Value::Null,
    );
    let cancel = h.io.cancel.clone();
    let respond = async {
        loop {
            if let Some(agent_ipc::UiEvent::ToolCallStarted {
                name,
                child_id: Some(_),
                ..
            }) = h.events.recv().await
            {
                if name == "bash" {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                    cancel.store(true, std::sync::atomic::Ordering::Release);
                    return;
                }
            }
        }
    };
    let run = h.engine.run_turn(&mut h.io, &mut h.history, "run".into());
    let (outcome, ()) = tokio::time::timeout(Duration::from_secs(15), async {
        tokio::join!(run, respond)
    })
    .await
    .unwrap();
    assert!(outcome.is_err());
    let mut results = Vec::new();
    while let Some(event) = h.events.try_recv() {
        if let agent_ipc::UiEvent::ToolCallFinished {
            name,
            content,
            child_id,
            ..
        } = event
        {
            if name == "code_mode" {
                results.push((child_id, serde_json::from_str::<Value>(&content).unwrap()));
            }
        }
    }
    assert_eq!(results.len(), 2, "{results:?}");
    for (child_id, result) in &results {
        let agent_id = result["agent_id"].as_str().unwrap_or("main");
        let scope = ExecutionScope {
            session_id: 1,
            agent_id,
            execution_id: result["execution_id"].as_str().unwrap(),
        };
        assert_eq!(
            h.store.execution_info(scope).unwrap().status,
            ExecutionStatus::Cancelled,
            "{child_id:?}: {result}"
        );
        let audit = serde_json::to_string(
            &h.store
                .execution_events(scope, 0, 64, 256 * 1024)
                .unwrap()
                .events,
        )
        .unwrap();
        assert!(
            audit.contains("finish") || audit.contains("Cancelled"),
            "{audit}"
        );
        if child_id.is_some() {
            for phase in ["begin", "pre_effect", "invocation_finished"] {
                assert!(audit.contains(phase), "{phase}: {audit}");
            }
            assert!(
                audit.contains("write_private") && audit.contains("bash"),
                "{audit}"
            );
        } else {
            assert!(!audit.contains("write_private"), "{audit}");
        }
    }
    let status = h.host.status(&h.ctx).await.unwrap();
    assert_eq!(status["drain_pending"], false, "{status}");
    assert_eq!(status["requires_user_decision"], true, "{status}");
    assert_eq!(
        std::fs::read_to_string(h.root.join("file")).unwrap(),
        "original"
    );
    let resolved = h
        .host
        .resolve(
            &h.ctx,
            status["view_id"].as_str().unwrap(),
            status["revision"].as_u64().unwrap(),
            UserPublicationDecision::Discard,
        )
        .await
        .unwrap();
    assert_eq!(resolved["publication"], "discarded", "{resolved}");
    let closed = h.host.status(&h.ctx).await.unwrap();
    assert_eq!(closed["view"]["publication"], "none", "{closed}");
    assert!(closed["view_id"].is_null(), "{closed}");
    assert_eq!(closed["requires_user_decision"], false, "{closed}");
    assert!(!h.host.has_unresolved_view(), "{closed}");
    assert_eq!(
        std::fs::read_to_string(h.root.join("file")).unwrap(),
        "original"
    );
}

#[tokio::test]
async fn parent_cancel_at_real_gateway_approval_drains_worker_and_audits_terminal() {
    let mut h = Harness::new();
    h.engine
        .set_permissions(PermissionGate::from_mode_str("default"));
    h.script(
        "await tools.call('write_private', {text:'cancelled'});",
        Value::Null,
    );
    let cancel = h.io.cancel.clone();
    let respond = async {
        loop {
            if let Some(agent_ipc::UiEvent::ApprovalRequested { .. }) = h.events.recv().await {
                cancel.store(true, std::sync::atomic::Ordering::Release);
                return;
            }
        }
    };
    let run = h.engine.run_turn(&mut h.io, &mut h.history, "run".into());
    let (outcome, ()) = tokio::time::timeout(Duration::from_secs(15), async {
        tokio::join!(run, respond)
    })
    .await
    .unwrap();
    assert!(outcome.is_err());
    let mut result = None;
    while let Some(event) = h.events.try_recv() {
        if let agent_ipc::UiEvent::ToolCallFinished { name, content, .. } = event {
            if name == "code_mode" {
                result = Some(serde_json::from_str::<Value>(&content).unwrap());
            }
        }
    }
    let result = result.unwrap();
    assert_eq!(result["invocation"], "failed", "{result}");
    assert_eq!(result["error_kind"], "cancelled", "{result}");
    assert_eq!(
        result["controller_stop"], "Some(ParentCancelled)",
        "{result}"
    );
    let scope = ExecutionScope {
        session_id: 1,
        agent_id: "main",
        execution_id: result["execution_id"].as_str().unwrap(),
    };
    assert_eq!(
        h.store.execution_info(scope).unwrap().status,
        ExecutionStatus::Cancelled
    );
    let audit = serde_json::to_string(
        &h.store
            .execution_events(scope, 0, 64, 256 * 1024)
            .unwrap()
            .events,
    )
    .unwrap();
    assert!(audit.contains("begin"), "{audit}");
    assert!(!audit.contains("pre_effect"), "{audit}");
    let status = h.host.status(&h.ctx).await.unwrap();
    assert_eq!(status["drain_pending"], false, "{status}");
    assert_eq!(status["requires_user_decision"], true, "{status}");
    assert_eq!(
        std::fs::read_to_string(h.root.join("file")).unwrap(),
        "original"
    );
    h.host
        .resolve(
            &h.ctx,
            status["view_id"].as_str().unwrap(),
            status["revision"].as_u64().unwrap(),
            UserPublicationDecision::Discard,
        )
        .await
        .unwrap();
}

#[tokio::test]
async fn real_engine_worker_gateway_publishes_and_audits_without_raw_history() {
    let mut h = Harness::new();
    let result = h.run(
        "if (typeof process.run !== 'function' || typeof require !== 'undefined' || typeof fetch !== 'undefined') throw Error('ambient authority'); await tools.call('write_private', {text:params.text}); return params;",
        json!({"text":"private-success","quote":"\"; throw Error('injected'); //"}),
    ).await;
    assert_eq!(result["invocation"], "completed", "{result}");
    assert_eq!(result["attempted_calls"], 1);
    assert_eq!(result["view"]["publication"], "published", "{result}");
    assert_eq!(
        std::fs::read_to_string(h.root.join("file")).unwrap(),
        "private-success"
    );
    let execution_id = result["execution_id"].as_str().unwrap();
    let scope = ExecutionScope {
        session_id: 1,
        agent_id: "main",
        execution_id,
    };
    assert_eq!(
        h.store.execution_info(scope).unwrap().status,
        ExecutionStatus::Completed
    );
    let page = h.store.execution_events(scope, 0, 64, 256 * 1024).unwrap();
    assert!(serde_json::to_string(&page.events)
        .unwrap()
        .contains("pre_effect"));
    let history = serde_json::to_string(&h.history).unwrap();
    assert!(!history.contains("RAW_CAPABILITY_OUTPUT"));
    assert!(result["result"]
        .as_str()
        .unwrap()
        .contains("private-success"));
}

#[tokio::test]
async fn native_files_and_process_use_private_view_without_basic_tool_registration() {
    let mut h = Harness::new();
    let result = h.run(
        "await fs.writeText('file', 'native-private'); const text=await fs.readText('file'); const names=await fs.readDir('.'); const run=await process.run({program:'/bin/cat',args:['file']}); if(text!=='native-private'||!names.includes('file')||run.stdout!==text||run.exitCode!==0) throw Error(JSON.stringify({text,names,run})); return 'native ok';",
        Value::Null,
    ).await;
    assert_eq!(result["invocation"], "completed", "{result}");
    assert_eq!(result["attempted_calls"], 4);
    assert_eq!(
        std::fs::read_to_string(h.root.join("file")).unwrap(),
        "native-private"
    );
    let scope = ExecutionScope {
        session_id: 1,
        agent_id: "main",
        execution_id: result["execution_id"].as_str().unwrap(),
    };
    let page = h.store.execution_events(scope, 0, 128, 256 * 1024).unwrap();
    let audit = serde_json::to_string(&page.events).unwrap();
    for operation in ["fs.writeText", "fs.readText", "fs.readDir", "process.run"] {
        assert!(audit.contains(operation), "{audit}");
    }
    assert!(
        audit.contains("\"state\":\"completed\"") || audit.contains("\"state\": \"completed\""),
        "{audit}"
    );
    let ui = &result["ui"];
    assert_eq!(ui["identity"]["execution_id"], result["execution_id"]);
    assert_eq!(ui["identity"]["session_id"], "1");
    assert!(ui["identity"]["trace_id"].is_null(), "{ui}");
    assert_eq!(ui["phase"], "finished");
    assert_eq!(ui["ok"], true);
    let response_id = ui["display"]["response"]["output_id"]
        .as_str()
        .expect("response artifact");
    assert!(!ui.to_string().contains("native-private"), "{ui}");
    let response = h
        .store
        .execution_output(scope, response_id, 0, 256 * 1024)
        .unwrap();
    let response_body = String::from_utf8(response.bytes).unwrap();
    assert!(response_body.contains("native ok"), "{response_body}");
    let foreign = ExecutionScope {
        session_id: 1,
        agent_id: "other",
        execution_id: result["execution_id"].as_str().unwrap(),
    };
    assert!(h.store.execution_info(foreign).is_err());
    assert!(h.store.execution_events(foreign, 0, 16, 4096).is_err());
    assert!(h
        .store
        .execution_output(foreign, response_id, 0, 4096)
        .is_err());
}

#[tokio::test]
async fn native_failure_keeps_private_bytes_and_nonzero_exit_is_data() {
    let mut h = Harness::new();
    let result = h.run(
        "await fs.writeText('file','unpublished'); const r=await process.run({program:'/usr/bin/false'}); if(r.exitCode!==1) throw Error('wrong exit'); throw Error('keep private');",
        Value::Null,
    ).await;
    assert_eq!(result["invocation"], "failed", "{result}");
    assert_eq!(
        std::fs::read_to_string(h.root.join("file")).unwrap(),
        "original"
    );
    assert!(
        h.host.status(&h.ctx).await.unwrap()["requires_user_decision"]
            .as_bool()
            .unwrap()
    );
    assert_eq!(result["ui"]["ok"], false, "{result}");
    assert!(result["ui"]["display"]["error"].is_object(), "{result}");
    assert!(
        result["ui"]["display"]["response"]["output_id"].is_string(),
        "{result}"
    );
}

#[tokio::test]
async fn failure_retains_shared_private_view_until_explicit_host_decision() {
    let mut h = Harness::new();
    let failed = h
        .run(
            "await tools.call('write_private', {text:'retained'}); throw Error('guest failure');",
            Value::Null,
        )
        .await;
    assert_eq!(failed["invocation"], "failed", "{failed}");
    assert_eq!(failed["attempted_calls"], 1);
    assert_eq!(
        std::fs::read_to_string(h.root.join("file")).unwrap(),
        "original"
    );
    let next = h.run("return 42;", Value::Null).await;
    assert_eq!(next["invocation"], "completed", "{next}");
    assert_eq!(
        next["view"]["publication"], "awaiting_user_decision",
        "{next}"
    );
    assert_eq!(
        std::fs::read_to_string(h.root.join("file")).unwrap(),
        "original"
    );
    let status = h.host.status(&h.ctx).await.unwrap();
    assert_eq!(status["view"]["publication"], "pending");
    assert_eq!(status["requires_user_decision"], true);
    for (view_id, revision) in [
        ("wrong-view", status["revision"].as_u64().unwrap()),
        (
            status["view_id"].as_str().unwrap(),
            status["revision"].as_u64().unwrap() + 1,
        ),
    ] {
        assert!(h
            .host
            .resolve(&h.ctx, view_id, revision, UserPublicationDecision::Publish)
            .await
            .is_err());
        assert_eq!(
            std::fs::read_to_string(h.root.join("file")).unwrap(),
            "original"
        );
    }
    let resolved = h
        .host
        .resolve(
            &h.ctx,
            status["view_id"].as_str().unwrap(),
            status["revision"].as_u64().unwrap(),
            UserPublicationDecision::Publish,
        )
        .await
        .unwrap();
    assert_eq!(resolved["publication"], "published", "{resolved}");
    assert_eq!(
        std::fs::read_to_string(h.root.join("file")).unwrap(),
        "retained"
    );
}

#[tokio::test]
async fn sealed_conflict_can_be_retried_and_decisions_survive_handler_restart() {
    for decision in [
        UserPublicationDecision::Publish,
        UserPublicationDecision::Discard,
    ] {
        let mut h = Harness::new();
        let failed = h
            .run(
                "await tools.call('write_private', {text:'retained'}); throw Error('retain');",
                Value::Null,
            )
            .await;
        assert_eq!(failed["invocation"], "failed", "{failed}");
        h.restart_handler();
        let status = h.host.status(&h.ctx).await.unwrap();
        assert_eq!(status["requires_user_decision"], true, "{status}");
        std::fs::write(h.root.join("file"), "host-change").unwrap();
        let conflict = h
            .host
            .resolve(
                &h.ctx,
                status["view_id"].as_str().unwrap(),
                status["revision"].as_u64().unwrap(),
                UserPublicationDecision::Publish,
            )
            .await
            .unwrap();
        assert_eq!(
            conflict["conflicts"].as_array().unwrap().len(),
            1,
            "{conflict}"
        );
        assert_eq!(conflict["conflicts"][0]["change"]["path"], "file");
        let status = h.host.status(&h.ctx).await.unwrap();
        assert_eq!(status["publication_report"], conflict);
        std::fs::write(h.root.join("file"), "original").unwrap();
        let result = h
            .host
            .resolve(
                &h.ctx,
                status["view_id"].as_str().unwrap(),
                status["revision"].as_u64().unwrap(),
                decision,
            )
            .await
            .unwrap();
        assert_eq!(
            result["publication"],
            match decision {
                UserPublicationDecision::Publish => "published",
                UserPublicationDecision::Discard => "discarded",
            },
            "{result}"
        );
        assert_eq!(
            h.store.execution_view_control(1).unwrap().unwrap().phase,
            agent_store::ExecutionViewPhase::Closed
        );
        h.restart_handler();
        let next = h.run("return 42;", Value::Null).await;
        assert_eq!(next["invocation"], "completed", "{next}");
        assert_eq!(next["view"]["publication"], "published", "{next}");
        h.restart_handler();
        assert!(!h.host.has_unresolved_view());
    }
}

#[tokio::test]
async fn partial_publication_report_survives_restart_and_keeps_recovery_material() {
    use std::os::unix::fs::PermissionsExt;
    let mut h = Harness::new();
    std::fs::write(h.root.join("a"), "original-a").unwrap();
    std::fs::create_dir(h.root.join("nested")).unwrap();
    std::fs::write(h.root.join("nested/b"), "original-b").unwrap();
    std::fs::set_permissions(
        h.root.join("nested"),
        std::fs::Permissions::from_mode(0o555),
    )
    .unwrap();
    let result = h
        .run(
            "return await tools.call('prepare_partial',{});",
            Value::Null,
        )
        .await;
    let report = &result["view"];
    assert_eq!(report["publication"], "recovery_required", "{result}");
    assert_eq!(report["applied"].as_array().unwrap().len(), 1, "{result}");
    assert!(
        !report["conflicts"].as_array().unwrap().is_empty(),
        "{result}"
    );
    let recovery = report["recovery_required"][0]["directory"]
        .as_str()
        .unwrap();
    let backup = PathBuf::from(recovery).join("original");
    assert_eq!(std::fs::read_to_string(&backup).unwrap(), "original-a");
    assert_eq!(
        std::fs::read_to_string(h.root.join("a")).unwrap(),
        "published-a"
    );
    assert_eq!(
        std::fs::read_to_string(h.root.join("nested/b")).unwrap(),
        "original-b"
    );
    h.restart_handler();
    let status = h.host.status(&h.ctx).await.unwrap();
    assert_eq!(status["publication_report"], *report, "{status}");
    assert_eq!(status["control"]["phase"], "recovery_required", "{status}");
    assert_eq!(
        status["view"]["publication"], "recovery_required",
        "{status}"
    );
    assert!(h
        .host
        .resolve(
            &h.ctx,
            status["view_id"].as_str().unwrap(),
            status["revision"].as_u64().unwrap(),
            UserPublicationDecision::Discard
        )
        .await
        .is_err());
    assert!(backup.exists());
    std::fs::set_permissions(
        h.root.join("nested"),
        std::fs::Permissions::from_mode(0o755),
    )
    .unwrap();
}

#[tokio::test]
async fn linked_admission_failure_preserves_live_service_and_existing_private_bytes() {
    use agent_capabilities::{LinkedRoot, RootAccess};
    let mut h = Harness::new();
    let result = h.run(
        "await tools.call('write_private',{text:'kept'}); return await tools.call('bash',{command:'while :; do :; done',persistent:true});",
        Value::Null,
    ).await;
    assert_eq!(result["invocation"], "completed", "{result}");
    let before = h.host.status(&h.ctx).await.unwrap();
    let linked = h.root.parent().unwrap().join("oversized");
    std::fs::create_dir(&linked).unwrap();
    std::fs::write(linked.join("large"), vec![0u8; 2 * 1024 * 1024]).unwrap();
    h.grants.set(vec![LinkedRoot {
        path: linked,
        access: RootAccess::ReadWrite,
    }]);
    let failed = h.run("return 0;", Value::Null).await;
    assert_eq!(failed["invocation"], "failed", "{failed}");
    assert!(
        failed["reason"].as_str().unwrap().contains("admission"),
        "{failed}"
    );
    assert_eq!(
        h.store
            .execution_info(ExecutionScope {
                session_id: 1,
                agent_id: "main",
                execution_id: failed["execution_id"].as_str().unwrap(),
            })
            .unwrap()
            .status,
        ExecutionStatus::Failed
    );
    let after = h.host.status(&h.ctx).await.unwrap();
    assert_eq!(after["view_id"], before["view_id"], "{after}");
    assert_eq!(after["requires_user_decision"], true, "{after}");
    assert!(
        !after["view"]["stop_operations"]
            .as_array()
            .unwrap()
            .is_empty(),
        "{after}"
    );
    h.grants.set(Vec::new());
    let stop = before["view"]["stop_operations"][0]["args"].clone();
    let stopped = h
        .run("return await tools.call('service',params);", stop)
        .await;
    assert_eq!(
        stopped["view"]["publication"], "awaiting_user_decision",
        "{stopped}"
    );
    let status = h.host.status(&h.ctx).await.unwrap();
    let published = h
        .host
        .resolve(
            &h.ctx,
            status["view_id"].as_str().unwrap(),
            status["revision"].as_u64().unwrap(),
            UserPublicationDecision::Publish,
        )
        .await
        .unwrap();
    assert_eq!(published["publication"], "published", "{published}");
    assert_eq!(
        std::fs::read_to_string(h.root.join("file")).unwrap(),
        "kept"
    );
}

#[tokio::test]
async fn sealed_permission_denial_can_be_retried_with_current_grants() {
    use agent_capabilities::{LinkedRoot, RootAccess};
    let mut h = Harness::new();
    let linked = h.root.parent().unwrap().join("linked");
    std::fs::create_dir(&linked).unwrap();
    std::fs::write(linked.join("file"), "original").unwrap();
    h.grants.set(vec![LinkedRoot {
        path: linked.clone(),
        access: RootAccess::ReadWrite,
    }]);
    let failed = h.run("await tools.call('write_private',{path:params.path,text:'linked-private'}); throw Error('retain');",
        json!({"path":linked.join("file")})).await;
    assert_eq!(failed["invocation"], "failed", "{failed}");
    h.grants.set(Vec::new());
    let status = h.host.status(&h.ctx).await.unwrap();
    assert!(h
        .host
        .resolve(
            &h.ctx,
            status["view_id"].as_str().unwrap(),
            status["revision"].as_u64().unwrap(),
            UserPublicationDecision::Publish
        )
        .await
        .is_err());
    assert_eq!(
        std::fs::read_to_string(linked.join("file")).unwrap(),
        "original"
    );
    h.grants.set(vec![LinkedRoot {
        path: linked.clone(),
        access: RootAccess::ReadWrite,
    }]);
    let status = h.host.status(&h.ctx).await.unwrap();
    let result = h
        .host
        .resolve(
            &h.ctx,
            status["view_id"].as_str().unwrap(),
            status["revision"].as_u64().unwrap(),
            UserPublicationDecision::Publish,
        )
        .await
        .unwrap();
    assert_eq!(result["publication"], "published", "{result}");
    assert_eq!(
        std::fs::read_to_string(linked.join("file")).unwrap(),
        "linked-private"
    );
}

#[tokio::test]
async fn worker_start_failure_keeps_existing_bytes_and_finishes_new_audit() {
    use std::os::unix::fs::PermissionsExt;
    let mut h = Harness::new();
    let failed = h
        .run(
            "await tools.call('write_private',{text:'kept'}); throw Error('retain');",
            Value::Null,
        )
        .await;
    assert_eq!(failed["invocation"], "failed", "{failed}");
    let before = h.host.status(&h.ctx).await.unwrap();
    let base = h.root.parent().unwrap();
    let executable = base.join("invalid-worker");
    std::fs::write(&executable, "#!/no-such-code-mode-interpreter\n").unwrap();
    std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut invalid = config(base.join("private"));
    invalid.worker.executable = executable;
    let host = Arc::new(
        HostCodeModeHandler::new(invalid, h.store.clone(), 1, &h.ctx, HookChain::new(), None)
            .unwrap(),
    );
    h.engine.set_code_mode_handler(host.clone());
    h.host = host;
    let failed = h.run("return 0;", Value::Null).await;
    assert_eq!(failed["invocation"], "failed", "{failed}");
    assert_eq!(
        h.store
            .execution_info(ExecutionScope {
                session_id: 1,
                agent_id: "main",
                execution_id: failed["execution_id"].as_str().unwrap(),
            })
            .unwrap()
            .status,
        ExecutionStatus::Failed
    );
    let after = h.host.status(&h.ctx).await.unwrap();
    assert_eq!(after["view_id"], before["view_id"], "{after}");
    assert_eq!(after["drain_pending"], false, "{after}");
    let result = h
        .host
        .resolve(
            &h.ctx,
            after["view_id"].as_str().unwrap(),
            after["revision"].as_u64().unwrap(),
            UserPublicationDecision::Publish,
        )
        .await
        .unwrap();
    assert_eq!(result["publication"], "published", "{result}");
    assert_eq!(
        std::fs::read_to_string(h.root.join("file")).unwrap(),
        "kept"
    );
}

#[tokio::test]
async fn program_artifact_failure_uses_reserved_terminal_audit_and_releases_new_view() {
    let mut h = Harness::new();
    let mut limited = config(h.root.parent().unwrap().join("private"));
    limited.audit_limits.execution_artifact_bytes = 1;
    let host = Arc::new(
        HostCodeModeHandler::new(limited, h.store.clone(), 1, &h.ctx, HookChain::new(), None)
            .unwrap(),
    );
    h.engine.set_code_mode_handler(host.clone());
    h.host = host;
    let failed = h.run("return 0;", Value::Null).await;
    assert_eq!(failed["invocation"], "failed", "{failed}");
    let info = h
        .store
        .execution_info(ExecutionScope {
            session_id: 1,
            agent_id: "main",
            execution_id: failed["execution_id"].as_str().unwrap(),
        })
        .unwrap();
    assert_eq!(info.status, ExecutionStatus::Failed, "{info:?}");
    let status = h.host.status(&h.ctx).await.unwrap();
    assert_eq!(status["drain_pending"], false, "{status}");
    assert!(!h.host.has_unresolved_view(), "{status}");
    assert_eq!(
        std::fs::read_to_string(h.root.join("file")).unwrap(),
        "original"
    );
}

#[tokio::test]
async fn real_worker_human_refusal_is_audited_without_effect_or_global_cancel() {
    use agent_kernel::tools::registry::ToolVerdict;
    let mut h = Harness::new();
    h.engine
        .set_permissions(PermissionGate::from_mode_str("default"));
    h.script(
        "await tools.call('write_private', {text:'denied'}); return 1;",
        Value::Null,
    );
    let decision = h.engine.decision_slot();
    let respond = async {
        loop {
            if let Some(agent_ipc::UiEvent::ApprovalRequested { request_id, .. }) =
                h.events.recv().await
            {
                *decision.lock().unwrap() = Some((request_id, ToolVerdict::default()));
                return;
            }
        }
    };
    let run = h.engine.run_turn(&mut h.io, &mut h.history, "run".into());
    let (outcome, ()) = tokio::time::timeout(Duration::from_secs(15), async {
        tokio::join!(run, respond)
    })
    .await
    .unwrap();
    outcome.unwrap();
    assert!(!h.io.cancel.load(std::sync::atomic::Ordering::Acquire));
    assert_eq!(
        std::fs::read_to_string(h.root.join("file")).unwrap(),
        "original"
    );
    let mut result = None;
    while let Some(event) = h.events.try_recv() {
        if let agent_ipc::UiEvent::ToolCallFinished { name, content, .. } = event {
            if name == "code_mode" {
                result = Some(serde_json::from_str::<Value>(&content).unwrap());
            }
        }
    }
    let result = result.unwrap();
    let execution_id = result["execution_id"].as_str().unwrap();
    let scope = ExecutionScope {
        session_id: 1,
        agent_id: "main",
        execution_id,
    };
    let page = h.store.execution_events(scope, 0, 64, 256 * 1024).unwrap();
    let audit = serde_json::to_string(&page.events).unwrap();
    assert!(audit.contains("begin"), "{audit}");
    assert!(!audit.contains("pre_effect"), "{audit}");
    assert_eq!(result["attempted_calls"], 1, "{result}");
    let records = serde_json::to_value(&page.events).unwrap();
    let finished = records
        .as_array()
        .unwrap()
        .iter()
        .map(|record| &record["record"]["event"])
        .find(|event| event["phase"] == "invocation_finished")
        .expect("durable invocation outcome");
    let output = h
        .store
        .execution_output(
            scope,
            finished["output"]["output_id"].as_str().unwrap(),
            0,
            256 * 1024,
        )
        .unwrap();
    let outcome = String::from_utf8(output.bytes).unwrap();
    assert!(
        outcome.contains("UserRejected") || outcome.contains("user_rejected"),
        "{outcome}"
    );
    assert_eq!(h.host.status(&h.ctx).await.unwrap()["drain_pending"], false);
    let status = h.host.status(&h.ctx).await.unwrap();
    h.host
        .resolve(
            &h.ctx,
            status["view_id"].as_str().unwrap(),
            status["revision"].as_u64().unwrap(),
            UserPublicationDecision::Discard,
        )
        .await
        .unwrap();
}

#[tokio::test]
async fn actor_control_preserves_strategy_and_requires_exact_pending_view_identity() {
    use husk_host::{
        code_mode::{ExecutionStrategy, HostExecutionAction, HostExecutionRequest},
        command::UiCommand,
        session::{SessionActor, SessionConfig},
    };
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let root = base.join("workspace");
    let storage = base.join("private");
    std::fs::create_dir(&root).unwrap();
    std::fs::create_dir(&storage).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&storage, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    std::fs::write(root.join("file"), "original").unwrap();
    let store = SessionStore::open(&root).unwrap();
    store
        .upsert_meta(SessionMeta {
            id: 1,
            ..Default::default()
        })
        .unwrap();
    let provider = Arc::new(ScriptedProvider::new());
    let (mut actor, _) = SessionActor::spawn_with_id(
        SessionConfig {
            workspace_root: root.clone(),
            paths: agent_paths::AppPaths::for_tests("code-mode-actor"),
            provider: provider.clone(),
            provider_name: "test".into(),
            model: "test".into(),
            temperature: 0.0,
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
            plugins: None,
            queued_prompts: vec![],
            memory_enabled: false,
            memory_distill: false,
        },
        1,
    );
    async fn control(
        actor: &mut SessionActor,
        root: &std::path::Path,
        session_id: i64,
        action: HostExecutionAction,
    ) -> Result<Value, String> {
        let (request, result) =
            HostExecutionRequest::new(root.to_str().unwrap().into(), session_id, action);
        actor.handle(UiCommand::HostExecution(request)).await;
        result.await.unwrap()
    }
    let initial = control(&mut actor, &root, 1, HostExecutionAction::Status)
        .await
        .unwrap();
    assert_eq!(initial["execution_strategy"], "react");
    assert_eq!(initial["runtime_available"], false);
    control(
        &mut actor,
        &root,
        1,
        HostExecutionAction::InstallRuntime(config(storage)),
    )
    .await
    .unwrap();
    control(
        &mut actor,
        &root,
        1,
        HostExecutionAction::SetStrategy(ExecutionStrategy::CodeMode),
    )
    .await
    .unwrap();
    assert_eq!(
        store.meta(1).unwrap().execution_strategy.as_deref(),
        Some("code_mode")
    );
    assert!(control(&mut actor, &base, 1, HostExecutionAction::Status)
        .await
        .is_err());
    assert!(control(&mut actor, &root, 2, HostExecutionAction::Status)
        .await
        .is_err());
    provider.push_script(vec![
        StreamChunk::ToolCallDelta {
            slot: 0, id: Some("actor-control".into()), name: Some("code_mode".into()),
            args_delta: json!({"code":"await fs.writeText('file','actor-private'); throw Error('retain');","params":{}}).to_string(),
        },
        StreamChunk::Done { prompt_tokens: None, completion_tokens: None, cached_tokens: None },
    ]);
    provider.script_text("finished");
    tokio::time::timeout(
        Duration::from_secs(15),
        actor.handle(UiCommand::Prompt { text: "run".into() }),
    )
    .await
    .unwrap();
    let pending = control(&mut actor, &root, 1, HostExecutionAction::Status)
        .await
        .unwrap();
    assert_eq!(pending["requires_user_decision"], true, "{pending}");
    assert_eq!(
        std::fs::read_to_string(root.join("file")).unwrap(),
        "original"
    );
    assert!(control(
        &mut actor,
        &root,
        1,
        HostExecutionAction::SetStrategy(ExecutionStrategy::React)
    )
    .await
    .is_err());
    let view_id = pending["view_id"].as_str().unwrap().to_string();
    let revision = pending["revision"].as_u64().unwrap();
    assert!(control(
        &mut actor,
        &root,
        1,
        HostExecutionAction::Resolve {
            view_id: view_id.clone(),
            revision: revision + 1,
            decision: UserPublicationDecision::Publish,
        }
    )
    .await
    .is_err());
    let resolved = control(
        &mut actor,
        &root,
        1,
        HostExecutionAction::Resolve {
            view_id: view_id.clone(),
            revision,
            decision: UserPublicationDecision::Publish,
        },
    )
    .await
    .unwrap();
    assert_eq!(resolved["view"]["publication"], "none", "{resolved}");
    assert_eq!(
        resolved["resolution"]["publication"], "published",
        "{resolved}"
    );
    assert_eq!(
        resolved["resolution"]["applied"][0]["path"], "file",
        "{resolved}"
    );
    assert_eq!(
        std::fs::read_to_string(root.join("file")).unwrap(),
        "actor-private"
    );
    assert!(control(
        &mut actor,
        &root,
        1,
        HostExecutionAction::Resolve {
            view_id,
            revision,
            decision: UserPublicationDecision::Discard,
        }
    )
    .await
    .is_err());
    control(
        &mut actor,
        &root,
        1,
        HostExecutionAction::SetStrategy(ExecutionStrategy::React),
    )
    .await
    .unwrap();
    assert_eq!(
        store.meta(1).unwrap().execution_strategy.as_deref(),
        Some("react")
    );
    assert!(serde_json::from_value::<UiCommand>(json!({
        "Prompt": {"text": "ordinary command"}
    }))
    .is_ok());
    assert!(serde_json::from_value::<UiCommand>(json!({
        "HostExecution": {"root": root, "session_id": 1, "action": "Status"}
    }))
    .is_err());
}
