#![cfg(target_os = "macos")]

use std::{
    path::PathBuf,
    sync::{atomic::AtomicBool, Arc},
    time::Duration,
};

use agent_capabilities::{LinkedRoots, WorkspaceCtx};
use agent_kernel::{
    code_mode::EngineStrategy,
    engine::{Engine, EngineIo},
    hooks::HookChain,
    permissions::PermissionGate,
    tools::registry::{ToolClass, ToolContext, ToolCtx, ToolRegistry, ToolResult, ToolSpec},
};
use agent_sandbox::{
    snapshot::{SnapshotBudget, SnapshotPreference},
    spawn::{ExecutionKind, IsolatedSpawn, MemoryEnforcement},
};
use agent_testkit::ScriptedProvider;
use husk_host::code_mode::{HostCodeModeConfig, HostCodeModeHandler, UserPublicationDecision};
use husk_llm::{ChatMessage, StreamChunk};
use husk_store::{ExecutionLimits, ExecutionScope, ExecutionStatus, SessionMeta, SessionStore};
use serde_json::{json, Value};

fn worker_executable() -> PathBuf {
    std::env::var_os("HUSK_TEST_CODE_MODE_WORKER")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_BIN_EXE_husk-code-mode-worker")))
}

fn config(storage_root: PathBuf) -> HostCodeModeConfig {
    HostCodeModeConfig {
        installation: None,
        worker: IsolatedSpawn {
            executable: worker_executable(),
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
        self.install_handler(config(self.root.parent().unwrap().join("private")));
    }

    fn install_handler(&mut self, config: HostCodeModeConfig) {
        let host = Arc::new(
            HostCodeModeHandler::new(
                config,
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
        Self::with_child_gate(
            child_provider,
            PermissionGate::from_mode_str("bypassPermissions"),
        )
    }

    fn with_child_gate(
        child_provider: Option<Arc<ScriptedProvider>>,
        gate: PermissionGate,
    ) -> Self {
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
        husk_host::sandbox_prefs::install(
            &mut ctx,
            Arc::new(agent_sandbox::MacSandboxExec),
            &agent_paths::AppPaths::new(root.join(".private"), &root, ".host"),
        );
        let grants = Arc::new(LinkedRoots::default());
        ctx.install_linked_roots(grants.clone());
        agent_tools_shell::services::install_registry(&mut ctx);
        ctx.install_ui(ui_tx.clone());
        ctx.install_ask(Arc::new(agent_kernel::tools::registry::AskChannel::new(
            Some(ui_tx.clone()),
        )));
        let mut registry = ToolRegistry::new();
        registry.register(ToolSpec {
            name: "write_private",
            schema: json!({"description":"Write the test file","parameters":{"type":"object",
                "properties":{"text":{"type":"string"},"path":{"type":"string"}},"required":["text"],"additionalProperties":false}}),
            readonly: false, class: ToolClass::WorkspaceMutation, network: false, staged: false,
            // This fixture models a reviewed edit to a private test file.
            review: Some(Arc::new(|_, _| Default::default())), cancel_aware: false,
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
        // Exercise the VM bridge's own multi-frame and memory limits separately
        // from smart_read's 16 KiB line and 256 KiB response limits.
        registry.register(ToolSpec {
            name: "read_large_fixture",
            schema: json!({"parameters":{"type":"object","properties":{},"additionalProperties":false}}),
            readonly: true,
            class: ToolClass::Observation,
            network: false,
            staged: false,
            review: None,
            cancel_aware: false,
            exec: Arc::new(|_, ctx| {
                Box::pin(async move {
                    let text = ctx.workspace_io()?.read_to_string(std::path::Path::new("large.txt"))?;
                    Ok(ToolResult::text(text))
                })
            }),
        });
        registry.register(agent_kernel::tools::ask::spec());
        registry.register(agent_kernel::tools::batch::spec());
        registry.register(husk_coding::observe::read(agent_tools_fs::fs_read::spec()));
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
                .with_parent_gate(Arc::new(std::sync::RwLock::new(gate))),
            );
            registry.register(agent_kernel::tools::delegate::spec());
        }
        husk_coding::tracker::WriteTracker::new(husk_context::TrackingMode::AgentOnly)
            .install(&mut ctx);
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
                // Providers may recycle ids after every response.
                id: Some("control-reused".into()),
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
            Duration::from_secs(30),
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

// Answer only the expected cards, preserving the event stream for the harness.
async fn approved<T>(
    inbox: Arc<agent_kernel::approval::ApprovalInbox>,
    tool: &str,
    expected: usize,
    run: impl std::future::Future<Output = T>,
) -> T {
    use agent_kernel::tools::registry::ToolVerdict;
    let mut count = 0;
    let respond = async {
        loop {
            tokio::time::sleep(Duration::from_millis(10)).await;
            if let Some(agent_ipc::UiEvent::ApprovalRequested {
                request_id,
                tool_name,
                ..
            }) = inbox.pending()
            {
                assert_eq!(tool_name, tool);
                count += 1;
                assert!(count <= expected);
                let inbox = inbox.clone();
                tokio::task::spawn_blocking(move || {
                    inbox.deliver(
                        request_id,
                        ToolVerdict {
                            approved: true,
                            action: None,
                        },
                        None,
                    )
                })
                .await
                .unwrap()
                .unwrap();
            }
        }
    };
    let result = tokio::select! {
        result = run => result,
        _ = respond => unreachable!(),
        _ = tokio::time::sleep(Duration::from_secs(25)) => panic!("timed out waiting for {tool}"),
    };
    if husk_host::prefs::permission_modes()
        .iter()
        .any(|m| m == "readOnly")
    {
        assert_eq!(count, expected);
    }
    result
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

#[test]
fn unused_handler_does_not_wait_for_the_session_writer_on_drop() {
    let h = Harness::new();
    let base = h.root.parent().unwrap();
    let handler = HostCodeModeHandler::new(
        config(base.join("private")),
        h.store.clone(),
        1,
        &h.ctx,
        HookChain::new(),
        None,
    )
    .unwrap();
    assert!(!h.store.has_session_state_dir(1).unwrap());
    let lock = base
        .join("store")
        .join(h.store.dir_name().unwrap())
        .join("1.lock");
    let writer = std::fs::OpenOptions::new().write(true).open(lock).unwrap();
    fs2::FileExt::try_lock_exclusive(&writer).unwrap();
    let start = std::time::Instant::now();
    drop(handler);
    assert!(start.elapsed() < Duration::from_secs(2));
}

#[test]
fn runtime_rejects_nested_worker_storage_and_linked_aliases() {
    use agent_capabilities::{LinkedRoot, RootAccess};
    let h = Harness::new();
    let storage = h.root.parent().unwrap().join("private");
    let reject = |config| {
        HostCodeModeHandler::new(
            config,
            h.store.clone(),
            1,
            &h.ctx,
            HookChain::default(),
            None,
        )
        .err()
        .expect("overlap must prevent installation")
        .to_string()
    };
    let mut inside = config(storage.clone());
    inside.worker.executable = h.root.join("worker");
    std::fs::write(&inside.worker.executable, b"invalid").unwrap();
    assert!(reject(inside).contains("worker runtime grants overlap"));

    let nested = h.root.join("storage");
    std::fs::create_dir(&nested).unwrap();
    assert!(reject(config(nested)).contains("storage must be outside"));

    let alias = h.root.parent().unwrap().join("linked");
    std::os::unix::fs::symlink(&storage, &alias).unwrap();
    h.grants.set(vec![LinkedRoot {
        path: alias,
        access: RootAccess::ReadWrite,
    }]);
    assert!(reject(config(storage)).contains("storage must be outside"));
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
    let result = approved(h.engine.approvals(), "bash", 0, h.run(
        "return await tools.call('bash', {command:'printf healthy > file; while :; do :; done',persistent:true});",
        Value::Null,
    )).await;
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
    // This cancellation test needs the child's sleep process to actually start.
    let mut gate = PermissionGate::from_mode_str("bypassPermissions");
    gate.merge_rules(agent_kernel::permissions::PermissionRules {
        allow: ["bash".into()].into(),
        ..Default::default()
    });
    let mut h = Harness::with_child_gate(Some(child), gate);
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
        "await fs.writeText('file','unpublished'); const r=await process.run({program:'/bin/cat',args:['missing-file']}); if(r.exitCode!==1) throw Error('wrong exit'); throw Error('keep private');",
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
            husk_store::ExecutionViewPhase::Closed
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
    let tracker = h
        .ctx
        .ext
        .get::<husk_coding::tracker::WriteTracker>()
        .unwrap();
    assert_eq!(tracker.touched_this_turn(), vec![h.root.join("a")]);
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
    let result = approved(h.engine.approvals(), "bash", 0, h.run(
        "await tools.call('write_private',{text:'kept'}); return await tools.call('bash',{command:'while :; do :; done',persistent:true});",
        Value::Null,
    )).await;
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

fn actor_config(
    workspace_root: PathBuf,
    paths: agent_paths::AppPaths,
    provider: Arc<ScriptedProvider>,
) -> husk_host::session::SessionConfig {
    husk_host::session::SessionConfig {
        workspace_root,
        paths,
        provider,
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
    }
}

#[tokio::test]
async fn actor_runs_direct_and_script_tools_with_home_as_workspace_or_link() {
    use agent_capabilities::{LinkedRoot, RootAccess};
    use husk_host::{command::UiCommand, session::SessionActor};
    use std::fs;

    // Exercise sibling discovery in a private installation. Neither the parent
    // test process nor the user's profile should see this session or its HOME.
    let exe = std::env::current_exe().unwrap();
    if !exe.ends_with("installed-actor-test") {
        let temp = tempfile::tempdir().unwrap();
        let package = temp.path().canonicalize().unwrap();
        let home = package.join("home");
        fs::create_dir(&home).unwrap();
        let installed = package.join("installed-actor-test");
        fs::copy(&exe, &installed).unwrap();
        fs::copy(worker_executable(), package.join("husk-code-mode-worker")).unwrap();
        let status = std::process::Command::new(installed)
            .env("HOME", &home)
            .env("AGENT_SESSION_DB", home.join(".husk/data/conversations"))
            .args([
                "--exact",
                "actor_runs_direct_and_script_tools_with_home_as_workspace_or_link",
                "--nocapture",
            ])
            .status()
            .unwrap();
        assert!(status.success());
        return;
    }

    let home = exe.with_file_name("home");
    let profile = home.join(".husk");
    assert_eq!(husk_private_fs::home_root().unwrap(), profile);
    let paths = agent_paths::AppPaths::new(profile.join("config"), profile.join("data"), ".husk");
    husk_private_fs::private_dir(&paths.data_dir).unwrap();
    let mut runtime = husk_host::runtime::installed_code_mode_runtime(&paths).unwrap();
    // A legacy full snapshot could not fit either workspace in this budget.
    runtime.snapshot_budget.max_bytes = 1;
    assert_eq!(runtime.storage_root, paths.data_dir.join("code-mode"));
    assert!(runtime
        .worker
        .executable
        .starts_with(paths.data_dir.join("code-mode-worker")));

    let project = exe.with_file_name("project");
    fs::create_dir(&project).unwrap();
    let home_file = home.join("home.txt");
    fs::write(&home_file, "home data").unwrap();
    for root in [&home, &project] {
        fs::write(root.join("file.txt"), "live data").unwrap();
        let store = SessionStore::open(root).unwrap();
        store
            .upsert_meta(SessionMeta {
                id: 1,
                ..Default::default()
            })
            .unwrap();
        let provider = Arc::new(ScriptedProvider::new());
        let cfg = actor_config(root.clone(), paths.clone(), provider.clone());
        let (mut actor, _) = SessionActor::spawn_with_id(cfg, 1);
        if root == &project {
            actor.linked_roots().set(vec![LinkedRoot {
                path: home.clone(),
                access: RootAccess::ReadWrite,
            }]);
        }
        let mut untrusted = runtime.clone();
        untrusted.installation = None;
        assert!(actor.install_code_mode(untrusted).is_err());
        let mut extra = runtime.clone();
        extra.worker.read_only.push(home_file.clone());
        assert!(actor.install_code_mode(extra).is_err());
        let mut redirected = runtime.clone();
        redirected.worker.executable = home_file.clone();
        assert!(actor.install_code_mode(redirected).is_err());
        let handler = actor.install_code_mode(runtime.clone()).unwrap();
        provider.push_script(vec![
            StreamChunk::ToolCallDelta {
                slot: 0,
                id: Some("script".into()),
                name: Some("codemode".into()),
                args_delta: json!({"code": r#"
                    if (typeof fs !== "undefined" || typeof process !== "undefined")
                        throw Error("unexpected native access");
                    const result = await tools.smart_read({path: "file.txt"});
                    return result.includes("live data") ? "via worker" : "missing";
                "#})
                .to_string(),
            },
            StreamChunk::ToolCallDelta {
                slot: 1,
                id: Some("direct".into()),
                name: Some("smart_read".into()),
                args_delta: json!({"path": home_file}).to_string(),
            },
            StreamChunk::Done {
                prompt_tokens: None,
                completion_tokens: None,
                cached_tokens: None,
            },
        ]);
        provider.script_text("finished");
        tokio::time::timeout(
            Duration::from_secs(15),
            actor.handle(UiCommand::Prompt { text: "run".into() }),
        )
        .await
        .unwrap();
        let names = provider.tool_names.lock().unwrap()[0].clone();
        for name in ["codemode", "smart_read"] {
            assert!(names.iter().any(|n| n == name), "{names:?}");
        }
        for (id, expected) in [("script", "via worker"), ("direct", "home data")] {
            let result = actor
                .history()
                .iter()
                .find(|m| m.tool_call_id.as_deref() == Some(id))
                .unwrap();
            let output = result.content.as_deref().unwrap();
            assert!(output.contains(expected), "{id}: {output}");
        }
        assert!(!handler.has_unresolved_view());
        assert!(store.execution_view_control(1).unwrap().is_none());
        assert!(fs::read_dir(&runtime.storage_root)
            .unwrap()
            .next()
            .is_none());
        if root == &project {
            // A second session must not run a changed worker, even after
            // removing the link that exposed the profile to this workspace.
            use std::os::unix::fs::PermissionsExt;
            actor.linked_roots().set(Vec::new());
            let staged = &runtime.worker.executable;
            fs::set_permissions(staged, fs::Permissions::from_mode(0o700)).unwrap();
            fs::write(staged, b"tampered").unwrap();
            fs::set_permissions(staged, fs::Permissions::from_mode(0o500)).unwrap();
            provider.push_script(vec![
                StreamChunk::ToolCallDelta {
                    slot: 0,
                    id: Some("tamper".into()),
                    name: Some("codemode".into()),
                    args_delta: json!({"code": "return 1;"}).to_string(),
                },
                StreamChunk::Done {
                    prompt_tokens: None,
                    completion_tokens: None,
                    cached_tokens: None,
                },
            ]);
            provider.script_text("finished");
            actor
                .handle(UiCommand::Prompt {
                    text: "again".into(),
                })
                .await;
            let rejected = actor
                .history()
                .iter()
                .find(|m| m.tool_call_id.as_deref() == Some("tamper"))
                .unwrap();
            assert!(rejected
                .content
                .as_deref()
                .unwrap()
                .contains("installed executable changed"));
        }
    }
}

#[tokio::test]
async fn actor_control_preserves_strategy_and_requires_exact_pending_view_identity() {
    use husk_host::{
        code_mode::{ExecutionStrategy, HostExecutionAction, HostExecutionRequest},
        command::{Internal, UiCommand},
        session::SessionActor,
    };
    let mut legacy = Harness::new();
    let root = legacy.root.clone();
    let base = root.parent().unwrap().to_path_buf();
    let storage = base.join("private");
    let store = Arc::new(SessionStore::open(&root).unwrap());
    store
        .upsert_meta(SessionMeta {
            id: 1,
            ..Default::default()
        })
        .unwrap();
    let provider = Arc::new(ScriptedProvider::new());
    let make_config = || {
        actor_config(
            root.clone(),
            agent_paths::AppPaths::for_tests("code-mode-actor"),
            provider.clone(),
        )
    };
    let (mut actor, _) = SessionActor::spawn_with_id(make_config(), 1);
    async fn control(
        actor: &mut SessionActor,
        root: &std::path::Path,
        session_id: i64,
        action: HostExecutionAction,
    ) -> Result<Value, String> {
        let (request, result) =
            HostExecutionRequest::new(root.to_str().unwrap().into(), session_id, action);
        actor
            .handle(UiCommand::Internal(Internal::HostExecution(request)))
            .await;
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
        HostExecutionAction::InstallRuntime(config(storage.clone())),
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
            slot: 0, id: Some("actor-control".into()), name: Some("codemode".into()),
            args_delta: json!({"code":r#"const secret = 'AUDIT_PARAMETER';
                await tools.apply_patch({patch:"*** Begin Patch\n*** Add File: new.txt\n+real edit\n*** End Patch"});
                text("partial result"); throw Error("after edit");"#}).to_string(),
        },
        StreamChunk::ToolCallDelta {
            slot: 1, id: Some("ordinary".into()), name: Some("smart_read".into()),
            args_delta: json!({"path":"new.txt"}).to_string(),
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
    let names = provider.tool_names.lock().unwrap()[0].clone();
    for name in ["codemode", "smart_read", "apply_patch", "bash"] {
        assert!(names.iter().any(|n| n == name), "{names:?}");
    }
    assert!(!names.iter().any(|n| n == "code_mode"));
    let persisted = serde_json::to_string(&store.load_history(1).unwrap()).unwrap();
    let reopened = SessionStore::open(&root).unwrap();
    let (page, _, _, _) = reopened.load_history_page(1, None, 50).unwrap();
    let row = page
        .iter()
        .find(|m| m.tool_call_id.as_deref() == Some("actor-control"))
        .unwrap();
    let replay = reopened
        .script_replay(1, row)
        .unwrap()
        .expect("script display artifact");
    assert!(replay.source.contains("tools.apply_patch"));
    assert_eq!(replay.calls.len(), 1);
    assert_eq!(replay.calls[0].name, "apply_patch");
    assert!(replay.calls[0].ok);
    assert!(reopened
        .tool_results(1, &["apply_patch"])
        .unwrap()
        .iter()
        .any(|(_, _, output)| output.contains("new.txt")));
    assert!(!persisted.contains("AUDIT_PARAMETER"));
    assert!(
        persisted.contains("partial result") && persisted.contains("after edit"),
        "{persisted}"
    );
    assert!(persisted.contains("real edit"), "{persisted}");
    assert_eq!(
        std::fs::read_to_string(root.join("new.txt"))
            .unwrap()
            .trim(),
        "real edit"
    );
    assert!(store.execution_view_control(1).unwrap().is_none());
    actor.handle(UiCommand::UndoLastTurn).await;
    assert!(!root.join("new.txt").exists());

    // Simulate a pending view written by an older version. New sessions
    // never run this strategy, but recovery still checks identity/revision.
    legacy.store = store.clone();
    legacy.restart_handler();
    legacy
        .run(
            "await fs.writeText('file','actor-private'); throw Error('retain');",
            Value::Null,
        )
        .await;
    drop(legacy.host);
    control(
        &mut actor,
        &root,
        1,
        HostExecutionAction::InstallRuntime(config(storage.clone())),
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
    let persisted = serde_json::to_string(&store.load_history(1).unwrap()).unwrap();
    assert!(!persisted.contains("await fs.writeText"));
    assert!(!persisted.contains("AUDIT_PARAMETER"));
    actor.handle(UiCommand::UndoLastTurn).await;
    assert_eq!(
        std::fs::read_to_string(root.join("file")).unwrap(),
        "original"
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
    actor
        .handle(UiCommand::SetAgentMode {
            mode: "plan".into(),
        })
        .await;
    let status = control(&mut actor, &root, 1, HostExecutionAction::Status)
        .await
        .unwrap();
    assert_eq!(status["execution_strategy"], "react");
    assert_eq!(status["requested_strategy"], "react");
    drop(actor);
    let (mut resumed, _) = SessionActor::resume(make_config(), 1, store.load_history(1).unwrap());
    let restored = control(
        &mut resumed,
        &root,
        1,
        HostExecutionAction::InstallRuntime(config(storage)),
    )
    .await
    .unwrap();
    assert_eq!(restored["runtime_available"], true);
    assert_eq!(restored["execution_strategy"], "react");
    assert_eq!(restored["requested_strategy"], "react");
    assert!(serde_json::from_value::<UiCommand>(json!({
        "Prompt": {"text": "ordinary command"}
    }))
    .is_ok());
    assert!(serde_json::from_value::<UiCommand>(json!({
        "HostExecution": {"root": root, "session_id": 1, "action": "Status"}
    }))
    .is_err());
}

#[tokio::test]
async fn large_failed_run_retains_decision_view_after_tool_calls() {
    let mut h = Harness::new();
    let suffix = "x".repeat(230);
    for index in 0..1_500 {
        std::fs::write(h.root.join(format!("{index:04}-{suffix}")), b"").unwrap();
    }

    let mut large = config(h.root.parent().unwrap().join("private"));
    large.snapshot_budget.max_entries = 8_192;
    large.snapshot_preference = SnapshotPreference::NativePreferred;
    let host = Arc::new(
        HostCodeModeHandler::new(large, h.store.clone(), 1, &h.ctx, HookChain::new(), None)
            .unwrap(),
    );
    h.engine.set_code_mode_handler(host.clone());
    h.host = host;

    let outcome = h
        .run(
            r#"
await tools.call("read_private", {});
await tools.call("read_private", {});
throw new Error("intentional");
"#,
            Value::Null,
        )
        .await;
    assert_eq!(outcome["invocation"], "failed", "{outcome}");
    assert_eq!(outcome["attempted_calls"], 2, "{outcome}");
    assert!(outcome.get("stage").is_none(), "{outcome}");

    let control = h.store.execution_view_control(1).unwrap().unwrap();
    assert!(control.needs_user_decision, "{control:?}");
    assert_eq!(
        control.phase,
        husk_store::ExecutionViewPhase::AwaitingDecision
    );
    let name = control.manifest.expect("retained view manifest");
    let manifest = h.store.execution_view_manifest(1, &name).unwrap();
    let bytes = serde_json::to_vec(&manifest).unwrap();
    assert!(
        bytes.len() > 1024 * 1024,
        "manifest was {} bytes",
        bytes.len()
    );
    assert!(
        bytes.len() <= 16 * 1024 * 1024,
        "manifest was {} bytes",
        bytes.len()
    );
}

#[tokio::test]
async fn code_mode_can_complete_maximum_audited_tool_calls() {
    let mut h = Harness::new();
    let mut limits = config(h.root.parent().unwrap().join("private"));
    limits.limits.max_tool_calls = 64;
    limits.limits.max_pending = 64;
    limits.limits.deadline_ms = 30_000;
    let host = Arc::new(
        HostCodeModeHandler::new(limits, h.store.clone(), 1, &h.ctx, HookChain::new(), None)
            .unwrap(),
    );
    h.engine.set_code_mode_handler(host.clone());
    h.host = host;

    let code = format!(
        "{}return 1;",
        "await tools.call('read_private', {});\n".repeat(64)
    );
    let outcome = h.run(&code, Value::Null).await;
    assert_eq!(outcome["invocation"], "completed", "{outcome}");
    assert_eq!(outcome["attempted_calls"], 64, "{outcome}");
    let info = h
        .store
        .execution_info(ExecutionScope {
            session_id: 1,
            agent_id: "main",
            execution_id: outcome["execution_id"].as_str().unwrap(),
        })
        .unwrap();
    assert_eq!(info.artifact_count, 130, "{info:?}");
}

fn snapshots(h: &Harness) -> usize {
    std::fs::read_dir(h.root.parent().unwrap().join("private"))
        .unwrap()
        .map(Result::unwrap)
        .filter(|entry| entry.path().is_dir())
        .count()
}

#[tokio::test]
async fn repeated_provider_id_reads_current_workspace_and_reclaims_snapshots() {
    let mut h = Harness::new();
    let first = h
        .run(
            "return 'first-program';",
            json!({"input":"AUDIT_PARAMETER"}),
        )
        .await;
    let read = "return await fs.readText('file');";
    let second = h.run(read, Value::Null).await;
    std::fs::write(h.root.join("file"), "new-content").unwrap();
    let third = h.run(read, Value::Null).await;
    assert_ne!(first["execution_id"], second["execution_id"]);
    assert_ne!(second["execution_id"], third["execution_id"]);
    assert_eq!(second["result"], "original");
    assert_eq!(third["result"], "new-content");
    let history = serde_json::to_string(&h.history).unwrap();
    assert!(!history.contains("AUDIT_PARAMETER"));
    assert!(!history.contains("return 'first-program'"));
    assert_eq!(snapshots(&h), 0);
}

#[tokio::test]
async fn discarded_private_edits_never_reach_session_tracker() {
    let mut h = Harness::new();
    let tracker = h
        .ctx
        .ext
        .get::<husk_coding::tracker::WriteTracker>()
        .unwrap();
    tracker.lock().begin_turn();
    let result = h
        .run(
            "await fs.writeText('file','only private'); throw Error('stop');",
            Value::Null,
        )
        .await;
    assert_eq!(result["invocation"], "failed", "{result}");
    let status = h.host.status(&h.ctx).await.unwrap();
    assert!(snapshots(&h) > 0);
    h.host
        .resolve(
            &h.ctx,
            status["view_id"].as_str().unwrap(),
            status["revision"].as_u64().unwrap(),
            UserPublicationDecision::Discard,
        )
        .await
        .unwrap();
    assert!(tracker.touched_this_turn().is_empty());
    assert_eq!(snapshots(&h), 0);
}

#[tokio::test]
async fn escaped_result_and_publication_fit_terminal_and_support_undo() {
    let mut h = Harness::new();
    let tracker = h
        .ctx
        .ext
        .get::<husk_coding::tracker::WriteTracker>()
        .unwrap();
    let turn = tracker.lock().begin_turn();
    let r=h.run("await fs.writeText('file','changed'); await fs.writeText('file','again'); await fs.writeText('created','new'); return JSON.stringify({items:Array(500).fill('x')});",Value::Null).await;
    assert_eq!(r["invocation"], "completed", "{r}");
    assert_eq!(r["view"]["publication"], "published");
    assert_eq!(snapshots(&h), 0);
    assert_eq!(
        h.store
            .execution_info(ExecutionScope {
                session_id: 1,
                agent_id: "main",
                execution_id: r["execution_id"].as_str().unwrap()
            })
            .unwrap()
            .status,
        ExecutionStatus::Completed
    );
    let ops = tracker.lock().undo_plan(turn).unwrap();
    assert_eq!(ops.len(), 2);
    assert_eq!(ops[0].path, h.root.join("created"));
    assert!(ops[0].restore_to.is_none());
    assert_eq!(ops[1].path, h.root.join("file"));
    assert_eq!(ops[1].restore_to.as_deref(), Some(b"original".as_slice()));
    std::fs::write(h.root.join("file"), "user").unwrap();
    tracker
        .lock()
        .mark_external_if_drifted(turn, |path| std::fs::read(path).ok());
    assert_eq!(
        tracker.lock().undo_plan_partial(turn).1,
        vec![h.root.join("file")]
    );
}

#[tokio::test]
async fn exhausted_session_stops_before_another_model_sample() {
    let mut h = Harness::new();
    let mut limited = config(h.root.parent().unwrap().join("private"));
    limited.audit_limits.execution_count = 1;
    let host = Arc::new(
        HostCodeModeHandler::new(limited, h.store.clone(), 1, &h.ctx, HookChain::new(), None)
            .unwrap(),
    );
    h.engine.set_code_mode_handler(host.clone());
    h.host = host;
    h.run("return 1;", Value::Null).await;
    let status = h.host.status(&h.ctx).await.unwrap();
    assert_eq!(status["remaining"]["executions"], 0);
    assert_eq!(status["remaining"]["near_limit"], true);
    // The legacy journal limit must not gate scripts on resumed sessions.
    let result = h.run_script_tool("return 'still available'").await;
    assert!(result.ends_with("still available"), "{result}");
    h.engine.set_strategy(EngineStrategy::CodeMode);
    h.script("return 2;", Value::Null);
    let reply = h
        .engine
        .run_turn(&mut h.io, &mut h.history, "run".into())
        .await;
    assert!(reply.err().unwrap().contains("容量"));
    assert_eq!(h.provider.calls.lock().unwrap().len(), 5);
}

impl Harness {
    fn prepare_script_tool(&mut self, code: &str) {
        self.engine.set_strategy(EngineStrategy::ReAct);
        self.engine.enable_script_tool(true);
        self.provider.push_script(vec![
            StreamChunk::ToolCallDelta {
                slot: 0,
                id: Some("script".into()),
                name: Some("codemode".into()),
                args_delta: json!({"code":code}).to_string(),
            },
            StreamChunk::Done {
                prompt_tokens: None,
                completion_tokens: None,
                cached_tokens: None,
            },
        ]);
        self.provider.script_text("finished");
    }

    async fn run_script_tool(&mut self, code: &str) -> String {
        self.prepare_script_tool(code);
        self.engine
            .run_turn(&mut self.io, &mut self.history, "run".into())
            .await
            .unwrap();
        self.history
            .iter()
            .rev()
            .find(|m| m.tool_call_id.as_deref() == Some("script"))
            .unwrap()
            .content
            .clone()
            .unwrap()
    }
}

#[tokio::test]
async fn script_tool_filters_nested_results_and_commits_only_successful_store_updates() {
    let mut h = Harness::new();
    let result = h.run_script_tool(r#"
        if (typeof globalThis.fs !== "undefined" || typeof globalThis.process !== "undefined") throw Error("native globals");
        if (!ALL_TOOLS.some(t => t.name === "read_private")) throw Error("list");
        if (!(await searchTools("read")).length || !(await api("read_private"))[0].input_schema) throw Error("schema");
        const results = await Promise.all([tools.read_private({}), tools.ReadPrivate({})]);
        store("count", results.length);
        console.debug("diagnostic");
        text("filtered");
        return results.map(x => x.length);
    "#).await;
    assert!(
        result.contains("Script completed")
            && result.contains("filtered")
            && result.contains("[8,8]")
            && result.contains("diagnostic"),
        "{result}"
    );
    assert!(!result.contains("original"));
    let mut nested = 0;
    while let Some(event) = h.events.try_recv() {
        if matches!(event, agent_ipc::UiEvent::ToolCallFinished { parent: Some(parent), name, .. } if parent=="script" && name=="read_private")
        {
            nested += 1;
        }
    }
    assert_eq!(nested, 2);
    let result = h
        .run_script_tool("store('count', 0); text('partial'); throw Error('oops')")
        .await;
    assert!(
        result.contains("partial") && result.contains("oops"),
        "{result}"
    );
    h.restart_handler();
    let result = h
        .run_script_tool("text(load('count')); exit(); throw Error('unreachable')")
        .await;
    assert!(result.ends_with("\n2"), "{result}");
    assert_eq!(snapshots(&h), 0);
    assert!(!h.host.has_unresolved_view());
}

#[tokio::test]
async fn script_tool_filters_complete_reads_across_frames_and_keeps_batch_item_errors_local() {
    let mut h = Harness::new();
    let lines = (0..7)
        .map(|i| format!("{i}{}", "x".repeat(10_000)))
        .collect::<Vec<_>>();
    std::fs::write(h.root.join("large.txt"), lines.join("\n")).unwrap();
    let result = h
        .run_script_tool(
            r#"
        const read = await tools.smart_read({path:"large.txt",mode:"range",start:1,end:7});
        return Array.from({length:7}, (_,i) => i + "x".repeat(10000)).every(line => read.includes(line));
    "#,
        )
        .await;
    assert!(result.ends_with("\ntrue"), "{result}");
    let output = h
        .run_script_tool(
            r#"
        return await tools.smart_read({path:"large.txt",mode:"range",start:1,end:7});
    "#,
        )
        .await;
    assert!(
        output.contains("output exceeds byte limit") && output.len() < 1024,
        "{output}"
    );
    for count in [70_000, 330_000] {
        let text = format!("start{}end", "a中\"D\\".repeat(count));
        std::fs::write(h.root.join("large.txt"), text).unwrap();
        let result = h
            .run_script_tool(&format!(
                r#"
            const read = await tools.read_large_fixture({{}});
            return read.includes('start' + 'a中"D\\'.repeat({count}) + 'end');
        "#
            ))
            .await;
        assert!(result.ends_with("\ntrue"), "{result}");
    }
    let mut cfg = config(h.root.parent().unwrap().join("private"));
    cfg.limits.memory_bytes = 8 * 1024 * 1024;
    h.install_handler(cfg);
    let oversized = h
        .run_script_tool(
            r#"
        return await tools.read_large_fixture({});
    "#,
        )
        .await;
    assert!(
        oversized.contains("tool result exceeds byte limit") && oversized.contains("limit=2097152"),
        "{oversized}"
    );
    let result = h
        .run_script_tool(
            r#"
        if ((await api("batch_execute"))[0].input_schema.type !== "object") throw Error("schema");
        return await tools.batch_execute({calls:[{tool:"read_private",args:{}},{}]});
    "#,
        )
        .await;
    assert!(
        result.contains("original") && result.contains("Script completed"),
        "{result}"
    );
}

#[tokio::test]
async fn script_tool_tracks_the_live_mcp_connection() {
    let mut h = Harness::new();
    let dir = tempfile::tempdir().unwrap();
    let paths =
        agent_paths::AppPaths::new(dir.path().join("config"), dir.path().join("data"), ".husk");
    let mut manager = agent_plugin::PluginManager::new(paths);
    let mut manifest: agent_plugin::PluginManifest = serde_json::from_value(json!({
        "id":"local", "name":"local", "kind":"mcp",
        "entry":{"command":"/bin/sh", "args":["-c",r#"
            while IFS= read -r line; do
                id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9]*\).*/\1/p')
                case "$line" in
                    *notifications/initialized*) continue ;;
                    *initialize*) result='{"protocolVersion":"2024-11-05","capabilities":{"tools":{}},"serverInfo":{"name":"local","version":"1"}}' ;;
                    *tools/list*) result='{"tools":[{"name":"status","inputSchema":{"type":"object","properties":{}}}]}' ;;
                    *tools/call*) result='{"content":[{"type":"text","text":"connected"}]}' ;;
                    *) continue ;;
                esac
                printf '{"jsonrpc":"2.0","id":%s,"result":%s}\n' "$id" "$result"
            done
        "#]}
    })).unwrap();
    manifest.dir = dir.path().to_path_buf();
    manager.register_plugin(manifest, dir.path()).await.unwrap();
    let runtime = Arc::new(std::sync::RwLock::new(Some(Arc::new(manager))));
    h.engine
        .set_plugins(husk_host::plugins::router_handle(runtime.clone()));
    let result = approved(
        h.engine.approvals(),
        "local__status",
        0,
        h.run_script_tool("return (await tools.local__status({})).trim()"),
    )
    .await;
    assert!(result.ends_with("\nconnected"), "{result}");
    *runtime.write().unwrap() = None;
    let result = h
        .run_script_tool("return !tools.local__status && !await describeTool('local__status')")
        .await;
    assert!(result.ends_with("\ntrue"), "{result}");
}

#[tokio::test]
async fn script_tool_preserves_single_images_and_can_select_or_emit_a_whole_gallery() {
    use agent_kernel::plugins::{PluginHandle, PluginRouter};
    struct Pictures;
    #[async_trait::async_trait]
    impl PluginRouter for Pictures {
        fn exported_tools(&self) -> Vec<Value> {
            vec![json!({"type":"function","function":{"name":"pictures__get",
                "parameters":{"type":"object","properties":{"count":{"type":"integer",
                    "description":"x".repeat(70_000)}}}}})]
        }
        async fn dispatch_tool_call(
            &self,
            _: &str,
            args: Value,
        ) -> Option<Result<ToolResult, String>> {
            let mut result = ToolResult::text("description");
            for i in 0..args["count"].as_u64().unwrap() {
                result
                    .images
                    .push(husk_llm::types::ImageRef::for_path(format!("{i}.png").into()).unwrap());
            }
            Some(Ok(result))
        }
    }
    let mut h = Harness::new();
    let handle: PluginHandle = Default::default();
    *handle.write().unwrap() = Some(Arc::new(Pictures));
    h.engine.set_plugins(handle);
    h.engine
        .set_model_input(vec!["text".into(), "image".into()]);
    let result = approved(h.engine.approvals(), "pictures__get", 0, h.run_script_tool(r#"
        text(ALL_TOOLS.map(t => t.name).sort());
        const spec = await describeTool("pictures__get");
        if (spec.input_schema.properties.count.description.length !== 70000) throw Error("incomplete schema");
        const pair = await tools.pictures__get({count:2});
        image(pair);
        image(pair.images[1]);
        image(await tools.pictures__get({count:1}));
        return pair.note;
    "#)).await;
    assert!(result.ends_with("\ndescription"), "{result}");
    let mut direct = h.provider.tool_names.lock().unwrap()[0].clone();
    direct.retain(|name| name != "codemode");
    direct.sort();
    let visible: Vec<String> = serde_json::from_str(result.lines().nth(2).unwrap()).unwrap();
    assert_eq!(visible, direct);
    let msg = h
        .history
        .iter()
        .find(|m| m.tool_call_id.as_deref() == Some("script"))
        .unwrap();
    let paths: Vec<_> = msg
        .images
        .iter()
        .map(|img| img.path.to_str().unwrap())
        .collect();
    assert_eq!(paths, ["0.png", "1.png", "1.png", "0.png"]);
    let result = approved(
        h.engine.approvals(),
        "pictures__get",
        0,
        h.run_script_tool("image(await tools.pictures__get({count:17}))"),
    )
    .await;
    assert!(result.contains("16 images"), "{result}");
    let result = h.run_script_tool("image({type:'image',index:0})").await;
    assert!(result.contains("Unknown tool image"), "{result}");
}

#[tokio::test]
async fn script_tool_waits_for_each_question_without_spending_its_execution_time() {
    let mut h = Harness::new();
    let mut cfg = config(h.root.parent().unwrap().join("private"));
    cfg.limits.deadline_ms = 500;
    h.install_handler(cfg);
    h.prepare_script_tool(
        r#"
        return await Promise.all(["left","right"].map(question => tools.ask_question({question})));
    "#,
    );
    let ask = h.ctx.ask().unwrap();
    let respond = async {
        let mut ids = Vec::new();
        while let Some(event) = h.events.recv().await {
            match event {
                agent_ipc::UiEvent::QuestionAsked {
                    request_id,
                    question,
                    ..
                } => {
                    if ids.is_empty() {
                        tokio::time::sleep(Duration::from_millis(650)).await;
                    } else {
                        assert!(!ask.answer(ids[0], "stale".into()));
                    }
                    assert!(ask.answer(request_id, format!("reply-{question}")));
                    ids.push(request_id);
                    if ids.len() == 2 {
                        break;
                    }
                }
                agent_ipc::UiEvent::ToolCallFinished { name, content, .. }
                    if name == "codemode" =>
                {
                    panic!("script ended before the questions were answered: {content}")
                }
                _ => {}
            }
        }
    };
    let run = h.engine.run_turn(&mut h.io, &mut h.history, "run".into());
    let (outcome, ()) =
        tokio::time::timeout(Duration::from_secs(5), async { tokio::join!(run, respond) })
            .await
            .unwrap();
    outcome.unwrap();
    let answer = h
        .history
        .iter()
        .find(|m| m.tool_call_id.as_deref() == Some("script"))
        .unwrap();
    let content = answer.content.as_deref().unwrap();
    assert!(
        content.contains("reply-left") && content.contains("reply-right"),
        "{content}"
    );
    let spin = tokio::time::timeout(
        Duration::from_secs(4),
        h.run_script_tool(
            r#"
        const pending = tools.ask_question({question:"waiting"});
        await tools.read_private({});
        while (true) {}
    "#,
        ),
    )
    .await
    .unwrap();
    assert!(spin.contains("deadline exceeded"), "{spin}");
}

#[tokio::test]
async fn script_tool_resumes_after_slow_approval_and_runs_a_child_in_the_same_turn() {
    use agent_kernel::tools::registry::ToolVerdict;
    let child = Arc::new(ScriptedProvider::new());
    child.script_text("child finished");
    let mut h = Harness::with_child(Some(child));
    let mut cfg = config(h.root.parent().unwrap().join("private"));
    cfg.limits.deadline_ms = 500;
    h.install_handler(cfg);
    h.engine
        .set_permissions(PermissionGate::from_mode_str("default"));
    h.prepare_script_tool(
        r#"
        await tools.write_private({text:'approved'});
        return await tools.delegate({task:'report status'});
    "#,
    );
    let decision = h.engine.decision_slot();
    let respond = async {
        let mut approvals = 0;
        while let Some(event) = h.events.recv().await {
            match event {
                agent_ipc::UiEvent::ApprovalRequested { request_id, .. } => {
                    approvals += 1;
                    tokio::time::sleep(Duration::from_millis(650)).await;
                    *decision.lock().unwrap() = Some((
                        request_id,
                        ToolVerdict {
                            approved: true,
                            action: None,
                        },
                    ));
                }
                agent_ipc::UiEvent::ToolCallFinished { name, content, .. }
                    if name == "codemode" =>
                {
                    assert!(content.contains("child finished"), "{content}");
                    assert!(approvals > 0);
                    return;
                }
                _ => {}
            }
        }
        panic!("script did not finish");
    };
    let run = h.engine.run_turn(&mut h.io, &mut h.history, "run".into());
    let (outcome, ()) =
        tokio::time::timeout(Duration::from_secs(6), async { tokio::join!(run, respond) })
            .await
            .unwrap();
    outcome.unwrap();
    assert_eq!(
        std::fs::read_to_string(h.root.join("file")).unwrap(),
        "approved"
    );
}

#[tokio::test]
async fn script_tool_preserves_the_parent_deadline_while_waiting_for_a_question() {
    use agent_kernel::code_mode::{CodeModeContext, CodeModeHandler, CodeModeRequest};
    use agent_kernel::invocation::{InvocationStopReason, InvocationTurn};
    let h = Harness::new();
    let call = husk_llm::ToolCall {
        id: "outer".into(),
        name: "codemode".into(),
        arguments: json!({"code": "await tools.ask_question({question:'wait'})"}).to_string(),
    };
    let turn = InvocationTurn::default();
    let mut images = Vec::new();
    let run = h.host.execute(
        CodeModeRequest::parse_script(&call.arguments).unwrap(),
        CodeModeContext {
            engine: &h.engine,
            io: &h.io,
            turn: &turn,
            control_call: &call,
            tool_ctx: &h.ctx,
            parent_identity: None,
            parent_deadline: Some(std::time::Instant::now() + Duration::from_millis(800)),
            request_id: 1,
            remaining_tool_calls: 8,
            images: &mut images,
        },
    );
    let outcome = tokio::time::timeout(Duration::from_secs(4), run)
        .await
        .unwrap();
    assert_eq!(outcome.attempted_calls, 1, "{}", outcome.model_result);
    assert_eq!(
        outcome.stop_reason,
        Some(InvocationStopReason::InvocationDeadline),
        "{}",
        outcome.model_result
    );
    assert!(!h.io.cancel.load(std::sync::atomic::Ordering::Acquire));
}

#[tokio::test]
async fn script_tool_cancel_releases_active_and_queued_questions() {
    let mut h = Harness::new();
    h.prepare_script_tool(
        r#"
        await Promise.all(["a","b"].map(question => tools.ask_question({question})));
    "#,
    );
    let cancel = h.io.cancel.clone();
    let ask = h.ctx.ask().unwrap();
    let interrupt = async {
        while let Some(event) = h.events.recv().await {
            if let agent_ipc::UiEvent::QuestionAsked { request_id, .. } = event {
                cancel.store(true, std::sync::atomic::Ordering::Release);
                return request_id;
            }
        }
        panic!("missing question");
    };
    let run = h.engine.run_turn(&mut h.io, &mut h.history, "run".into());
    let (outcome, id) = tokio::time::timeout(Duration::from_secs(4), async {
        tokio::join!(run, interrupt)
    })
    .await
    .unwrap();
    assert!(outcome.is_err());
    assert!(!ask.answer(id, "late".into()));
    while let Some(event) = h.events.try_recv() {
        assert!(!matches!(event, agent_ipc::UiEvent::QuestionAsked { .. }));
    }
}

#[tokio::test]
async fn script_tool_cannot_bypass_human_refusal_or_cancel_the_turn() {
    use agent_kernel::tools::registry::ToolVerdict;
    let mut h = Harness::new();
    h.engine
        .set_permissions(PermissionGate::from_mode_str("default"));
    h.prepare_script_tool(
        "try { await tools.write_private({text:'denied'}) } catch {} return 'ignored';",
    );
    let decision = h.engine.decision_slot();
    let respond = async {
        while let Some(event) = h.events.recv().await {
            if let agent_ipc::UiEvent::ApprovalRequested { request_id, .. } = event {
                *decision.lock().unwrap() = Some((request_id, ToolVerdict::default()));
                return;
            }
        }
    };
    let run = h.engine.run_turn(&mut h.io, &mut h.history, "run".into());
    let (outcome, ()) = tokio::time::timeout(Duration::from_secs(12), async {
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
    let output = h
        .history
        .iter()
        .find(|m| m.tool_call_id.as_deref() == Some("script"))
        .unwrap();
    assert_eq!(output.is_error, Some(true));
    assert!(output.content.as_deref().unwrap().contains("UserRejected"));
}

#[tokio::test]
async fn script_tool_cancel_stops_worker_without_publication() {
    let mut h = Harness::new();
    h.prepare_script_tool("await tools.read_private({}); while (true) {}");
    let cancel = h.io.cancel.clone();
    let interrupt = async {
        while let Some(event) = h.events.recv().await {
            if matches!(event, agent_ipc::UiEvent::ToolCallFinished { name, .. } if name=="read_private")
            {
                cancel.store(true, std::sync::atomic::Ordering::Release);
                break;
            }
        }
    };
    let run = h.engine.run_turn(&mut h.io, &mut h.history, "run".into());
    let (outcome, ()) = tokio::time::timeout(Duration::from_secs(4), async {
        tokio::join!(run, interrupt)
    })
    .await
    .unwrap();
    assert!(outcome.is_err());
    assert!(!h.host.has_unresolved_view());
    assert_eq!(snapshots(&h), 0);
}

#[tokio::test]
async fn script_tool_checks_effects_without_requiring_text() {
    let mut h = Harness::new();
    for code in ["void 0", "text('  '); console.log(' ')", "exit()"] {
        let result = h.run_script_tool(code).await;
        assert!(result.starts_with("Script failed\n"), "{result}");
        assert!(result.contains("No observable result"), "{result}");
    }
    for code in [
        "store('count', 0)",
        "return load('count')",
        "await tools.read_private({})",
        "return false",
        "console.log('ok')",
        "text('/* archived program */')",
    ] {
        let result = h.run_script_tool(code).await;
        assert!(result.starts_with("Script completed\n"), "{result}");
    }
}

#[tokio::test]
async fn script_tool_combines_empty_vm_and_rejected_input_in_one_turn() {
    let mut h = Harness::new();
    h.engine.set_strategy(EngineStrategy::ReAct);
    h.engine.enable_script_tool(true);
    for (id, code) in [("vm", "void 0"), ("archive", "/* archived program */")] {
        h.provider.push_script(vec![
            StreamChunk::ToolCallDelta {
                slot: 0,
                id: Some(id.into()),
                name: Some("codemode".into()),
                args_delta: json!({"code": code}).to_string(),
            },
            StreamChunk::Done {
                prompt_tokens: None,
                completion_tokens: None,
                cached_tokens: None,
            },
        ]);
    }
    h.provider.script_text("finished");
    let turn = h
        .engine
        .run_turn(&mut h.io, &mut h.history, "run".into())
        .await
        .unwrap();
    assert_eq!(turn.tool_calls_run, 0);
    let results: Vec<_> = h
        .history
        .iter()
        .filter(|m| m.tool_call_id.is_some())
        .collect();
    assert_eq!(results.len(), 2);
    assert!(results.iter().all(|m| m.is_error == Some(true)));
    assert!(results[0]
        .content
        .as_deref()
        .unwrap()
        .contains("No observable result"));
    assert!(results[1]
        .content
        .as_deref()
        .unwrap()
        .contains("fresh executable"));
    let names = h.provider.tool_names.lock().unwrap();
    assert!(names[1].iter().any(|name| name == "codemode"));
    assert!(!names[2].iter().any(|name| name == "codemode"));
    assert!(names[2].iter().any(|name| name == "read_private"));
}

#[tokio::test]
#[ignore = "requires locally installed Node and Rust toolchains"]
async fn native_process_resolves_local_toolchain_names() {
    let tools = [
        ("node", &["-e", "console.log(6*7)"][..], "42"),
        ("rustc", &["-V"][..], "rustc "),
        ("cargo", &["-V"][..], "cargo "),
    ];
    let code = r#"
        for (const [program, args, prefix] of params) {
            const run = await process.run({program, args});
            if (run.exitCode !== 0 || !run.stdout.startsWith(prefix))
                throw Error(program + ' ' + JSON.stringify(run));
        }
        return 'ok';
    "#;
    // First launch of a newly installed toolchain can take seconds on macOS.
    // Check each cold start under the original deadline, then also require
    // all three tools and approvals in a single execution with the same limit.
    for batch in tools.chunks(1).chain(std::iter::once(tools.as_slice())) {
        let mut h = Harness::new();
        h.engine
            .set_permissions(PermissionGate::from_mode_str("default"));
        let result = approved(
            h.engine.approvals(),
            "process.run",
            batch.len(),
            h.run(code, json!(batch)),
        )
        .await;
        assert_eq!(result["invocation"], "completed", "{batch:?}: {result}");
        assert_eq!(result["attempted_calls"], batch.len(), "{batch:?}");
    }
}

husk_store::isolate_test_storage!();
