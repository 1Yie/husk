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
    permissions::PermissionGate,
    tools::registry::{ToolClass, ToolCtx, ToolRegistry, ToolResult, ToolSpec},
};
use agent_sandbox::spawn::{ExecutionKind, IsolatedSpawn, MemoryEnforcement};
use agent_testkit::ScriptedProvider;
use husk_host::code_mode::{HostCodeModeConfig, HostCodeModeHandler};
use husk_llm::{ChatMessage, StreamChunk};
use husk_store::{SessionMeta, SessionStore};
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
        limits: agent_code_mode::CodeModeLimits {
            max_tool_calls: 8,
            max_pending: 8,
            ..Default::default()
        },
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
    grants: Arc<LinkedRoots>,
}

impl Harness {
    fn restart_handler(&mut self) {
        self.install_handler(config(self.root.parent().unwrap().join("private")));
    }

    fn install_handler(&mut self, config: HostCodeModeConfig) {
        let host =
            Arc::new(HostCodeModeHandler::new(config, self.store.clone(), 1, &self.ctx).unwrap());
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
                .with_parent_gate(Arc::new(std::sync::RwLock::new(gate))),
            );
            registry.register(agent_kernel::tools::delegate::spec());
        }
        husk_coding::tracker::WriteTracker::new(husk_context::TrackingMode::AgentOnly)
            .install(&mut ctx);
        let ctx = Arc::new(ctx);
        let host =
            Arc::new(HostCodeModeHandler::new(config(storage), store.clone(), 1, &ctx).unwrap());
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
            grants,
        }
    }
}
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

#[test]
fn unused_handler_does_not_wait_for_the_session_writer_on_drop() {
    let h = Harness::new();
    let base = h.root.parent().unwrap();
    let handler =
        HostCodeModeHandler::new(config(base.join("private")), h.store.clone(), 1, &h.ctx).unwrap();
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
        HostCodeModeHandler::new(config, h.store.clone(), 1, &h.ctx)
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
    let runtime = husk_host::runtime::installed_code_mode_runtime(&paths).unwrap();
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
        assert_eq!(
            names
                .iter()
                .filter(|name| name.as_str() == "codemode")
                .count(),
            1
        );
        assert!(!names.iter().any(|name| name == "code_mode"));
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

fn snapshots(h: &Harness) -> usize {
    std::fs::read_dir(h.root.parent().unwrap().join("private"))
        .unwrap()
        .map(Result::unwrap)
        .filter(|entry| entry.path().is_dir())
        .count()
}

impl Harness {
    fn prepare_script_tool(&mut self, code: &str) {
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
async fn retired_protocol_cannot_launch_a_worker_or_touch_files() {
    let h = Harness::new();
    use agent_kernel::code_mode::{CodeModeContext, CodeModeHandler, CodeModeRequest};
    let call = husk_llm::ToolCall {
        id: "legacy".into(),
        name: "code_mode".into(),
        arguments: json!({"code":"await tools.write_private({text:'unexpected'})"}).to_string(),
    };
    let outcome = h
        .host
        .execute(
            CodeModeRequest::parse_script(&call.arguments).unwrap(),
            CodeModeContext {
                engine: &h.engine,
                io: &h.io,
                turn: &Default::default(),
                control_call: &call,
                tool_ctx: &h.ctx,
                parent_identity: None,
                parent_deadline: None,
                request_id: 1,
                remaining_tool_calls: 8,
                images: &mut Vec::new(),
            },
        )
        .await;
    assert!(outcome.is_error);
    assert_eq!(outcome.attempted_calls, 0);
    assert_eq!(outcome.model_result, "Only codemode is supported");
    assert_eq!(
        std::fs::read_to_string(h.root.join("file")).unwrap(),
        "original"
    );
    assert!(h.store.execution_view_control(1).unwrap().is_none());
    assert_eq!(snapshots(&h), 0);
}
