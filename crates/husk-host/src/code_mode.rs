//! Host-owned Code Mode execution, durable audit and session publication.

use std::{
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex, RwLock, Weak,
    },
    time::{Duration, Instant},
};

use agent_capabilities::WorkspaceCtx;
use agent_code_mode::{
    BridgeRequestContext, CodeModeError, CodeModeLimits, ControllerStopCause, ErrorKind,
    ExecutionEvent, ExecutionObserver, ProcessEndpoint, SchemaBudget, ToolBridge, WorkerProcess,
};
use agent_kernel::{
    code_mode::{
        CodeModeContext, CodeModeHandler, CodeModeOutcome, CodeModeRequest, EngineStrategy,
    },
    engine::{EngineIo, PluginHandle},
    hooks::HookChain,
    invocation::{
        AuditSink, InvocationAudit, InvocationEffect, InvocationGateway, InvocationMetadata,
        InvocationOutcome, InvocationRequest, InvocationStart, InvocationStopReason,
    },
    invocation_scope::{InvocationIdentity, InvocationScope, ScopedChildServices},
    tools::registry::{ToolContext, ToolCtx},
};
use agent_llm::types::ToolCall;
use agent_sandbox::{
    process::ManagedChild,
    snapshot::{
        RetainedRoot, RetainedSnapshot, SnapshotBudget, SnapshotPreference, SnapshotState,
        WorkerScope,
    },
    spawn::{spawn_isolated, ExecutionKind, IsolatedSpawn, MemoryEnforcement},
};
use agent_store::{
    ExecutionLimits, ExecutionScope, ExecutionStatus, ExecutionViewAuthority, ExecutionViewControl,
    ExecutionViewPhase, NativePath, SessionStore,
};
use anyhow::{bail, Context, Result};
use async_trait::async_trait;
use futures::{stream::FuturesUnordered, FutureExt, StreamExt};
use serde_json::{json, Value};
use tokio::sync::{mpsc, oneshot, Mutex as AsyncMutex};

use crate::execution_view::{PublicationApproval, SessionExecutionView};

/// Trusted launch grants. The application locates its installed worker and runtime.
#[derive(Clone, Debug)]
pub struct HostCodeModeConfig {
    pub worker: IsolatedSpawn,
    pub storage_root: PathBuf,
    pub snapshot_budget: SnapshotBudget,
    pub snapshot_preference: SnapshotPreference,
    pub limits: CodeModeLimits,
    pub audit_limits: ExecutionLimits,
    pub drain_timeout: Duration,
}

impl HostCodeModeConfig {
    fn validate(&self, ctx: &ToolCtx) -> Result<()> {
        self.limits
            .validate()
            .map_err(|e| anyhow::anyhow!(e.message))?;
        self.audit_limits.validate()?;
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
            || self.drain_timeout.is_zero()
            || self.drain_timeout > Duration::from_secs(10)
        {
            bail!("invalid Code Mode worker grants, limits or drain timeout");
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
        let mut sources = vec![ctx.root()?.canonicalize()?];
        sources.extend(ctx.linked_roots().iter().map(|r| r.path.clone()));
        let storage = self.storage_root.canonicalize()?;
        for source in sources {
            let source = source.canonicalize()?;
            for grant in std::iter::once(&self.worker.executable).chain(&self.worker.read_only) {
                if !grant.is_absolute() {
                    bail!("worker runtime grants must be absolute");
                }
                let grant = grant.canonicalize()?;
                if overlaps(&source, &grant) || overlaps(&storage, &grant) {
                    bail!("worker runtime grants overlap a workspace or private storage");
                }
            }
            if overlaps(&source, &storage) {
                bail!("Code Mode storage must be outside every workspace root");
            }
        }
        // Preparation also checks private-directory ownership and permissions.
        drop(WorkerScope::prepare(&self.storage_root)?);
        Ok(())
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

#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UserPublicationDecision {
    Publish,
    Discard,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExecutionStrategy {
    React,
    CodeMode,
}

impl ExecutionStrategy {
    pub fn parse(value: &str) -> Result<Self> {
        match value {
            "react" => Ok(Self::React),
            "code_mode" => Ok(Self::CodeMode),
            _ => bail!("unknown execution_strategy: {value}"),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::React => "react",
            Self::CodeMode => "code_mode",
        }
    }
}

#[derive(Debug)]
pub enum HostExecutionAction {
    Status,
    InstallRuntime(HostCodeModeConfig),
    SetStrategy(ExecutionStrategy),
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

struct SessionState {
    view: Option<SessionExecutionView>,
    pending: Option<PendingExecution>,
    view_id: Option<String>,
    revision: u64,
}

struct PendingExecution {
    scope: Option<Arc<InvocationScope>>,
    audit: Arc<ExecutionAudit>,
    worker: Option<Arc<AsyncMutex<ManagedChild>>>,
    reaped: Arc<AtomicBool>,
}

struct BorrowedView {
    view_id: String,
    lease: Weak<agent_sandbox::snapshot::SnapshotLease>,
    decision: Arc<AtomicBool>,
    config: HostCodeModeConfig,
    store: Arc<SessionStore>,
    session_id: i64,
    hooks: HookChain,
    plugins: Option<PluginHandle>,
}

impl BorrowedView {
    fn check(&self, ctx: &ToolCtx) -> Result<()> {
        let lease = ctx
            .workspace_lease()
            .context("child requires a prepared workspace lease")?;
        let expected = self
            .lease
            .upgrade()
            .context("parent workspace lease expired")?;
        if !Arc::ptr_eq(&lease, &expected) {
            bail!("child workspace lease does not match the parent private view");
        }
        Ok(())
    }
}

/// Build fresh child execution services from the current invocation's trusted view.
pub fn scoped_child_services(
    parent: &ToolCtx,
    child: &mut ToolCtx,
) -> Result<ScopedChildServices, String> {
    let borrowed = parent
        .service::<BorrowedView>()
        .ok_or("scoped Code Mode delegation requires a borrowed private view")?;
    borrowed
        .check(parent)
        .and_then(|_| borrowed.check(child))
        .map_err(|e| e.to_string())?;
    let mut handler = HostCodeModeHandler::create(
        borrowed.config.clone(),
        borrowed.store.clone(),
        borrowed.session_id,
        child,
        borrowed.hooks.clone(),
        borrowed.plugins.clone(),
        false,
    )
    .map_err(|e| e.to_string())?;
    handler.borrowed = Some(borrowed.clone());
    Ok(ScopedChildServices {
        hooks: borrowed.hooks.clone(),
        plugins: borrowed.plugins.clone(),
        strategy: EngineStrategy::CodeMode,
        code_mode_handler: Some(Arc::new(handler)),
        max_code_mode_tool_calls: Some(borrowed.config.limits.max_tool_calls),
    })
}

/// Install the same instance on one Engine only; its private view belongs to one session.
pub struct HostCodeModeHandler {
    config: HostCodeModeConfig,
    store: Arc<SessionStore>,
    session_id: i64,
    hooks: RwLock<HookChain>,
    plugins: Option<PluginHandle>,
    schema_budget: SchemaBudget,
    state: AsyncMutex<SessionState>,
    borrowed: Option<Arc<BorrowedView>>,
}

impl HostCodeModeHandler {
    pub fn new(
        config: HostCodeModeConfig,
        store: Arc<SessionStore>,
        session_id: i64,
        ctx: &ToolCtx,
        hooks: HookChain,
        plugins: Option<PluginHandle>,
    ) -> Result<Self> {
        Self::create(config, store, session_id, ctx, hooks, plugins, true)
    }

    fn create(
        config: HostCodeModeConfig,
        store: Arc<SessionStore>,
        session_id: i64,
        ctx: &ToolCtx,
        hooks: HookChain,
        plugins: Option<PluginHandle>,
        restore: bool,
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
        let restored = if restore {
            restore_retained_view(&store, session_id)
        } else {
            RestoredView {
                view: None,
                view_id: None,
                revision: 0,
            }
        };
        Ok(Self {
            config,
            store,
            session_id,
            hooks: RwLock::new(hooks),
            plugins,
            schema_budget,
            borrowed: None,
            state: AsyncMutex::new(SessionState {
                view: restored.view,
                pending: None,
                view_id: restored.view_id,
                revision: restored.revision,
            }),
        })
    }

    pub(crate) fn set_hooks(&self, hooks: HookChain) {
        *self.hooks.write().unwrap_or_else(|e| e.into_inner()) = hooks;
    }

    pub fn has_unresolved_view(&self) -> bool {
        self.state
            .try_lock()
            .map_or(true, |s| s.view.is_some() || s.pending.is_some())
    }

    pub async fn status(&self, ctx: &ToolCtx) -> Result<Value> {
        let state = self.state.lock().await;
        let blockers = match &state.view {
            Some(view) => pending_publication(view, ctx).await?,
            None => json!({"publication":"none"}),
        };
        Ok(json!({"session_id":self.session_id,"root":ctx.root()?,
            "view_id":state.view_id,"revision":state.revision,"view":blockers,
            "requires_user_decision":state.view.as_ref().is_some_and(|v|v.requires_publication_decision()),
            "drain_pending":state.pending.is_some(),
            "audit_error":state.pending.as_ref().and_then(|p|p.audit.error()),
            "worker_reaped":state.pending.as_ref().map(|p|p.reaped.load(Ordering::Acquire))}))
    }

    /// Trusted application action; never registered as a guest tool.
    pub async fn resolve(
        &self,
        ctx: &ToolCtx,
        view_id: &str,
        revision: u64,
        decision: UserPublicationDecision,
    ) -> Result<Value> {
        let mut state = self.state.lock().await;
        if state.view_id.as_deref() != Some(view_id) || state.revision != revision {
            bail!("private view changed; refresh its identity and revision");
        }
        if state.pending.is_some() {
            bail!("execution drain or durable audit remains pending");
        }
        let Some(view) = state.view.as_mut() else {
            return Ok(json!({"publication": "none"}));
        };
        if view.try_seal()?.is_none() {
            return pending_publication(view, ctx).await;
        }
        match decision {
            UserPublicationDecision::Publish => {
                let report = view.publish(ctx, PublicationApproval::UserDecision, || false)?;
                let result = publication_report(view, &report);
                if view.state() == SnapshotState::Published {
                    state.view.take();
                    state.view_id.take();
                }
                state.revision += 1;
                Ok(result)
            }
            UserPublicationDecision::Discard => {
                state.view.take().unwrap().rollback()?;
                state.view_id.take();
                state.revision += 1;
                Ok(json!({"publication": "discarded"}))
            }
        }
    }

    async fn execute_inner(
        &self,
        ctx: CodeModeContext<'_>,
        request: CodeModeRequest,
        accounting: &mut Accounting,
    ) -> Result<CodeModeOutcome> {
        use agent_ipc::code_mode::CodeModePhase;
        let mut state = self.state.lock().await;
        if state.pending.is_some() {
            bail!("Code Mode is blocked by pending execution drain or durable audit");
        }
        self.config.validate(ctx.tool_ctx)?;
        let limits = self
            .config
            .effective_limits(&request, ctx.remaining_tool_calls)?;
        // JSON is parsed as data inside the function; it cannot escape into source.
        let encoded = serde_json::to_string(&serde_json::to_string(&request.params)?)?;
        let source = format!("const params = JSON.parse({encoded});\n{}", request.code);
        if source.len() > limits.max_source_bytes {
            bail!("Code Mode source and serialized params exceed the source budget");
        }
        let mut random = [0; 16];
        getrandom::fill(&mut random).context("allocate execution identity")?;
        let execution_id = random
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>();
        let audit = Arc::new(ExecutionAudit::begin(
            self.store.clone(),
            self.session_id,
            execution_id.clone(),
            ctx.parent_identity
                .map_or("main", |identity| identity.agent_id.as_str())
                .to_owned(),
            &self.config.audit_limits,
        )?);
        if let Some(borrowed) = &self.borrowed {
            borrowed.check(ctx.tool_ctx)?;
            audit.event(&json!({
                "phase": "borrowed_view", "view_id": borrowed.view_id,
                "child_id": ctx.tool_ctx.service::<agent_kernel::tools::delegate::ChildIdentity>()
                    .context("borrowed Code Mode requires a child identity")?.id,
                "control_call_id": ctx.control_call.id,
            }))?;
        } else if state.view.is_none() {
            state.view = Some(SessionExecutionView::prepare(
                ctx.tool_ctx,
                &self.config.storage_root,
                self.config.snapshot_budget,
                self.config.snapshot_preference,
            )?);
            state.view_id = Some(execution_id.clone());
        }
        if self.borrowed.is_none() {
            state
                .view
                .as_mut()
                .context("owned Code Mode has no execution view")?
                .admit_linked(ctx.tool_ctx)?;
        }
        state.revision += 1;
        let scope = if self.borrowed.is_some() {
            None
        } else {
            let view = state.view.as_ref().unwrap();
            let mut bound =
                view.bind(ctx.tool_ctx.with_cancel(Arc::new(AtomicBool::new(false))))?;
            let lease = bound
                .workspace_lease()
                .context("prepared view lease missing")?;
            bound.ext.insert_shared(Arc::new(BorrowedView {
                view_id: state.view_id.clone().unwrap(),
                lease: Arc::downgrade(&lease),
                decision: view.decision_flag(),
                config: self.config.clone(),
                store: self.store.clone(),
                session_id: self.session_id,
                hooks: self.hooks.read().unwrap_or_else(|e| e.into_inner()).clone(),
                plugins: self.plugins.clone(),
            }));
            Some(Arc::new(InvocationScope::new(
                Arc::new(bound),
                InvocationIdentity {
                    execution_id: execution_id.clone(),
                    agent_id: "main".into(),
                    session_id: self.session_id.to_string(),
                    trace_id: None,
                    parent_call_id: Some(ctx.control_call.id.clone()),
                },
                self.hooks.read().unwrap_or_else(|e| e.into_inner()).clone(),
                self.plugins.clone(),
                Some(audit.clone()),
                Some(ctx.parent_deadline.map_or(
                    Instant::now() + Duration::from_millis(limits.deadline_ms),
                    |parent| parent.min(Instant::now() + Duration::from_millis(limits.deadline_ms)),
                )),
            )))
        };
        let reaped = Arc::new(AtomicBool::new(false));
        state.pending = Some(PendingExecution {
            scope: scope.clone(),
            audit: audit.clone(),
            worker: None,
            reaped: reaped.clone(),
        });
        audit.artifact(
            "program",
            &json!({"code": request.code, "params": request.params}),
        )?;
        let launch_view = if let Some(borrowed) = &self.borrowed {
            Some(borrowed.view_id.clone())
        } else {
            state.view_id.clone()
        };
        if let Some(view_id) = &launch_view {
            begin_launch_intent(&self.store, self.session_id, view_id, &execution_id)?;
        } else if self.borrowed.is_none() {
            bail!("cannot start Code Mode without a recorded view");
        }
        let private_worker = WorkerScope::prepare(&self.config.storage_root)?;
        let child = match spawn_isolated(private_worker, &self.config.worker) {
            Ok(child) => child,
            Err(error) => {
                self.retain_for_user_decision(&mut state);
                if let Some(scope) = &scope {
                    scope.close().await.map_err(anyhow::Error::msg)?;
                }
                audit.finish(
                    ExecutionStatus::Failed,
                    &json!({"reason": "worker_start_failed"}),
                )?;
                state.pending.take();
                return Err(error.context("Code Mode isolated worker could not start"));
            }
        };
        if let Some(view_id) = &launch_view {
            let identity = child
                .id()
                .and_then(|pid| agent_sandbox::exit_proof::identify(pid).ok());
            if let Err(error) = store_launch_identity(
                &self.store,
                self.session_id,
                view_id,
                &execution_id,
                identity,
            ) {
                tracing::error!("Code Mode launch identity was not recorded: {error:#}");
            }
        }
        let exit_check = launch_view.map(|view_id| LaunchCheck {
            store: self.store.clone(),
            session_id: self.session_id,
            view_id,
            execution_id: execution_id.clone(),
        });
        let mut child = ManagedChild::from(child);
        let stdin = child.stdin.take().context("worker stdin missing")?;
        let stdout = child.stdout.take().context("worker stdout missing")?;
        let stderr = child.stderr.take().context("worker stderr missing")?;
        let child = Arc::new(AsyncMutex::new(child));
        state.pending.as_mut().unwrap().worker = Some(child.clone());
        let endpoint = ProcessEndpoint {
            process: Box::new(IsolatedWorker {
                child,
                reaped: reaped.clone(),
                exit_check,
            }),
            stdin,
            stdout,
            stderr,
        };
        emit_progress(
            &ctx,
            &execution_id,
            CodeModePhase::Started,
            "isolated worker running",
            None,
        );
        let (response, cause, close) = {
            let local_cancel = Arc::new(AtomicBool::new(false));
            let gateway_io = EngineIo {
                ui_tx: ctx.io.ui_tx.clone(),
                cancel: local_cancel.clone(),
                steer_rx: mpsc::channel(1).1,
                notice_rx: mpsc::channel(1).1,
            };
            let gateway = ctx
                .engine
                .invocation_gateway(&gateway_io, ctx.turn, None)
                .with_deadline(ctx.parent_deadline.map_or(
                    Instant::now() + Duration::from_millis(limits.deadline_ms),
                    |parent| parent.min(Instant::now() + Duration::from_millis(limits.deadline_ms)),
                ));
            let gateway = match &scope {
                Some(scope) => gateway.with_scope(scope),
                None => gateway,
            };
            let observer = StopObserver {
                execution_id: execution_id.clone(),
                scope: scope.clone(),
                cancel: local_cancel,
                cause: Mutex::new(None),
                accepting: AtomicBool::new(true),
            };
            let (tx, mut rx) = mpsc::unbounded_channel();
            let bridge = GatewayBridge {
                gateway: &gateway,
                tx,
                observer: &observer,
            };
            let runtime_request = agent_code_mode::CodeModeRequest {
                execution_id: execution_id.clone(),
                source,
                limits: limits.clone(),
                metadata: Value::Null,
            };
            let runtime = agent_code_mode::execute(
                endpoint,
                runtime_request,
                &bridge,
                Some(&observer),
                self.schema_budget.clone(),
                wait_cancel(Some(ctx.io.cancel.clone())),
            );
            let runtime = tokio::time::timeout(
                Duration::from_millis(limits.deadline_ms) + self.config.drain_timeout,
                runtime,
            );
            tokio::pin!(runtime);
            let mut jobs = FuturesUnordered::new();
            let mut reserved = 0usize;
            let response = loop {
                tokio::select! {
                    biased;
                    response = &mut runtime => break response,
                    Some(outcome) = jobs.next(), if !jobs.is_empty() => {
                        count_outcome(&outcome, accounting, &observer);
                    }
                    Some(call) = rx.recv() => {
                        if !observer.accepting.load(Ordering::Acquire) || reserved >= limits.max_tool_calls {
                            let _ = call.reply.send(Err(tool_error("execution admission is closed")));
                            continue;
                        }
                        reserved += 1;
                        let gateway = &gateway;
                        jobs.push(async move {
                            let outcome = gateway.invoke(call.request).await;
                            let reply = if outcome.ok() {
                                Ok(serde_json::from_str(&outcome.content).unwrap_or_else(|_| Value::String(outcome.content.clone())))
                            } else {
                                Err(tool_error("authorized tool invocation failed; consult execution audit"))
                            };
                            let _ = call.reply.send(reply);
                            outcome
                        }.boxed());
                    }
                }
            };
            observer.accepting.store(false, Ordering::Release);
            observer.cancel();
            rx.close();
            while let Ok(call) = rx.try_recv() {
                let _ = call
                    .reply
                    .send(Err(tool_error("execution admission is closed")));
            }
            emit_progress(
                &ctx,
                &execution_id,
                CodeModePhase::Progress,
                "draining gateway calls and durable audit",
                None,
            );
            // These futures live outside the guest controller: stopping the guest never
            // drops an admitted gateway call or its authoritative outcome.
            while let Some(outcome) = jobs.next().await {
                count_outcome(&outcome, accounting, &observer);
            }
            let close = match &scope {
                Some(scope) => scope.close().await,
                None => Ok(()),
            };
            drop(jobs);

            let cause = observer
                .cause
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone();
            (response.ok(), cause, close)
        };
        let attempted = accounting.attempted;
        let stop_reason = accounting.stop_reason.clone();
        let success = response.as_ref().is_some_and(|r| r.error.is_none())
            && cause == Some(ControllerStopCause::GuestFinished)
            && stop_reason.is_none();
        if !success {
            self.retain_for_user_decision(&mut state);
        }
        if close.is_err() || !reaped.load(Ordering::Acquire) || audit.error().is_some() {
            self.retain_for_user_decision(&mut state);
            return Ok(CodeModeOutcome {
                model_result: json!({"execution_id": execution_id, "invocation": "drain_pending",
                    "publication": "retained", "audit_error": audit.error().is_some(),
                    "worker_reaped": reaped.load(Ordering::Acquire), "attempted_calls": attempted})
                .to_string(),
                is_error: true,
                attempted_calls: attempted,
                stop_reason,
            });
        }
        let artifact = audit.artifact("runtime_response", &response)?;
        // Drop every invocation context before asking the actual lease owner to seal.
        state.pending.as_mut().unwrap().scope.take();
        drop(scope);
        if let Some(borrowed) = &self.borrowed {
            let result = json!({
                "execution_id": execution_id,
                "agent_id": audit.agent_id,
                "invocation": if success { "completed" } else { "failed" },
                "attempted_calls": attempted, "output": artifact,
                "view": {"publication": "parent_owned", "view_id": borrowed.view_id},
            });
            let status = if success {
                ExecutionStatus::Completed
            } else if cause == Some(ControllerStopCause::ParentCancelled) {
                ExecutionStatus::Cancelled
            } else {
                ExecutionStatus::Failed
            };
            audit.finish(status, &result)?;
            state.pending.take();
            return Ok(CodeModeOutcome {
                model_result: result.to_string(),
                is_error: !success,
                attempted_calls: attempted,
                stop_reason,
            });
        }
        let view = state.view.as_mut().unwrap();
        let publication = if !success || view.requires_publication_decision() {
            json!({"publication": "awaiting_user_decision"})
        } else if view.try_seal()?.is_none() {
            pending_publication(view, ctx.tool_ctx).await?
        } else {
            audit.event(&json!({"phase": "pre_publication", "approval": "tool_approvals"}))?;
            match view.publish(ctx.tool_ctx, PublicationApproval::ToolApprovals, || {
                ctx.tool_ctx
                    .cancel
                    .as_ref()
                    .is_some_and(|c| c.load(Ordering::Acquire))
            }) {
                Ok(report) => publication_report(view, &report),
                Err(_) => {
                    view.retain_for_user_decision();
                    json!({"publication": "awaiting_user_decision", "reason": "permission_or_conflict"})
                }
            }
        };
        let result = json!({
            "execution_id": execution_id, "invocation": if success { "completed" } else { "failed" },
            "error_kind": response.as_ref().and_then(|r| r.error.as_ref()).map(|e| e.kind),
            "controller_stop": format!("{cause:?}"),
            "attempted_calls": attempted, "output": artifact, "view": publication,
        });
        let status = if success {
            ExecutionStatus::Completed
        } else if cause == Some(ControllerStopCause::ParentCancelled) {
            ExecutionStatus::Cancelled
        } else {
            ExecutionStatus::Failed
        };
        if let Err(error) = audit.finish(status, &result) {
            view.retain_for_user_decision();
            return Err(error);
        }
        if view.state() == SnapshotState::Published {
            state.view.take();
            state.view_id.take();
        }
        state.pending.take();
        emit_progress(
            &ctx,
            &execution_id,
            CodeModePhase::Finished,
            "gateway and durable audit finalized",
            Some(success),
        );
        Ok(CodeModeOutcome {
            model_result: result.to_string(),
            is_error: !success,
            attempted_calls: attempted,
            stop_reason,
        })
    }

    fn retain_for_user_decision(&self, state: &mut SessionState) {
        if let Some(borrowed) = &self.borrowed {
            borrowed.decision.store(true, Ordering::Release);
        }
        if let Some(view) = state.view.as_mut() {
            view.retain_for_user_decision();
        }
    }
}

impl Drop for HostCodeModeHandler {
    fn drop(&mut self) {
        let _ = settle_open_launches(&self.store, self.session_id);
        let state = self.state.get_mut();
        let Some(view) = state.view.take() else {
            return;
        };
        let workspace = view.workspace().to_path_buf();
        let decision = view.requires_publication_decision();
        match view.retain_private() {
            Ok(record) => {
                if let Err(error) = persist_retained_view(
                    &self.store,
                    self.session_id,
                    state.view_id.as_deref(),
                    &workspace,
                    decision,
                    &record,
                ) {
                    tracing::error!("Code Mode retained view was kept but not recorded: {error:#}");
                }
            }
            Err(error) => {
                tracing::error!(
                    "Code Mode private view could not be recorded for reopen: {error:#}"
                );
            }
        }
    }
}

struct RestoredView {
    view: Option<SessionExecutionView>,
    view_id: Option<String>,
    revision: u64,
}

fn restore_retained_view(store: &SessionStore, session_id: i64) -> RestoredView {
    let _ = settle_open_launches(store, session_id);
    let Ok(Some(control)) = store.execution_view_control(session_id) else {
        return RestoredView {
            view: None,
            view_id: None,
            revision: 0,
        };
    };
    if !control.needs_user_decision {
        return RestoredView {
            view: None,
            view_id: None,
            revision: 0,
        };
    }
    let Some(name) = control.manifest.as_deref() else {
        return RestoredView {
            view: None,
            view_id: Some(control.view_id),
            revision: control.revision,
        };
    };
    match store
        .execution_view_manifest(session_id, name)
        .and_then(|value| {
            decode_retained_view(&value)
                .map_err(|error| agent_store::ExecutionError::Corrupt(error.to_string()))
        }) {
        Ok(view) => RestoredView {
            view: Some(view),
            view_id: Some(control.view_id),
            revision: control.revision,
        },
        Err(error) => {
            tracing::error!("Code Mode retained view needs recovery: {error}");
            let _ = mark_view_recovery(store, session_id, &control);
            RestoredView {
                view: None,
                view_id: Some(control.view_id),
                revision: control.revision,
            }
        }
    }
}

fn persist_retained_view(
    store: &SessionStore,
    session_id: i64,
    view_id: Option<&str>,
    workspace: &std::path::Path,
    decision: bool,
    record: &RetainedSnapshot,
) -> Result<()> {
    let Some(view_id) = view_id else {
        bail!("retained view has no identity");
    };
    let manifest = retained_manifest(workspace, decision, record);
    let name = store
        .retain_execution_view_manifest(session_id, view_id, &manifest)
        .map_err(|error| anyhow::anyhow!(error))?;
    let current = store
        .execution_view_control(session_id)
        .map_err(|error| anyhow::anyhow!(error))?;
    let expected = current.as_ref().map_or(0, |control| control.revision);
    let blocked = current.as_ref().is_some_and(|control| {
        control.phase == ExecutionViewPhase::RecoveryRequired
            || control.in_flight_execution.is_some()
    });
    let next = ExecutionViewControl {
        view_id: view_id.to_owned(),
        revision: expected.checked_add(1).context("view revision overflow")?,
        phase: if blocked {
            ExecutionViewPhase::RecoveryRequired
        } else {
            ExecutionViewPhase::AwaitingDecision
        },
        needs_user_decision: true,
        manifest: Some(name),
        in_flight_execution: current
            .as_ref()
            .and_then(|control| control.in_flight_execution.clone()),
        recovery_refs: current
            .as_ref()
            .map(|control| control.recovery_refs.clone())
            .unwrap_or_default(),
    };
    store
        .compare_exchange_execution_view(
            session_id,
            expected,
            &next,
            ExecutionViewAuthority::Execution,
        )
        .map_err(|error| anyhow::anyhow!(error))
}

fn mark_view_recovery(
    store: &SessionStore,
    session_id: i64,
    current: &ExecutionViewControl,
) -> Result<(), agent_store::ExecutionError> {
    if current.phase == ExecutionViewPhase::RecoveryRequired {
        return Ok(());
    }
    let next = ExecutionViewControl {
        phase: ExecutionViewPhase::RecoveryRequired,
        revision: current
            .revision
            .checked_add(1)
            .ok_or_else(|| agent_store::ExecutionError::Invalid("view revision overflow".into()))?,
        ..current.clone()
    };
    store.compare_exchange_execution_view(
        session_id,
        current.revision,
        &next,
        ExecutionViewAuthority::Execution,
    )
}

fn retained_manifest(
    workspace: &std::path::Path,
    decision: bool,
    record: &RetainedSnapshot,
) -> Value {
    json!({
        "version": 1,
        "workspace": NativePath::from_path(workspace),
        "needs_user_decision": decision,
        "container": NativePath::from_path(&record.container),
        "container_identity": [record.container_identity.0, record.container_identity.1],
        "budget": {
            "max_bytes": record.budget.max_bytes,
            "max_entries": record.budget.max_entries,
            "max_depth": record.budget.max_depth,
        },
        "preference": match record.preference {
            SnapshotPreference::NativePreferred => "native_preferred",
            SnapshotPreference::PrivateCopy => "private_copy",
        },
        "stats": {
            "native_cow_files": record.stats.native_cow_files,
            "private_copy_files": record.stats.private_copy_files,
            "prepared_bytes": record.stats.prepared_bytes,
            "prepared_entries": record.stats.prepared_entries,
        },
        "roots": record.roots.iter().map(retained_root_json).collect::<Vec<_>>(),
    })
}

fn retained_root_json(root: &RetainedRoot) -> Value {
    json!({
        "source": NativePath::from_path(&root.source),
        "source_identity": [root.source_identity.0, root.source_identity.1],
        "baseline": NativePath::from_path(&root.baseline),
        "baseline_identity": [root.baseline_identity.0, root.baseline_identity.1],
        "working": NativePath::from_path(&root.working),
        "working_identity": [root.working_identity.0, root.working_identity.1],
    })
}

fn decode_retained_view(value: &Value) -> Result<SessionExecutionView> {
    if value.get("version").and_then(Value::as_u64) != Some(1) {
        bail!("unsupported retained view manifest");
    }
    let workspace = native_path(value.get("workspace").context("missing workspace")?)?;
    let decision = value
        .get("needs_user_decision")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let record = RetainedSnapshot {
        container: native_path(value.get("container").context("missing container")?)?,
        container_identity: identity_pair(
            value
                .get("container_identity")
                .context("missing container identity")?,
        )?,
        budget: SnapshotBudget {
            max_bytes: value
                .pointer("/budget/max_bytes")
                .and_then(Value::as_u64)
                .context("missing snapshot budget")?,
            max_entries: value
                .pointer("/budget/max_entries")
                .and_then(Value::as_u64)
                .context("missing snapshot budget")?,
            max_depth: value
                .pointer("/budget/max_depth")
                .and_then(Value::as_u64)
                .context("missing snapshot budget")? as usize,
        },
        preference: match value.get("preference").and_then(Value::as_str) {
            Some("native_preferred") => SnapshotPreference::NativePreferred,
            Some("private_copy") => SnapshotPreference::PrivateCopy,
            _ => bail!("unknown snapshot preference"),
        },
        stats: agent_sandbox::snapshot::SnapshotStats {
            native_cow_files: value
                .pointer("/stats/native_cow_files")
                .and_then(Value::as_u64)
                .unwrap_or(0),
            private_copy_files: value
                .pointer("/stats/private_copy_files")
                .and_then(Value::as_u64)
                .unwrap_or(0),
            prepared_bytes: value
                .pointer("/stats/prepared_bytes")
                .and_then(Value::as_u64)
                .unwrap_or(0),
            prepared_entries: value
                .pointer("/stats/prepared_entries")
                .and_then(Value::as_u64)
                .unwrap_or(0),
        },
        roots: value
            .get("roots")
            .and_then(Value::as_array)
            .context("missing retained roots")?
            .iter()
            .map(decode_root)
            .collect::<Result<_>>()?,
    };
    SessionExecutionView::reopen_retained(&workspace, &record, decision)
}

fn decode_root(value: &Value) -> Result<RetainedRoot> {
    Ok(RetainedRoot {
        source: native_path(value.get("source").context("missing source")?)?,
        source_identity: identity_pair(
            value
                .get("source_identity")
                .context("missing source identity")?,
        )?,
        baseline: native_path(value.get("baseline").context("missing baseline")?)?,
        baseline_identity: identity_pair(
            value
                .get("baseline_identity")
                .context("missing baseline identity")?,
        )?,
        working: native_path(value.get("working").context("missing working root")?)?,
        working_identity: identity_pair(
            value
                .get("working_identity")
                .context("missing working identity")?,
        )?,
    })
}

fn native_path(value: &Value) -> Result<std::path::PathBuf> {
    let path: NativePath = serde_json::from_value(value.clone())?;
    path.to_path().map_err(|error| anyhow::anyhow!(error))
}

fn identity_pair(value: &Value) -> Result<(u64, u64)> {
    let pair = value.as_array().context("identity is not a pair")?;
    Ok((
        pair.first()
            .and_then(Value::as_u64)
            .context("identity is incomplete")?,
        pair.get(1)
            .and_then(Value::as_u64)
            .context("identity is incomplete")?,
    ))
}

#[async_trait]
impl CodeModeHandler for HostCodeModeHandler {
    async fn execute(&self, request: CodeModeRequest, ctx: CodeModeContext<'_>) -> CodeModeOutcome {
        let mut accounting = Accounting::default();
        match self.execute_inner(ctx, request, &mut accounting).await {
            Ok(outcome) => outcome,
            Err(error) => {
                tracing::error!("Code Mode host execution failed: {error:#}");
                self.retain_for_user_decision(&mut *self.state.lock().await);
                CodeModeOutcome {
                    model_result: json!({"invocation":"failed","publication":"retained",
                        "reason":"host setup, durable audit or publication failed; inspect host status"}).to_string(),
                    is_error: true, attempted_calls: accounting.attempted, stop_reason: accounting.stop_reason,
                }
            }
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

fn publication_report(
    view: &SessionExecutionView,
    report: &agent_sandbox::snapshot::PublishReport,
) -> Value {
    json!({"publication": if view.state() == SnapshotState::Published { "published" } else { "pending" },
        "applied": report.applied.len(), "conflicts": report.conflicts.len(), "cancelled": report.cancelled})
}

async fn pending_publication(view: &SessionExecutionView, ctx: &ToolCtx) -> Result<Value> {
    let blockers = view.publication_blockers(ctx).await?;
    Ok(json!({"publication": "pending", "reason": "active_leases",
        "stop_operations": blockers.iter().map(|b| json!({"summary":b.summary,"tool":b.tool,"args":b.args})).collect::<Vec<_>>()}))
}

fn tool_error(message: &str) -> CodeModeError {
    CodeModeError::new(ErrorKind::Tool, message)
}

#[derive(Default)]
struct Accounting {
    attempted: usize,
    stop_reason: Option<InvocationStopReason>,
}

fn count_outcome(
    outcome: &InvocationOutcome,
    accounting: &mut Accounting,
    observer: &StopObserver,
) {
    accounting.attempted += usize::from(outcome.attempted);
    if outcome.audit.stop_reason.is_some() {
        accounting.stop_reason = outcome.audit.stop_reason.clone();
        observer.accepting.store(false, Ordering::Release);
        observer.cancel();
    }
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

    async fn describe(&self, _: &BridgeRequestContext, name: &str) -> Result<Value, CodeModeError> {
        let tool = self
            .gateway
            .describe(name)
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
}

struct StopObserver {
    execution_id: String,
    scope: Option<Arc<InvocationScope>>,
    cancel: Arc<AtomicBool>,
    cause: Mutex<Option<ControllerStopCause>>,
    accepting: AtomicBool,
}

impl StopObserver {
    fn cancel(&self) {
        self.cancel.store(true, Ordering::Release);
        if let Some(scope) = &self.scope {
            scope.cancel();
        }
    }
}

fn emit_progress(
    ctx: &CodeModeContext<'_>,
    execution_id: &str,
    phase: agent_ipc::code_mode::CodeModePhase,
    summary: &str,
    ok: Option<bool>,
) {
    use agent_ipc::code_mode::{CodeModeEvent, CodeModeIdentity};
    if let Ok(event) = (CodeModeEvent {
        identity: CodeModeIdentity {
            execution_id: execution_id.into(),
            call_id: ctx.control_call.id.clone(),
            control_request_id: ctx.request_id,
            parent_call_id: ctx.parent_identity.and_then(|i| i.parent_call_id.clone()),
            session_id: ctx
                .parent_identity
                .map_or_else(|| "host".into(), |i| i.session_id.clone()),
            agent_id: ctx
                .parent_identity
                .map_or_else(|| "main".into(), |i| i.agent_id.clone()),
            trace_id: ctx.parent_identity.and_then(|i| i.trace_id.clone()),
        },
        phase,
        request_id: None,
        summary: summary.into(),
        console: None,
        ok,
    })
    .into_ui_event()
    {
        let _ = ctx.io.ui_tx.send(event);
    }
}

impl ExecutionObserver for StopObserver {
    fn on_event(&self, event: ExecutionEvent<'_>) {
        if let ExecutionEvent::Stopping(cause) = event {
            self.accepting.store(false, Ordering::Release);
            self.cancel();
            *self.cause.lock().unwrap_or_else(|e| e.into_inner()) = Some(cause);
        }
    }
}

struct LaunchEntry {
    execution_id: String,
    identity: Option<agent_sandbox::exit_proof::ProcessIdentity>,
    unprovable: bool,
}

fn begin_launch_intent(
    store: &SessionStore,
    session_id: i64,
    view_id: &str,
    execution_id: &str,
) -> Result<()> {
    update_launches(store, session_id, view_id, |entries| {
        entries.push(LaunchEntry {
            execution_id: execution_id.to_owned(),
            identity: None,
            unprovable: false,
        });
    })
}

fn store_launch_identity(
    store: &SessionStore,
    session_id: i64,
    view_id: &str,
    execution_id: &str,
    identity: Option<agent_sandbox::exit_proof::ProcessIdentity>,
) -> Result<()> {
    update_launches(store, session_id, view_id, |entries| {
        if let Some(entry) = entries
            .iter_mut()
            .find(|entry| entry.execution_id == execution_id)
        {
            entry.identity = identity;
            entry.unprovable = entry.identity.is_none();
        }
    })
}

fn settle_launch(check: &LaunchCheck) -> Result<()> {
    update_launches(&check.store, check.session_id, &check.view_id, |entries| {
        settle_entries(entries, Some(&check.execution_id))
    })
}

fn settle_open_launches(store: &SessionStore, session_id: i64) -> Result<()> {
    let Some(control) = store
        .execution_view_control(session_id)
        .map_err(|error| anyhow::anyhow!(error))?
    else {
        return Ok(());
    };
    if control.phase != ExecutionViewPhase::InFlight
        && control.phase != ExecutionViewPhase::RecoveryRequired
    {
        return Ok(());
    }
    update_launches(store, session_id, &control.view_id, |entries| {
        settle_entries(entries, None);
    })
}

fn settle_entries(entries: &mut Vec<LaunchEntry>, only: Option<&str>) {
    entries.retain_mut(|entry| {
        if only.is_some_and(|id| entry.execution_id != id) || entry.unprovable {
            return true;
        }
        let observation = entry
            .identity
            .as_ref()
            .map(agent_sandbox::exit_proof::observe)
            .unwrap_or(agent_sandbox::exit_proof::ExitObservation::Unprovable(
                "launch identity was not captured",
            ));
        match observation {
            agent_sandbox::exit_proof::ExitObservation::Exited => false,
            agent_sandbox::exit_proof::ExitObservation::Alive
            | agent_sandbox::exit_proof::ExitObservation::Unprovable(_) => {
                entry.unprovable = true;
                true
            }
        }
    });
}

fn update_launches(
    store: &SessionStore,
    session_id: i64,
    view_id: &str,
    edit: impl FnOnce(&mut Vec<LaunchEntry>),
) -> Result<()> {
    let current = store
        .execution_view_control(session_id)
        .map_err(|error| anyhow::anyhow!(error))?;
    let expected = current.as_ref().map_or(0, |control| control.revision);
    let mut entries = current
        .as_ref()
        .map(|control| load_launch_entries(store, session_id, control))
        .transpose()?
        .unwrap_or_default();
    edit(&mut entries);
    let manifest = json!({
        "version": 1,
        "entries": entries.iter().map(launch_entry_json).collect::<Vec<_>>(),
    });
    let name = store
        .retain_execution_view_manifest(session_id, view_id, &manifest)
        .map_err(|error| anyhow::anyhow!(error))?;
    let needs = current
        .as_ref()
        .is_some_and(|control| control.needs_user_decision);
    let snapshot = current.and_then(|control| control.manifest);
    let blocked = entries.iter().any(|entry| entry.unprovable);
    let phase = if blocked {
        ExecutionViewPhase::RecoveryRequired
    } else if !entries.is_empty() {
        ExecutionViewPhase::InFlight
    } else if needs || snapshot.is_some() {
        ExecutionViewPhase::AwaitingDecision
    } else {
        ExecutionViewPhase::Prepared
    };
    let mut refs = vec![name];
    let next = ExecutionViewControl {
        view_id: view_id.to_owned(),
        revision: expected.checked_add(1).context("view revision overflow")?,
        phase,
        needs_user_decision: needs || blocked,
        manifest: snapshot,
        in_flight_execution: entries
            .iter()
            .find(|entry| !entry.unprovable)
            .map(|entry| entry.execution_id.clone()),
        recovery_refs: {
            refs.truncate(32);
            refs
        },
    };
    store
        .compare_exchange_execution_view(
            session_id,
            expected,
            &next,
            ExecutionViewAuthority::Execution,
        )
        .map_err(|error| anyhow::anyhow!(error))
}

fn load_launch_entries(
    store: &SessionStore,
    session_id: i64,
    control: &ExecutionViewControl,
) -> Result<Vec<LaunchEntry>> {
    let Some(name) = control.recovery_refs.first() else {
        return Ok(Vec::new());
    };
    let value = store
        .execution_view_manifest(session_id, name)
        .map_err(|error| anyhow::anyhow!(error))?;
    if value.get("version").and_then(Value::as_u64) != Some(1) {
        return Ok(Vec::new());
    }
    value
        .get("entries")
        .and_then(Value::as_array)
        .context("launch record has no entries")?
        .iter()
        .map(decode_launch_entry)
        .collect()
}

fn launch_entry_json(entry: &LaunchEntry) -> Value {
    json!({
        "execution_id": entry.execution_id,
        "unprovable": entry.unprovable,
        "boot_id": entry.identity.as_ref().map(|identity| identity.boot_id.clone()),
        "pid": entry.identity.as_ref().map(|identity| identity.pid),
        "start_sec": entry.identity.as_ref().map(|identity| identity.start_sec),
        "start_usec": entry.identity.as_ref().map(|identity| identity.start_usec),
    })
}

fn decode_launch_entry(value: &Value) -> Result<LaunchEntry> {
    let execution_id = value
        .get("execution_id")
        .and_then(Value::as_str)
        .context("launch entry has no execution")?
        .to_owned();
    let identity = match (
        value.get("boot_id").and_then(Value::as_str),
        value.get("pid").and_then(Value::as_u64),
        value.get("start_sec").and_then(Value::as_u64),
        value.get("start_usec").and_then(Value::as_u64),
    ) {
        (Some(boot_id), Some(pid), Some(start_sec), Some(start_usec)) => {
            Some(agent_sandbox::exit_proof::ProcessIdentity {
                boot_id: boot_id.to_owned(),
                pid: u32::try_from(pid).context("launch pid does not fit")?,
                start_sec,
                start_usec,
            })
        }
        _ => None,
    };
    Ok(LaunchEntry {
        execution_id,
        identity,
        unprovable: value
            .get("unprovable")
            .and_then(Value::as_bool)
            .unwrap_or(false),
    })
}

struct LaunchCheck {
    store: Arc<SessionStore>,
    session_id: i64,
    view_id: String,
    execution_id: String,
}

struct IsolatedWorker {
    child: Arc<AsyncMutex<ManagedChild>>,
    reaped: Arc<AtomicBool>,
    exit_check: Option<LaunchCheck>,
}

#[async_trait]
impl WorkerProcess for IsolatedWorker {
    async fn wait(&mut self) -> Result<(), CodeModeError> {
        let status = self.child.lock().await.wait().await.map_err(|_| {
            CodeModeError::new(ErrorKind::WorkerCrash, "worker cleanup was not confirmed")
        })?;
        self.reaped.store(true, Ordering::Release);
        if let Some(check) = &self.exit_check {
            if let Err(error) = settle_launch(check) {
                tracing::error!("Code Mode exit proof was not recorded: {error:#}");
            }
        }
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
        self.child
            .try_lock()
            .map_err(|_| std::io::Error::other("worker supervisor is still active"))?
            .start_kill()
    }
}

struct AuditState {
    error: Option<String>,
}

struct ExecutionAudit {
    store: Arc<SessionStore>,
    session_id: i64,
    execution_id: String,
    agent_id: String,
    state: Mutex<AuditState>,
}

impl ExecutionAudit {
    fn begin(
        store: Arc<SessionStore>,
        session_id: i64,
        execution_id: String,
        agent_id: String,
        limits: &ExecutionLimits,
    ) -> Result<Self> {
        let audit = Self {
            store,
            session_id,
            execution_id,
            agent_id,
            state: Mutex::new(AuditState { error: None }),
        };
        audit.store.begin_execution(audit.scope(), limits)?;
        Ok(audit)
    }
    fn scope(&self) -> ExecutionScope<'_> {
        ExecutionScope {
            session_id: self.session_id,
            agent_id: &self.agent_id,
            execution_id: &self.execution_id,
        }
    }
    fn error(&self) -> Option<String> {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .error
            .clone()
    }
    // Store writes are bounded synchronous transactions. No blocking job can
    // outlive an acknowledged audit barrier or be lost when a future is cancelled.
    fn write<T>(&self, operation: impl FnOnce() -> Result<T>) -> Result<T> {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(error) = &state.error {
            bail!("{error}");
        }
        match operation() {
            Ok(value) => Ok(value),
            Err(error) => {
                state.error = Some(error.to_string());
                Err(error)
            }
        }
    }
    fn event(&self, event: &Value) -> Result<()> {
        self.write(|| {
            self.store.append_execution_event(self.scope(), event)?;
            Ok(())
        })
    }
    fn artifact(&self, phase: &str, value: &impl serde::Serialize) -> Result<Value> {
        self.write(|| {
            let output = self.store.retain_execution_output(
                self.scope(),
                "application/json",
                &serde_json::to_vec(value)?,
            )?;
            self.store
                .append_execution_event(self.scope(), &json!({"phase":phase,"output":output}))?;
            Ok(serde_json::to_value(output)?)
        })
    }
    fn finish(&self, status: ExecutionStatus, value: &Value) -> Result<()> {
        self.write(|| {
            self.store
                .finish_execution(self.scope(), status, Some(value))?;
            Ok(())
        })
    }
}

#[async_trait]
impl AuditSink for ExecutionAudit {
    async fn begin(&self, record: &InvocationStart) -> Result<(), String> {
        self.event(&json!({"phase":"begin","record":record}))
            .map_err(|e| e.to_string())
    }
    async fn pre_effect(&self, record: &InvocationEffect) -> Result<(), String> {
        self.event(&json!({"phase":"pre_effect","record":record}))
            .map_err(|e| e.to_string())
    }
    async fn finish(&self, record: &InvocationAudit) -> Result<(), String> {
        self.artifact("invocation_finished", record)
            .map(|_| ())
            .map_err(|e| e.to_string())
    }
}
