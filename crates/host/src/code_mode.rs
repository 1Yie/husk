//! Single tools-only JavaScript runtime for Husk.
mod recovery;
use recovery::SessionState;
use std::{
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};

use agent_capabilities::WorkspaceCtx;
mod script;
pub use script::tools_only_source;

use agent_code_mode::{
    BridgeRequestContext, CodeModeError, CodeModeLimits, ErrorKind, ExecutionEvent,
    ExecutionObserver, ProcessEndpoint, SchemaBudget, ToolBridge, WorkerProcess,
};
use agent_kernel::{
    code_mode::{CodeModeContext, CodeModeHandler, CodeModeOutcome, CodeModeRequest},
    engine::EngineIo,
    invocation::{
        InvocationGateway, InvocationMetadata, InvocationOutcome, InvocationRequest,
        InvocationStopReason,
    },
    tools::registry::ToolCtx,
};
use agent_sandbox::{
    process::ManagedChild,
    snapshot::WorkerScope,
    spawn::{spawn_isolated, ExecutionKind, IsolatedSpawn, MemoryEnforcement},
};
use anyhow::{bail, Context, Result};
use async_trait::async_trait;
use futures::{stream::FuturesUnordered, FutureExt, StreamExt};
use husk_llm::types::ToolCall;
use husk_store::SessionStore;
use serde_json::{json, Value};
use tokio::sync::{mpsc, oneshot, Mutex as AsyncMutex};

/// Trusted launch grants. The application locates its installed worker and runtime.
#[derive(Clone, Debug)]
pub struct HostCodeModeConfig {
    /// Only set by the profile installer. External runtimes remain disjoint.
    pub installation: Option<crate::runtime::InstalledRuntime>,
    pub worker: IsolatedSpawn,
    pub storage_root: PathBuf,
    pub limits: CodeModeLimits,
}

/// Expected compatibility failure. Expose a stable reason without sending
/// private filesystem paths or raw OS errors to the conversation.
#[derive(Debug)]
pub(crate) struct RuntimePathConflict(&'static str);

impl std::fmt::Display for RuntimePathConflict {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}

impl std::error::Error for RuntimePathConflict {}

impl HostCodeModeConfig {
    fn validate(&self, ctx: &ToolCtx) -> Result<()> {
        self.limits
            .validate()
            .map_err(|e| anyhow::anyhow!(e.message))?;
        if !self.storage_root.is_absolute()
            || !self.storage_root.is_dir()
            || !self.worker.executable.is_absolute()
            || !self.worker.executable.is_file()
        {
            bail!("Code Mode requires an existing absolute private storage directory and worker");
        }
        if self.worker.kind != ExecutionKind::Worker
            || self.worker.root.is_some()
            || self.worker.tool_policy.is_some()
            || !self.worker.args.is_empty()
            || !self.worker.env.is_empty()
            || self.worker.max_memory_bytes < self.limits.memory_bytes as u64
            || self.worker.max_processes == 0
        {
            bail!("invalid Code Mode worker grants or limits");
        }
        #[cfg(target_os = "macos")]
        if self.worker.memory_enforcement != MemoryEnforcement::MonitoredRss
            || self.worker.max_processes != 1
        {
            bail!("macOS requires monitored RSS, a VM heap limit and one worker process");
        }
        #[cfg(not(target_os = "macos"))]
        if self.worker.memory_enforcement != MemoryEnforcement::OsHard {
            bail!("Code Mode requires OS-hard worker memory enforcement");
        }
        #[cfg(target_os = "linux")]
        if self.worker.linux_launcher.is_none() || self.worker.linux_cgroup_parent.is_none() {
            bail!("Linux Code Mode requires an explicit trusted launcher and delegated cgroup");
        }
        let storage = self.storage_root.canonicalize()?;
        let roots = ctx.linked_roots();
        if let Some(installation) = &self.installation {
            installation.verify_paths(self)?;
        }
        for source in std::iter::once(ctx.root()?).chain(roots.iter().map(|r| r.path.as_path())) {
            let source = source.canonicalize()?;
            // The standard script VM gets an empty directory and a host tool
            // bridge. It never mounts or copies the containing workspace.
            // Only an installed pair can be nested, never arbitrary grants,
            // storage itself as a workspace, or any workspace snapshot.
            let nested = self.installation.is_some()
                && storage
                    .parent()
                    .is_some_and(|data| data.starts_with(&source));
            let binaries = std::iter::once(&self.worker.executable)
                .chain(&self.worker.linux_launcher)
                .map(|path| (path, nested));
            let grants = self
                .worker
                .read_only
                .iter()
                .chain(&self.worker.linux_cgroup_parent)
                .map(|path| (path, false));
            for (grant, staged) in binaries.chain(grants) {
                if !grant.is_absolute() {
                    bail!("worker runtime grants must be absolute");
                }
                let grant = grant.canonicalize()?;
                if overlaps(&storage, &grant) || (!staged && overlaps(&source, &grant)) {
                    bail!(RuntimePathConflict(
                        "worker runtime grants overlap a workspace or private storage",
                    ));
                }
            }
            if !nested && overlaps(&source, &storage) {
                bail!(RuntimePathConflict(
                    "Code Mode storage must be outside every workspace root",
                ));
            }
        }
        // Preparation also checks private-directory ownership and permissions.
        drop(WorkerScope::prepare(&self.storage_root)?);
        Ok(())
    }

    fn spawn_worker(&self, scope: WorkerScope) -> Result<agent_sandbox::spawn::SandboxedChild> {
        let mut worker = self.worker.clone();
        worker.args.push("--tools-only".into());
        // The same staged binaries serve all sessions, even sessions whose
        // own workspace doesn't contain the profile.
        if let Some(installation) = &self.installation {
            installation.verify_executables()?;
        }
        spawn_isolated(scope, &worker)
    }

    fn effective_limits(
        &self,
        request: &CodeModeRequest,
        remaining: usize,
    ) -> Result<CodeModeLimits> {
        let mut value = serde_json::to_value(&self.limits)?;
        if let Some(requested) = &request.limits {
            for (key, requested) in requested {
                let ceiling = value
                    .get_mut(key)
                    .with_context(|| format!("unknown Code Mode limit {key}"))?;
                let requested = requested
                    .as_u64()
                    .context("limits require positive integers")?;
                *ceiling = json!(requested.min(ceiling.as_u64().unwrap()));
            }
        }
        let mut limits: CodeModeLimits = serde_json::from_value(value)?;
        limits.max_tool_calls = limits.max_tool_calls.min(remaining);
        limits.max_pending = limits.max_pending.min(limits.max_tool_calls);
        limits.max_concurrent = limits.max_concurrent.min(limits.max_pending);
        limits.validate().map_err(|e| anyhow::anyhow!(e.message))?;
        Ok(limits)
    }
}

fn overlaps(a: &std::path::Path, b: &std::path::Path) -> bool {
    a.starts_with(b) || b.starts_with(a)
}

pub use husk_ipc::execution::{ExecutionStrategy, UserPublicationDecision};

#[derive(Debug)]
pub enum HostExecutionAction {
    Status,
    InstallRuntime(HostCodeModeConfig),
    SetScriptTool(bool),
    Resolve {
        view_id: String,
        revision: u64,
        decision: UserPublicationDecision,
    },
}

/// This message has no deserializable UiCommand representation.
#[derive(Debug)]
pub struct HostExecutionRequest {
    pub root: String,
    pub session_id: i64,
    pub action: HostExecutionAction,
    reply: Mutex<Option<oneshot::Sender<std::result::Result<Value, String>>>>,
}

impl HostExecutionRequest {
    pub fn new(
        root: String,
        session_id: i64,
        action: HostExecutionAction,
    ) -> (
        Arc<Self>,
        oneshot::Receiver<std::result::Result<Value, String>>,
    ) {
        let (tx, rx) = oneshot::channel();
        (
            Arc::new(Self {
                root,
                session_id,
                action,
                reply: Mutex::new(Some(tx)),
            }),
            rx,
        )
    }
    pub(crate) fn complete(&self, result: std::result::Result<Value, String>) {
        if let Some(reply) = self.reply.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let _ = reply.send(result);
        }
    }
}

pub struct HostCodeModeHandler {
    config: HostCodeModeConfig,
    store: Arc<SessionStore>,
    session_id: i64,
    schema_budget: SchemaBudget,
    state: AsyncMutex<SessionState>,
}
impl HostCodeModeHandler {
    pub fn new(
        config: HostCodeModeConfig,
        store: Arc<SessionStore>,
        session_id: i64,
        ctx: &ToolCtx,
    ) -> Result<Self> {
        config.validate(ctx)?;
        if !store.is_durable() {
            bail!("Code Mode requires an actual durable session database");
        }
        // Verify that the persistent session exists before enabling execution.
        store
            .meta(session_id)
            .context("Code Mode requires a persisted session")?;
        let schema_budget = SchemaBudget::new(config.limits.max_concurrent)
            .map_err(|e| anyhow::anyhow!(e.message))?;

        let state = AsyncMutex::new(SessionState::restore(
            &store,
            session_id,
            &config.storage_root,
        ));
        Ok(Self {
            config,
            store,
            session_id,
            schema_budget,
            state,
        })
    }
}
#[async_trait]
impl CodeModeHandler for HostCodeModeHandler {
    async fn execute(&self, request: CodeModeRequest, ctx: CodeModeContext<'_>) -> CodeModeOutcome {
        if ctx.control_call.name == agent_kernel::code_mode::SCRIPT_TOOL_NAME {
            return self.execute_script(request, ctx).await;
        }

        CodeModeOutcome {
            is_error: true,
            empty_program: false,
            attempted_calls: 0,
            stop_reason: None,
            model_result: "Only codemode is supported".into(),
        }
    }
}
async fn wait_cancel(cancel: Option<Arc<AtomicBool>>) {
    loop {
        if cancel.as_ref().is_some_and(|c| c.load(Ordering::Acquire)) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

fn tool_error(message: &str) -> CodeModeError {
    CodeModeError::new(ErrorKind::Tool, message)
}

#[derive(Default)]
struct Accounting {
    attempted: usize,
    stop_reason: Option<InvocationStopReason>,
}
struct BridgeCall {
    request: InvocationRequest,
    reply: oneshot::Sender<Result<Value, CodeModeError>>,
}

struct GatewayBridge<'a, 'engine> {
    gateway: &'a InvocationGateway<'engine>,
    tx: mpsc::UnboundedSender<BridgeCall>,
    observer: &'a StopObserver,
}

#[async_trait]
impl ToolBridge for GatewayBridge<'_, '_> {
    async fn list(&self, _: &BridgeRequestContext, cursor: Value) -> Result<Value, CodeModeError> {
        let offset = if cursor.is_null() {
            0
        } else {
            cursor
                .as_u64()
                .and_then(|v| usize::try_from(v).ok())
                .ok_or_else(|| tool_error("invalid cursor"))?
        };
        let tools = self
            .gateway
            .list()
            .map_err(|_| tool_error("tool discovery is unavailable"))?;
        let next = (offset.saturating_add(32) < tools.len()).then_some(offset.saturating_add(32));
        Ok(
            json!({"tools": tools.iter().skip(offset).take(32).map(|t| json!({
            "name":t.name,"description":t.description,"readonly":t.readonly})).collect::<Vec<_>>(),
            "next_cursor":next}),
        )
    }

    async fn describe(
        &self,
        context: &BridgeRequestContext,
        name: &str,
    ) -> Result<Value, CodeModeError> {
        let tool = if context.operation() == agent_code_mode::BridgeOperation::Call {
            self.gateway.describe_for_dispatch(name)
        } else {
            self.gateway.describe(name)
        }
        .map_err(|_| tool_error("tool is unavailable"))?;
        Ok(
            json!({"name": tool.metadata.name,"description":tool.metadata.description,
            "input_schema":tool.parameters,"readonly":tool.metadata.readonly}),
        )
    }

    async fn call(
        &self,
        context: &BridgeRequestContext,
        name: &str,
        args: Value,
    ) -> Result<Value, CodeModeError> {
        if !self.observer.accepting.load(Ordering::Acquire) {
            return Err(tool_error("execution admission is closed"));
        }
        let (tx, rx) = oneshot::channel();
        let id = format!("{}:{}", self.observer.execution_id, context.request_id());
        self.tx
            .send(BridgeCall {
                request: InvocationRequest {
                    call: ToolCall {
                        id: id.clone(),
                        name: name.into(),
                        arguments: args.to_string(),
                    },
                    metadata: InvocationMetadata {
                        invocation_id: id,
                        ..Default::default()
                    },
                    observation_only: false,
                    rejection: None,
                },
                reply: tx,
            })
            .map_err(|_| tool_error("execution admission is closed"))?;
        rx.await
            .map_err(|_| tool_error("gateway drain remains pending"))?
    }

    async fn native(
        &self,
        _: &BridgeRequestContext,
        _: agent_code_mode::NativeRequest,
    ) -> Result<Value, CodeModeError> {
        Err(tool_error("Native operations are unavailable"))
    }
}
struct StopObserver {
    execution_id: String,
    cancel: Arc<AtomicBool>,
    accepting: AtomicBool,
}

impl StopObserver {
    fn cancel(&self) {
        self.cancel.store(true, Ordering::Release);
    }
}
fn clip_text(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_owned();
    }
    let mut end = max;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].to_owned()
}

impl ExecutionObserver for StopObserver {
    fn on_event(&self, event: ExecutionEvent<'_>) {
        if let ExecutionEvent::Stopping(_) = event {
            self.accepting.store(false, Ordering::Release);
            self.cancel();
        }
    }
}
struct IsolatedWorker {
    child: Arc<AsyncMutex<ManagedChild>>,
    /// Set without the child mutex. `wait` holds that mutex for the whole
    /// run, so `try_lock` in `start_kill` always failed and the process lived
    /// on after the turn was marked interrupted.
    kill: Option<Arc<AtomicBool>>,
}

#[async_trait]
impl WorkerProcess for IsolatedWorker {
    async fn wait(&mut self) -> Result<(), CodeModeError> {
        let status = self.child.lock().await.wait().await.map_err(|_| {
            CodeModeError::new(ErrorKind::WorkerCrash, "worker cleanup was not confirmed")
        })?;
        if status.success() {
            Ok(())
        } else {
            Err(CodeModeError::new(
                ErrorKind::WorkerCrash,
                "worker exited unsuccessfully",
            ))
        }
    }

    fn start_kill(&mut self) -> std::io::Result<()> {
        if let Some(kill) = &self.kill {
            kill.store(true, Ordering::Release);
            return Ok(());
        }
        self.child
            .try_lock()
            .map_err(|_| std::io::Error::other("worker supervisor is still active"))?
            .start_kill()
    }
}
