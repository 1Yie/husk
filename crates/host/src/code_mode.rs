//! Host-owned Code Mode execution, durable audit and session publication.

use std::{
    collections::VecDeque,
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex, RwLock, Weak,
    },
    time::{Duration, Instant},
};

use agent_capabilities::WorkspaceCtx;
mod native;
mod script;
pub use script::tools_only_source;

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
use agent_sandbox::{
    process::ManagedChild,
    snapshot::{
        RetainedEntry, RetainedRoot, RetainedSnapshot, SnapshotBudget, SnapshotPreference,
        SnapshotState, WorkerScope, WorkspaceSnapshot,
    },
    spawn::{spawn_isolated, ExecutionKind, IsolatedSpawn, MemoryEnforcement},
};
use anyhow::{bail, Context, Result};
use async_trait::async_trait;
use futures::{stream::FuturesUnordered, FutureExt, StreamExt};
use husk_llm::types::ToolCall;
use husk_store::{
    ExecutionLimits, ExecutionScope, ExecutionStatus, ExecutionViewAuthority, ExecutionViewControl,
    ExecutionViewPhase, NativePath, SessionStore,
};
use serde_json::{json, Value};
use tokio::sync::{mpsc, oneshot, Mutex as AsyncMutex};

use crate::execution_view::{PublicationApproval, SessionExecutionView};

/// Trusted launch grants. The application locates its installed worker and runtime.
#[derive(Clone, Debug)]
pub struct HostCodeModeConfig {
    /// Only set by the profile installer. External runtimes remain disjoint.
    pub installation: Option<crate::runtime::InstalledRuntime>,
    pub worker: IsolatedSpawn,
    pub storage_root: PathBuf,
    pub snapshot_budget: SnapshotBudget,
    pub snapshot_preference: SnapshotPreference,
    pub limits: CodeModeLimits,
    pub audit_limits: ExecutionLimits,
    pub drain_timeout: Duration,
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

#[derive(Clone, Copy, PartialEq, Eq)]
enum WorkerAccess {
    ToolsOnly,
    WorkspaceSnapshot,
}

impl HostCodeModeConfig {
    fn validate(&self, ctx: &ToolCtx, access: WorkerAccess) -> Result<()> {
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
            let nested = access == WorkerAccess::ToolsOnly
                && self.installation.is_some()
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

    fn spawn_worker(
        &self,
        scope: WorkerScope,
        access: WorkerAccess,
    ) -> Result<agent_sandbox::spawn::SandboxedChild> {
        let mut worker = self.worker.clone();
        if access == WorkerAccess::ToolsOnly {
            worker.args.push("--tools-only".into());
        }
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
    publication: Option<Value>,
}

#[derive(Clone)]
struct CachedRun {
    model_result: String,
    is_error: bool,
    attempted_calls: usize,
    stop_reason: Option<InvocationStopReason>,
}

impl CachedRun {
    fn from_outcome(outcome: &CodeModeOutcome) -> Self {
        Self {
            model_result: outcome.model_result.clone(),
            is_error: outcome.is_error,
            attempted_calls: outcome.attempted_calls,
            stop_reason: outcome.stop_reason.clone(),
        }
    }

    fn into_outcome(self) -> CodeModeOutcome {
        CodeModeOutcome {
            empty_program: false,
            model_result: self.model_result,
            is_error: self.is_error,
            attempted_calls: self.attempted_calls,
            stop_reason: self.stop_reason,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct RunKey {
    request_id: u64,
    digest: u128,
}

struct InflightRun {
    key: RunKey,
    waiters: Vec<oneshot::Sender<CachedRun>>,
}

struct RunBook {
    inflight: Option<InflightRun>,
    done: VecDeque<(RunKey, CachedRun)>,
}

impl RunBook {
    fn admit(&mut self, key: RunKey) -> Admit {
        if let Some((previous, run)) = self
            .done
            .iter()
            .rev()
            .find(|(id, _)| id.request_id == key.request_id)
        {
            if *previous != key {
                return Admit::Conflict;
            }
            return Admit::Cached(run.clone());
        }
        if let Some(run) = self.inflight.as_mut() {
            if run.key.request_id == key.request_id {
                if run.key != key {
                    return Admit::Conflict;
                }
                let (tx, rx) = oneshot::channel();
                run.waiters.push(tx);
                return Admit::Wait(rx);
            }
            return Admit::Busy;
        }
        self.inflight = Some(InflightRun {
            key,
            waiters: Vec::new(),
        });
        Admit::Start
    }

    fn finish_run(&mut self, key: RunKey, outcome: &CodeModeOutcome) {
        let cached = CachedRun::from_outcome(outcome);
        if self.inflight.as_ref().is_some_and(|run| run.key == key) {
            if let Some(run) = self.inflight.take() {
                for waiter in run.waiters {
                    let _ = waiter.send(cached.clone());
                }
            }
        }
        self.done.push_back((key, cached));
        while self.done.len() > 16 {
            self.done.pop_front();
        }
    }

    fn new() -> Self {
        Self {
            inflight: None,
            done: VecDeque::new(),
        }
    }
}

enum Admit {
    Conflict,
    Start,
    Busy,
    Cached(CachedRun),
    Wait(oneshot::Receiver<CachedRun>),
}

struct PendingExecution {
    scope: Option<Arc<InvocationScope>>,
    audit: Arc<ExecutionAudit>,
    worker: Option<Arc<AsyncMutex<ManagedChild>>>,
    worker_scope: Option<WorkerScope>,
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
    runs: AsyncMutex<RunBook>,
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
        config.validate(ctx, WorkerAccess::ToolsOnly)?;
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
            cleanup_closed_view(&store, session_id, &config.storage_root);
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
            runs: AsyncMutex::new(RunBook::new()),
            state: AsyncMutex::new(SessionState {
                view: restored.view,
                pending: None,
                view_id: restored.view_id,
                revision: restored.revision,
                publication: None,
            }),
        })
    }

    pub(crate) fn set_hooks(&self, hooks: HookChain) {
        *self.hooks.write().unwrap_or_else(|e| e.into_inner()) = hooks;
    }

    pub fn has_unresolved_view(&self) -> bool {
        self.state.try_lock().map_or(true, |s| {
            s.view_id.is_some() || s.view.is_some() || s.pending.is_some()
        })
    }

    pub async fn status(&self, ctx: &ToolCtx) -> Result<Value> {
        let mut status = self.recovery_status(ctx).await?;
        status["remaining"] = serde_json::to_value(
            self.store
                .execution_capacity(self.session_id, &self.config.audit_limits)?,
        )?;
        Ok(status)
    }

    pub(crate) async fn recovery_status(&self, ctx: &ToolCtx) -> Result<Value> {
        let mut state = self.state.lock().await;
        let control = self.store.execution_view_control(self.session_id)?;
        if let Some(control) = control
            .as_ref()
            .filter(|control| state.view_id.as_deref() == Some(control.view_id.as_str()))
        {
            state.revision = control.revision;
        }
        let manifest = control
            .as_ref()
            .and_then(|c| c.manifest.as_deref())
            .map(|name| self.store.execution_view_manifest(self.session_id, name))
            .transpose()?;
        let mut blockers = match &state.view {
            Some(view) => pending_publication(view, ctx).await?,
            None if control
                .as_ref()
                .is_some_and(|control| control.needs_user_decision) =>
            {
                json!({"publication":"recovery_required","reason":"retained_view_unavailable"})
            }
            None => json!({"publication":"none"}),
        };
        if control.as_ref().is_some_and(|control| {
            matches!(
                control.phase,
                ExecutionViewPhase::RecoveryRequired | ExecutionViewPhase::Publishing
            )
        }) {
            blockers["publication"] = json!("recovery_required");
            blockers["reason"] = json!("host_reconciliation");
        }
        Ok(json!({"session_id":self.session_id,"root":ctx.root()?,
            "view_id":state.view_id,"revision":state.revision,"view":blockers,
            "requires_user_decision":state.view.as_ref().is_some_and(|v|v.requires_publication_decision())
                || control.as_ref().is_some_and(|control|control.needs_user_decision),
            "drain_pending":state.pending.is_some(),
            "control":control,
            "publication_report":state.publication.as_ref().or_else(||manifest.as_ref().and_then(|m|m.get("publication"))),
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
        let control = self.store.execution_view_control(self.session_id)?;
        if control
            .as_ref()
            .is_some_and(|control| control.view_id != view_id || control.revision != revision)
        {
            bail!("private view changed; refresh its identity and revision");
        }
        if control.as_ref().is_some_and(|c| {
            matches!(
                c.phase,
                ExecutionViewPhase::RecoveryRequired | ExecutionViewPhase::Publishing
            )
        }) {
            bail!(
                "workspace publication requires recovery; inspect publication_report and control"
            );
        }
        let Some(view) = state.view.as_mut() else {
            return Ok(json!({"publication": "none"}));
        };
        if view.state() == SnapshotState::RecoveryRequired {
            bail!("workspace publication requires recovery; inspect publication_report");
        }
        if view.state() == SnapshotState::Prepared && view.try_seal()?.is_none() {
            return pending_publication(view, ctx).await;
        }
        self.persist_view(
            &mut state,
            None,
            ExecutionViewPhase::Publishing,
            ExecutionViewAuthority::UserDecision,
        )?;
        match decision {
            UserPublicationDecision::Publish => {
                let view = state.view.as_mut().unwrap();
                let report = match view.publish(ctx, PublicationApproval::UserDecision, || false) {
                    Ok(report) => report,
                    Err(error) => {
                        self.persist_view(&mut state,
                            Some(&json!({"publication":"awaiting_user_decision","reason":error.to_string()})),
                            ExecutionViewPhase::AwaitingDecision, ExecutionViewAuthority::UserDecision)?;
                        return Err(error);
                    }
                };
                let result = publication_report(view, &report);
                let phase = match view.state() {
                    SnapshotState::Published => ExecutionViewPhase::Closed,
                    SnapshotState::RecoveryRequired => ExecutionViewPhase::RecoveryRequired,
                    _ => ExecutionViewPhase::AwaitingDecision,
                };
                if let Err(error) = self.persist_view(
                    &mut state,
                    Some(&result),
                    phase.clone(),
                    ExecutionViewAuthority::UserDecision,
                ) {
                    if !report.applied.is_empty() {
                        bail!("{} paths already applied. Check publication_report before continuing. Do not retry: {error}",report.applied.len());
                    }
                    return Err(error);
                }
                if phase == ExecutionViewPhase::Closed {
                    state.view.take();
                    state.view_id.take();
                    cleanup_closed_view(&self.store, self.session_id, &self.config.storage_root);
                }
                Ok(result)
            }
            UserPublicationDecision::Discard => {
                let result = json!({"publication":"discarded"});
                self.persist_view(
                    &mut state,
                    Some(&result),
                    ExecutionViewPhase::Closed,
                    ExecutionViewAuthority::UserDecision,
                )?;
                state.view.take().unwrap().rollback()?;
                state.view_id.take();
                cleanup_closed_view(&self.store, self.session_id, &self.config.storage_root);
                Ok(result)
            }
        }
    }

    fn persist_view(
        &self,
        state: &mut SessionState,
        publication: Option<&Value>,
        phase: ExecutionViewPhase,
        authority: ExecutionViewAuthority,
    ) -> Result<()> {
        if let Some(publication) = publication {
            state.publication = Some(publication.clone());
        }
        let view = state.view.as_ref().context("private view is unavailable")?;
        let record = view.retain_private()?;
        state.revision = persist_retained_view(
            &self.store,
            self.session_id,
            state.view_id.as_deref(),
            view.workspace(),
            view.requires_publication_decision(),
            &record,
            state.publication.as_ref(),
            Some(phase),
            authority,
        )?;
        Ok(())
    }

    async fn execute_inner(
        &self,
        ctx: CodeModeContext<'_>,
        request: CodeModeRequest,
        accounting: &mut Accounting,
    ) -> Result<CodeModeOutcome> {
        use agent_ipc::code_mode::CodeModePhase;
        let summary = intent_text(&request.summary, "执行 Code Mode 程序");
        let expected = intent_text(&request.expected_effect, "返回程序的执行结果");
        let opened = Instant::now();
        let mut random = [0; 16];
        getrandom::fill(&mut random).context(stage_context("request", "unassigned"))?;
        let execution_id = random
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>();
        accounting.execution_id = Some(execution_id.clone());
        emit_stage(
            accounting.audit.as_deref(),
            &ctx,
            &execution_id,
            self.session_id,
            CodeModePhase::Started,
            "execution.started",
            &summary,
            &expected,
            0,
            None,
        );
        let mut state = self.state.lock().await;
        if state.pending.is_some() {
            return Err(anyhow::anyhow!(
                "Code Mode is blocked by pending execution drain or durable audit"
            )
            .context(stage_context("queued", &execution_id)));
        }
        if self.borrowed.is_none() {
            let _ = settle_open_launches(&self.store, self.session_id);
            if self
                .store
                .execution_view_control(self.session_id)?
                .as_ref()
                .is_some_and(|c| {
                    matches!(
                        c.phase,
                        ExecutionViewPhase::RecoveryRequired | ExecutionViewPhase::Publishing
                    )
                })
            {
                bail!("private view requires recovery before further execution");
            }
            release_finished_view(&self.store, self.session_id)?;
        }
        self.config
            .validate(ctx.tool_ctx, WorkerAccess::WorkspaceSnapshot)?;
        let limits = self
            .config
            .effective_limits(&request, ctx.remaining_tool_calls)?;
        // JSON is parsed as data inside the function; it cannot escape into source.
        let encoded = serde_json::to_string(&serde_json::to_string(&request.params)?)?;
        let source = format!(
            "const params = JSON.parse({encoded});
{}",
            request.code
        );
        if source.len() > limits.max_source_bytes {
            return Err(anyhow::anyhow!(
                "Code Mode source and serialized params exceed the source budget"
            )
            .context(stage_context("request", &execution_id)));
        }
        tracing::info!(
            execution_id,
            tool_call_id = %ctx.control_call.id,
            session_id = self.session_id,
            source_hash = %program_hash(&source),
            source_bytes = source.len(),
            "code_mode source"
        );
        let audit = Arc::new(ExecutionAudit::begin(
            self.store.clone(),
            self.session_id,
            execution_id.clone(),
            ctx.parent_identity
                .map_or("main", |identity| identity.agent_id.as_str())
                .to_owned(),
            &self.config.audit_limits,
        )?);
        accounting.audit = Some(audit.clone());
        if let Some(borrowed) = &self.borrowed {
            borrowed.check(ctx.tool_ctx)?;
            audit.event(&json!({
                "phase": "borrowed_view", "view_id": borrowed.view_id,
                "child_id": ctx.tool_ctx.service::<agent_kernel::tools::delegate::ChildIdentity>()
                    .context("borrowed Code Mode requires a child identity")?.id,
                "control_call_id": ctx.control_call.id,
            }))?;
        } else if state.view.is_none() {
            let workspace = ctx
                .tool_ctx
                .root()
                .context(stage_context("snapshot_preparation", &execution_id))?
                .canonicalize()
                .context(stage_context("snapshot_preparation", &execution_id))?;
            let mut sources = vec![workspace.clone()];
            for linked in ctx.tool_ctx.linked_roots().iter() {
                let path = linked
                    .path
                    .canonicalize()
                    .context(stage_context("snapshot_preparation", &execution_id))?;
                if !sources.contains(&path) {
                    sources.push(path);
                }
            }
            let storage = self.config.storage_root.clone();
            let budget = self.config.snapshot_budget;
            let preference = self.config.snapshot_preference;
            drop(state);
            emit_stage(
                accounting.audit.as_deref(),
                &ctx,
                &execution_id,
                self.session_id,
                CodeModePhase::Progress,
                "snapshot.preparing",
                &summary,
                &expected,
                opened.elapsed().as_millis(),
                None,
            );
            let prepare_started = Instant::now();
            let stop = Arc::new(AtomicBool::new(false));
            let stop_for_copy = stop.clone();
            let prepared = tokio::task::spawn_blocking(move || {
                WorkspaceSnapshot::prepare_cancellable(
                    &sources,
                    &storage,
                    budget,
                    preference,
                    &stop_for_copy,
                )
            });
            tokio::pin!(prepared);
            let snapshot = tokio::select! {
                biased;
                _ = wait_cancel(Some(ctx.io.cancel.clone())) => {
                    stop.store(true, Ordering::Release);
                    let _ = (&mut prepared).await;
                    return self.cancelled_outcome(&ctx, &execution_id, &summary, &expected, opened, "snapshot_preparation").await;
                }
                _ = tokio::time::sleep(Duration::from_secs(180)) => {
                    stop.store(true, Ordering::Release);
                    let _ = (&mut prepared).await;
                    return Err(anyhow::anyhow!("snapshot preparation timed out").context(
                        stage_context("snapshot_preparation", &execution_id),
                    ));
                }
                finished = &mut prepared => match finished {
                    Ok(Ok(snapshot)) => snapshot,
                    Ok(Err(error)) if error.to_string().contains("snapshot preparation cancelled") => {
                        return self.cancelled_outcome(&ctx, &execution_id, &summary, &expected, opened, "snapshot_preparation").await;
                    }
                    Ok(Err(error)) => {
                        return Err(error.context(stage_context("snapshot_preparation", &execution_id)));
                    }
                    Err(error) => {
                        return Err(anyhow::anyhow!(error)
                            .context(stage_context("snapshot_preparation", &execution_id)));
                    }
                },
            };
            let prepare_ms = prepare_started.elapsed().as_millis();
            tracing::info!(
                execution_id,
                source_entries = snapshot.stats().prepared_entries,
                source_bytes = snapshot.stats().prepared_bytes / 2,
                native_cow_files = snapshot.stats().native_cow_files,
                private_copy_files = snapshot.stats().private_copy_files,
                duration_ms = prepare_ms as u64,
                "code_mode snapshot_committed"
            );
            emit_stage(
                accounting.audit.as_deref(),
                &ctx,
                &execution_id,
                self.session_id,
                CodeModePhase::Progress,
                "snapshot.committed",
                &summary,
                &expected,
                opened.elapsed().as_millis(),
                None,
            );
            state = self.state.lock().await;
            if state.pending.is_some() {
                return Err(anyhow::anyhow!(
                    "Code Mode is blocked by pending execution drain or durable audit"
                )
                .context(stage_context("queued", &execution_id)));
            }
            if state.view.is_none() {
                state.view = Some(
                    SessionExecutionView::from_snapshot(workspace, snapshot)
                        .context(stage_context("snapshot_preparation", &execution_id))?,
                );
                state.view_id = Some(execution_id.clone());
                state.publication = None;
                accounting.created_view = true;
            }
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
            Some(Arc::new(InvocationScope::new(
                ctx.tool_ctx.clone(),
                InvocationIdentity {
                    execution_id: execution_id.clone(),
                    agent_id: audit.agent_id.clone(),
                    session_id: self.session_id.to_string(),
                    trace_id: None,
                    parent_call_id: Some(ctx.control_call.id.clone()),
                },
                self.hooks.read().unwrap_or_else(|e| e.into_inner()).clone(),
                self.plugins.clone(),
                Some(audit.clone()),
                ctx.parent_deadline,
            )))
        } else {
            let view = state.view.as_ref().unwrap();
            let mut bound =
                view.bind(ctx.tool_ctx.with_cancel(Arc::new(AtomicBool::new(false))))?;
            // Keep the policy's logical workspace tracker. Staged writes
            // become session changes only through the publication report.
            bound
                .ext
                .insert(Arc::new(agent_tools_fs::commit::WriteObserverSlot(
                    Arc::new(husk_coding::tracker::WriteTracker::new(
                        husk_context::TrackingMode::AgentOnly,
                    )),
                )));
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
            worker_scope: None,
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
        let private_worker = WorkerScope::prepare(&self.config.storage_root)
            .context(stage_context("runtime_initialization", &execution_id))?;
        state.pending.as_mut().unwrap().worker_scope = Some(private_worker.clone());
        if let Some(view_id) = &launch_view {
            begin_launch_intent(&self.store, self.session_id, view_id, &execution_id)?;
        } else if self.borrowed.is_none() {
            bail!("cannot start Code Mode without a recorded view");
        }
        if let Some(view_id) = &launch_view {
            audit.set_view_id(view_id);
        }
        emit_stage(
            accounting.audit.as_deref(),
            &ctx,
            &execution_id,
            self.session_id,
            CodeModePhase::Progress,
            "runtime.initializing",
            &summary,
            &expected,
            opened.elapsed().as_millis(),
            None,
        );
        let runtime_started = Instant::now();
        let child = match self
            .config
            .spawn_worker(private_worker, WorkerAccess::WorkspaceSnapshot)
        {
            Ok(child) => child,
            Err(error) => {
                return Err(error.context(stage_context("runtime_initialization", &execution_id)));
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
        let child = Arc::new(AsyncMutex::new(ManagedChild::from(child)));
        state.pending.as_mut().unwrap().worker = Some(child.clone());
        let mut owner = child.lock().await;
        let stdin = owner.stdin.take().context("worker stdin missing")?;
        let stdout = owner.stdout.take().context("worker stdout missing")?;
        let stderr = owner.stderr.take().context("worker stderr missing")?;
        let kill = owner.cancellation();
        drop(owner);
        let endpoint = ProcessEndpoint {
            process: Box::new(IsolatedWorker {
                child,
                kill,
                reaped: reaped.clone(),
                exit_check,
            }),
            stdin,
            stdout,
            stderr,
        };
        tracing::info!(
            execution_id,
            duration_ms = runtime_started.elapsed().as_millis() as u64,
            "code_mode runtime_initializing"
        );
        emit_stage(
            accounting.audit.as_deref(),
            &ctx,
            &execution_id,
            self.session_id,
            CodeModePhase::Progress,
            "execution.running",
            &summary,
            &expected,
            opened.elapsed().as_millis(),
            None,
        );
        drop(state);
        let (response, cause, close, timed_out, ran_unreviewed_writer) = {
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
                .with_parent(agent_kernel::code_mode::CONTROL_TOOL_NAME)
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
            let mut ran_unreviewed_writer = false;
            let response = loop {
                tokio::select! {
                    biased;
                    response = &mut runtime => break response,
                    Some(job) = jobs.next(), if !jobs.is_empty() => {
                        let (outcome, tracked) = job;
                        record_completed_operation(
                            accounting.audit.as_deref(),
                            &outcome,
                            &tracked,
                        )?;
                        emit_stage(
                            accounting.audit.as_deref(),
                            &ctx,
                            &execution_id,
                            self.session_id,
                            CodeModePhase::Progress,
                            "tool.completed",
                            &tracked.operation,
                            &expected,
                            tracked.started.elapsed().as_millis(),
                            None,
                        );
                        count_outcome(&outcome, accounting, &observer);
                    }
                    Some(call) = rx.recv() => {
                        if !observer.accepting.load(Ordering::Acquire) || reserved >= limits.max_tool_calls {
                            let _ = call.reply.send(Err(tool_error("execution admission is closed")));
                            continue;
                        }
                        reserved += 1;
                        let native_parts = call.native.as_ref().map(native::spec);
                        ran_unreviewed_writer |= native_parts.as_ref().is_some_and(|(spec, _, _)| {
                            spec.class == agent_kernel::tools::registry::ToolClass::Process
                        }) || (native_parts.is_none()
                            && !matches!(
                                call.request.call.name.as_str(),
                                "fuzzy_patch"
                                    | "apply_patch"
                                    | "smart_read"
                                    | "list_dir"
                                    | "smart_grep"
                                    | "glob"
                                    | "outline"
                                    | "todo"
                                    | "remember"
                                    | "recall"
                            ));
                        let tracked = TrackedCall {
                            operation_id: call.operation_id,
                            operation: native_parts
                                .as_ref()
                                .map(|(spec, _, _)| spec.name.to_string())
                                .unwrap_or_else(|| "tools.call".into()),
                            name: native_parts.is_none().then(|| call.request.call.name.clone()),
                            tool_call_id: call.request.call.id.clone(),
                            started: Instant::now(),
                            native: call.native.is_some(),
                        };
                        note_operation(accounting.audit.as_deref(), accepted_operation(&tracked));
                        emit_stage(
                            accounting.audit.as_deref(),
                            &ctx,
                            &execution_id,
                            self.session_id,
                            CodeModePhase::Progress,
                            "tool.started",
                            &tracked.operation,
                            &expected,
                            opened.elapsed().as_millis(),
                            None,
                        );
                        let gateway = &gateway;
                        jobs.push(async move {
                            let outcome = if let Some((spec, policy_name, _)) = native_parts {
                                gateway.invoke_native(call.request, spec, policy_name).await
                            } else {
                                gateway.invoke(call.request).await
                            };
                            let reply = if outcome.ok() {
                                Ok(serde_json::from_str(&outcome.content).unwrap_or_else(|_| Value::String(outcome.content.clone())))
                            } else {
                                Err(CodeModeError::new(
                                    if tracked.native {
                                        agent_code_mode::ErrorKind::Native
                                    } else {
                                        agent_code_mode::ErrorKind::Tool
                                    },
                                    &outcome.content,
                                ))
                            };
                            let _ = call.reply.send(reply);
                            (outcome, tracked)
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
            let mut user_cancelled = ctx.io.cancel.load(Ordering::Acquire);
            if !user_cancelled {
                emit_stage(
                    accounting.audit.as_deref(),
                    &ctx,
                    &execution_id,
                    self.session_id,
                    CodeModePhase::Progress,
                    "collecting.results",
                    &summary,
                    &expected,
                    opened.elapsed().as_millis(),
                    None,
                );
            }
            while !jobs.is_empty() {
                tokio::select! {
                    biased;
                    _ = wait_cancel(Some(ctx.io.cancel.clone())), if !user_cancelled => {
                        observer.cancel();
                        user_cancelled = true;
                    }
                    Some((outcome, tracked)) = jobs.next() => {
                        record_completed_operation(
                            accounting.audit.as_deref(),
                            &outcome,
                            &tracked,
                        )?;
                        emit_stage(
                            accounting.audit.as_deref(),
                            &ctx,
                            &execution_id,
                            self.session_id,
                            CodeModePhase::Progress,
                            "tool.completed",
                            &tracked.operation,
                            &expected,
                            tracked.started.elapsed().as_millis(),
                            None,
                        );
                        count_outcome(&outcome, accounting, &observer);
                    }
                }
            }
            drop(jobs);
            let close = match &scope {
                Some(scope) => scope.close().await,
                None => Ok(()),
            };

            let cause = observer
                .cause
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone();
            let timed_out = response.is_err();
            (
                response.ok(),
                cause,
                close,
                timed_out,
                ran_unreviewed_writer,
            )
        };
        let mut state = self.state.lock().await;
        if timed_out {
            emit_stage(
                accounting.audit.as_deref(),
                &ctx,
                &execution_id,
                self.session_id,
                CodeModePhase::Progress,
                "execution.timed_out",
                &summary,
                &expected,
                opened.elapsed().as_millis(),
                None,
            );
        }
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
            let mut replay = json!({"execution_id": execution_id, "invocation": "drain_pending",
                "publication": "retained", "audit_error": audit.error().is_some(),
                "worker_reaped": reaped.load(Ordering::Acquire), "attempted_calls": attempted});
            attach_replay(&mut replay, &audit);
            return Ok(CodeModeOutcome {
                empty_program: false,
                model_result: replay.to_string(),
                is_error: true,
                attempted_calls: attempted,
                stop_reason,
            });
        }
        let artifact = if let Some(response) = &response {
            Some(audit.artifact("response", response)?)
        } else {
            let kind = if timed_out {
                "timeout"
            } else if cause == Some(ControllerStopCause::ParentCancelled) {
                "cancelled"
            } else {
                "worker_crash"
            };
            audit.set_error(json!({"kind": kind, "message": kind}));
            None
        };
        // Drop every invocation context before asking the actual lease owner to seal.
        state.pending.as_mut().unwrap().scope.take();
        drop(scope);
        if let Some(borrowed) = &self.borrowed {
            let mut result = json!({
                "execution_id": execution_id,
                "agent_id": audit.agent_id,
                "summary": summary,
                "expected_effect": expected,
                "invocation": if success { "completed" } else { "failed" },
                "attempted_calls": attempted,
                "result": program_result(response.as_ref().and_then(|r| r.output.as_ref())),
                "output": artifact,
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
            attach_replay(&mut result, &audit);
            state.pending.take();
            emit_stage(
                accounting.audit.as_deref(),
                &ctx,
                &execution_id,
                self.session_id,
                CodeModePhase::Finished,
                if success {
                    "execution.completed"
                } else if cause == Some(ControllerStopCause::ParentCancelled) {
                    "execution.cancelled"
                } else {
                    "execution.failed"
                },
                &summary,
                &expected,
                opened.elapsed().as_millis(),
                Some(success),
            );
            return Ok(CodeModeOutcome {
                empty_program: false,
                model_result: result.to_string(),
                is_error: !success,
                attempted_calls: attempted,
                stop_reason,
            });
        }
        let view = state.view.as_mut().unwrap();
        let publication = if !success || view.requires_publication_decision() {
            json!({"publication": "awaiting_user_decision"})
        } else if view.state() == SnapshotState::Prepared && view.try_seal()?.is_none() {
            pending_publication(view, ctx.tool_ctx).await?
        } else {
            audit.event(&json!({"phase": "pre_publication", "approval": "tool_approvals"}))?;
            self.persist_view(
                &mut state,
                None,
                ExecutionViewPhase::Publishing,
                ExecutionViewAuthority::Execution,
            )?;
            let permissions = ctx.engine.permissions_writer();
            let live_mode = permissions
                .read()
                .map(|g| g.mode())
                .unwrap_or(agent_kernel::permissions::PermissionMode::DontAsk);
            let view = state.view.as_mut().unwrap();
            match view
                .check_auto_publish(live_mode, ran_unreviewed_writer)
                .and_then(|()| {
                    view.publish(ctx.tool_ctx, PublicationApproval::ToolApprovals, || {
                        ctx.tool_ctx
                            .cancel
                            .as_ref()
                            .is_some_and(|c| c.load(Ordering::Acquire))
                            || permissions.read().map_or(true, |g| {
                                matches!(
                                    g.mode(),
                                    agent_kernel::permissions::PermissionMode::ReadOnly
                                        | agent_kernel::permissions::PermissionMode::DontAsk
                                )
                            })
                    })
                }) {
                Ok(report) => {
                    if view.state() != SnapshotState::Published {
                        view.retain_for_user_decision();
                    }
                    publication_report(view, &report)
                }
                Err(_) => {
                    view.retain_for_user_decision();
                    json!({"publication": "awaiting_user_decision", "reason": "permission_or_conflict"})
                }
            }
        };
        state.publication = Some(publication.clone());
        accounting.publication = Some(publication.clone());
        let mut result = json!({
            "execution_id": execution_id,
            "summary": summary,
            "expected_effect": expected,
            "invocation": if success { "completed" } else { "failed" },
            "error_kind": response.as_ref().and_then(|r| r.error.as_ref()).map(|e| e.kind),
            "controller_stop": format!("{cause:?}"),
            "attempted_calls": attempted,
            "result": program_result(response.as_ref().and_then(|r| r.output.as_ref())),
            "output": artifact,
            "view": publication,
        });
        let status = if success {
            ExecutionStatus::Completed
        } else if cause == Some(ControllerStopCause::ParentCancelled) {
            ExecutionStatus::Cancelled
        } else {
            ExecutionStatus::Failed
        };
        if let Err(error) = audit.finish(status, &result) {
            state.view.as_mut().unwrap().retain_for_user_decision();
            return Err(error);
        }
        attach_replay(&mut result, &audit);
        let view = state.view.as_ref().unwrap();
        let published = view.state() == SnapshotState::Published;
        let phase = if published {
            ExecutionViewPhase::Closed
        } else if view.state() == SnapshotState::RecoveryRequired {
            ExecutionViewPhase::RecoveryRequired
        } else {
            ExecutionViewPhase::AwaitingDecision
        };
        // Active services keep the snapshot open; their manifest is recorded at quiescence.
        if view.state() != SnapshotState::Prepared {
            self.persist_view(
                &mut state,
                Some(&publication),
                phase,
                ExecutionViewAuthority::Execution,
            )?;
        } else if view.requires_publication_decision() && view.retain_private().is_ok() {
            self.persist_view(
                &mut state,
                Some(&publication),
                phase,
                ExecutionViewAuthority::Execution,
            )?;
        }
        if published {
            state.view.take();
            state.view_id.take();
            cleanup_closed_view(&self.store, self.session_id, &self.config.storage_root);
        }
        state.pending.take();
        emit_stage(
            accounting.audit.as_deref(),
            &ctx,
            &execution_id,
            self.session_id,
            CodeModePhase::Finished,
            if success {
                "execution.completed"
            } else if cause == Some(ControllerStopCause::ParentCancelled) {
                "execution.cancelled"
            } else {
                "execution.failed"
            },
            &summary,
            &expected,
            opened.elapsed().as_millis(),
            Some(success),
        );
        tracing::info!(
            execution_id,
            duration_ms = opened.elapsed().as_millis() as u64,
            success,
            "code_mode execution_completed"
        );
        Ok(CodeModeOutcome {
            empty_program: false,
            model_result: result.to_string(),
            is_error: !success,
            attempted_calls: attempted,
            stop_reason,
        })
    }

    async fn cancelled_outcome(
        &self,
        ctx: &CodeModeContext<'_>,
        execution_id: &str,
        summary: &str,
        expected: &str,
        opened: Instant,
        stage: &str,
    ) -> Result<CodeModeOutcome> {
        emit_stage(
            None,
            ctx,
            execution_id,
            self.session_id,
            agent_ipc::code_mode::CodeModePhase::Finished,
            "execution.cancelled",
            summary,
            expected,
            opened.elapsed().as_millis(),
            Some(false),
        );
        tracing::info!(
            execution_id,
            stage,
            duration_ms = opened.elapsed().as_millis() as u64,
            "code_mode execution_cancelled"
        );
        Ok(CodeModeOutcome {
            empty_program: false,
            model_result: json!({
                "invocation": "failed",
                "stage": stage,
                "error_code": "CANCELLED",
                "reason": "cancelled by user",
                "summary": summary,
                "expected_effect": expected,
            })
            .to_string(),
            is_error: true,
            attempted_calls: 0,
            stop_reason: Some(InvocationStopReason::Cancelled),
        })
    }

    fn retain_for_user_decision(&self, state: &mut SessionState) {
        if let Some(borrowed) = &self.borrowed {
            borrowed.decision.store(true, Ordering::Release);
        }
        if let Some(view) = state.view.as_mut() {
            view.retain_for_user_decision();
        }
        if let Ok(Some(current)) = self.store.execution_view_control(self.session_id) {
            if !current.needs_user_decision {
                if let Some(revision) = current.revision.checked_add(1) {
                    let next = ExecutionViewControl {
                        revision,
                        needs_user_decision: true,
                        ..current.clone()
                    };
                    if let Err(error) = self.store.compare_exchange_execution_view(
                        self.session_id,
                        current.revision,
                        &next,
                        ExecutionViewAuthority::Execution,
                    ) {
                        tracing::error!("Code Mode decision latch was not recorded: {error}");
                    }
                }
            }
        }
    }

    async fn clean_pending(&self, state: &mut SessionState) -> bool {
        let Some(pending) = &state.pending else {
            return true;
        };
        let scope_closed = match &pending.scope {
            Some(scope) => scope.close().await.is_ok(),
            None => true,
        };
        if let Some(worker) = &pending.worker {
            if !pending.reaped.load(Ordering::Acquire) {
                let settled = tokio::time::timeout(self.config.drain_timeout, async {
                    let mut worker = worker.lock().await;
                    worker.start_kill()?;
                    worker.wait().await
                })
                .await;
                if matches!(settled, Ok(Ok(_))) {
                    pending.reaped.store(true, Ordering::Release);
                }
            }
        }
        let reaped = (pending.worker.is_none() || pending.reaped.load(Ordering::Acquire))
            && pending.worker_scope.as_ref().is_none_or(|scope| {
                scope
                    .effective_grants()
                    .iter()
                    .all(|grants| grants.is_quiescent())
            });
        if scope_closed && reaped {
            let view_id = self
                .borrowed
                .as_ref()
                .map(|v| v.view_id.as_str())
                .or(state.view_id.as_deref());
            if let Some(view_id) = view_id {
                if update_launches(&self.store, self.session_id, view_id, |entries| {
                    entries.retain(|entry| entry.execution_id != pending.audit.execution_id)
                })
                .is_err()
                {
                    return false;
                }
            }
            true
        } else {
            let _ = pending
                .audit
                .event(&json!({"phase":"drain_pending","worker_reaped":reaped}));
            if let Ok(Some(control)) = self.store.execution_view_control(self.session_id) {
                let _ = mark_view_recovery(&self.store, self.session_id, &control);
            }
            false
        }
    }
}

impl Drop for HostCodeModeHandler {
    fn drop(&mut self) {
        if self.borrowed.is_some() {
            return;
        }
        let state = self.state.get_mut();
        // A handler is created even for an unused composer. On its final
        // drop there can be no launch to reconcile if the handler never
        // ran and no state directory exists. Do not queue a blocking read
        // behind another writer just to establish that again.
        let runs = self.runs.get_mut();
        if state.view.is_none()
            && state.view_id.is_none()
            && state.pending.is_none()
            && state.revision == 0
            && runs.inflight.is_none()
            && runs.done.is_empty()
            && matches!(self.store.has_session_state_dir(self.session_id), Ok(false))
        {
            return;
        }
        let _ = settle_open_launches(&self.store, self.session_id);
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
                    state.publication.as_ref(),
                    None,
                    ExecutionViewAuthority::Execution,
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
    let Ok(Some(mut control)) = store.execution_view_control(session_id) else {
        return RestoredView {
            view: None,
            view_id: None,
            revision: 0,
        };
    };
    if control.phase == ExecutionViewPhase::Publishing {
        let _ = mark_view_recovery(store, session_id, &control);
        if let Ok(Some(updated)) = store.execution_view_control(session_id) {
            control = updated;
        }
    }
    if !control.needs_user_decision {
        return RestoredView {
            view: None,
            view_id: None,
            revision: control.revision,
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
                .map_err(|error| husk_store::ExecutionError::Corrupt(error.to_string()))
        }) {
        Ok(mut view) => {
            view.retain_for_user_decision();
            RestoredView {
                view: Some(view),
                view_id: Some(control.view_id),
                revision: control.revision,
            }
        }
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
    publication: Option<&Value>,
    phase: Option<ExecutionViewPhase>,
    authority: ExecutionViewAuthority,
) -> Result<u64> {
    let Some(view_id) = view_id else {
        bail!("retained view has no identity");
    };
    let current = store
        .execution_view_control(session_id)
        .map_err(|error| anyhow::anyhow!(error))?;
    let previous = current
        .as_ref()
        .filter(|control| control.view_id == view_id)
        .and_then(|control| control.manifest.as_deref())
        .map(|name| store.execution_view_manifest(session_id, name))
        .transpose()
        .map_err(|error| anyhow::anyhow!(error))?;
    let mut manifest = retained_manifest(workspace, decision, record);
    if let Some(report) =
        publication.or_else(|| previous.as_ref().and_then(|v| v.get("publication")))
    {
        manifest["publication"] = report.clone();
    }
    let name = store
        .retain_execution_view_manifest(session_id, view_id, &manifest)
        .map_err(|error| anyhow::anyhow!(error))?;
    let expected = current.as_ref().map_or(0, |control| control.revision);
    let blocked = current.as_ref().is_some_and(|control| {
        matches!(
            control.phase,
            ExecutionViewPhase::RecoveryRequired | ExecutionViewPhase::Publishing
        ) || control.in_flight_execution.is_some()
    });
    let needs_user_decision = phase
        .as_ref()
        .is_none_or(|phase| *phase != ExecutionViewPhase::Closed && (decision || blocked));
    let phase = phase.unwrap_or(if blocked {
        ExecutionViewPhase::RecoveryRequired
    } else {
        ExecutionViewPhase::AwaitingDecision
    });
    let next = ExecutionViewControl {
        view_id: view_id.to_owned(),
        revision: expected.checked_add(1).context("view revision overflow")?,
        phase,
        needs_user_decision,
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
        .compare_exchange_execution_view(session_id, expected, &next, authority)
        .map_err(|error| anyhow::anyhow!(error))?;
    Ok(next.revision)
}

fn mark_view_recovery(
    store: &SessionStore,
    session_id: i64,
    current: &ExecutionViewControl,
) -> Result<(), husk_store::ExecutionError> {
    if current.phase == ExecutionViewPhase::RecoveryRequired {
        return Ok(());
    }
    let next = ExecutionViewControl {
        phase: ExecutionViewPhase::RecoveryRequired,
        needs_user_decision: true,
        revision: current
            .revision
            .checked_add(1)
            .ok_or_else(|| husk_store::ExecutionError::Invalid("view revision overflow".into()))?,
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
        "version": 2,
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
        "source_mode":root.source_mode,
        "original":root.original.iter().map(|entry|json!({
            "path":NativePath::from_path(&entry.path),"directory":entry.directory,
            "identity":[entry.identity.0,entry.identity.1],"mode":entry.mode,
        })).collect::<Vec<_>>(),
    })
}

fn decode_retained_view(value: &Value) -> Result<SessionExecutionView> {
    if value.get("version").and_then(Value::as_u64) != Some(2) {
        bail!("retained view lacks a supported original-identity inventory; recovery is required");
    }
    let workspace = native_path(value.get("workspace").context("missing workspace")?)?;
    let decision = value
        .get("needs_user_decision")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let record = decode_snapshot(value)?;
    SessionExecutionView::reopen_retained(&workspace, &record, decision)
}

// Only a durable Closed transition permits reclamation. Recheck it on
// startup in case the host exited between committing and removing the copy.
fn cleanup_closed_view(store: &SessionStore, session_id: i64, storage: &std::path::Path) {
    let cleanup = || -> Result<()> {
        let Some(control) = store.execution_view_control(session_id)? else {
            return Ok(());
        };
        if control.phase != ExecutionViewPhase::Closed
            || control.needs_user_decision
            || control.in_flight_execution.is_some()
        {
            return Ok(());
        }
        let Some(name) = control.manifest.as_deref() else {
            return Ok(());
        };
        let value = store.execution_view_manifest(session_id, name)?;
        let record = decode_snapshot(&value)?;
        if record.container.parent() != Some(storage.canonicalize()?.as_path())
            || !record
                .container
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with(".korei-execution-"))
        {
            bail!("unexpected closed snapshot location");
        }
        if record.container.try_exists()? {
            WorkspaceSnapshot::discard_retained(&record)?;
        }
        Ok(())
    };
    if let Err(error) = cleanup() {
        tracing::warn!(%error,session_id,"closed snapshot cleanup deferred");
    }
}

fn decode_snapshot(value: &Value) -> Result<RetainedSnapshot> {
    if value["version"].as_u64() != Some(2) {
        bail!("unsupported snapshot manifest");
    }
    Ok(RetainedSnapshot {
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
    })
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
        source_mode: u32::try_from(
            value
                .get("source_mode")
                .and_then(Value::as_u64)
                .context("missing source permissions")?,
        )?,
        original: value
            .get("original")
            .and_then(Value::as_array)
            .context("missing original identity inventory")?
            .iter()
            .map(|entry| {
                Ok(RetainedEntry {
                    path: native_path(entry.get("path").context("missing original path")?)?,
                    directory: entry
                        .get("directory")
                        .and_then(Value::as_bool)
                        .context("missing entry type")?,
                    identity: identity_pair(
                        entry.get("identity").context("missing original identity")?,
                    )?,
                    mode: u32::try_from(
                        entry
                            .get("mode")
                            .and_then(Value::as_u64)
                            .context("missing original permissions")?,
                    )?,
                })
            })
            .collect::<Result<_>>()?,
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
        if ctx.control_call.name == agent_kernel::code_mode::SCRIPT_TOOL_NAME {
            return self.execute_script(request, ctx).await;
        }
        let call_id = ctx.control_call.id.clone();
        let request_id = ctx.request_id;
        let ui = ctx.io.ui_tx.clone();
        let key = RunKey {
            request_id,
            digest: xxhash_rust::xxh3::xxh3_128(
                &serde_json::to_vec(&request).expect("JSON request"),
            ),
        };
        let admission = self.runs.lock().await.admit(key);
        match admission {
            Admit::Conflict => {
                return host_failure(
                    "queued",
                    "CODE_MODE_REQUEST_CONFLICT",
                    "request identity reused with different inputs",
                )
            }
            Admit::Cached(run) => return run.into_outcome(),
            Admit::Wait(rx) => {
                return match rx.await {
                    Ok(run) => run.into_outcome(),
                    Err(_) => host_failure(
                        "queued",
                        "CODE_MODE_RETRY_LOST",
                        "code mode execution ended before this retry",
                    ),
                };
            }
            Admit::Busy => {
                return host_failure(
                    "queued",
                    "CODE_MODE_BUSY",
                    "this session is already running a code mode program",
                );
            }
            Admit::Start => {}
        }
        let started = Instant::now();
        let mut accounting = Accounting::default();
        let mut outcome = match self.execute_inner(ctx, request, &mut accounting).await {
            Ok(outcome) => outcome,
            Err(error) => {
                let detail = format!("{error:#}");
                let stage = stage_of(&detail);
                let exhausted = session_limit(&error);
                if exhausted {
                    accounting.stop_reason = Some(InvocationStopReason::SessionCapacity);
                }
                let code = if exhausted {
                    "SESSION_CAPACITY"
                } else {
                    error_code(&detail)
                };
                tracing::error!(
                    tool_call_id = %call_id,
                    session_id = self.session_id,
                    stage,
                    error_code = code,
                    duration_ms = started.elapsed().as_millis() as u64,
                    "code_mode execution_failed"
                );
                if let Some(execution_id) = accounting
                    .execution_id
                    .as_deref()
                    .or_else(|| execution_id_of(&detail))
                    .or_else(|| {
                        accounting
                            .audit
                            .as_ref()
                            .map(|audit| audit.execution_id.as_str())
                    })
                {
                    emit_failed(
                        &ui,
                        execution_id,
                        &call_id,
                        request_id,
                        self.session_id,
                        accounting
                            .audit
                            .as_ref()
                            .map_or("main", |audit| audit.agent_id.as_str()),
                        stage,
                    );
                }
                let mut state = self.state.lock().await;
                let cleaned = self.clean_pending(&mut state).await;
                let started = state
                    .pending
                    .as_ref()
                    .is_some_and(|pending| pending.worker.is_some());
                let keep = state.view.is_some()
                    && (!cleaned
                        || !accounting.created_view
                        || started
                        || state
                            .view
                            .as_ref()
                            .is_some_and(|view| view.requires_publication_decision()));
                let publication = if keep {
                    self.retain_for_user_decision(&mut state);
                    "retained"
                } else {
                    let view_id = state.view_id.take();
                    if let Some(view) = state.view.take() {
                        if let Err(rollback_error) = view.rollback() {
                            tracing::error!(
                                "Code Mode abandoned view could not roll back: {rollback_error:#}"
                            );
                        }
                    }
                    state.pending.take();
                    if let Some(view_id) = view_id.as_deref() {
                        if let Err(close_error) =
                            close_execution_view(&self.store, self.session_id, view_id)
                        {
                            tracing::error!(
                                "Code Mode abandoned view was not closed: {close_error:#}"
                            );
                        }
                    }
                    "none"
                };
                if let Some(report) = accounting
                    .publication
                    .as_ref()
                    .filter(|v| v["applied"].as_array().is_some_and(|a| !a.is_empty()))
                {
                    let mut result = json!({"execution_id":accounting.execution_id,"invocation":"completed",
                        "view":report, "audit_error":true, "error_code":"PUBLICATION_RECOVERY",
                        "reason":"Changes already applied. Check publication_report before continuing. Do not retry."});
                    if let Some(audit) = &accounting.audit {
                        attach_replay(&mut result, audit);
                    }
                    CodeModeOutcome {
                        empty_program: false,
                        model_result: result.to_string(),
                        is_error: true,
                        attempted_calls: accounting.attempted,
                        stop_reason: Some(InvocationStopReason::PublicationRecovery),
                    }
                } else {
                    let mut reason = format!("{error:#}").replace('\n', " ");
                    if reason.chars().count() > 300 {
                        reason = reason.chars().take(300).collect();
                    }
                    CodeModeOutcome {
                        empty_program: false,
                        model_result: json!({
                            "execution_id":accounting.execution_id,
                            "invocation": "failed",
                            "publication": publication,
                            "stage": stage,
                            "error_code": code,
                            "reason": reason
                        })
                        .to_string(),
                        is_error: true,
                        attempted_calls: accounting.attempted,
                        stop_reason: accounting.stop_reason,
                    }
                }
            }
        };
        if let Some(audit) = &accounting.audit {
            let mut state = self.state.lock().await;
            if state.pending.is_some() && self.clean_pending(&mut state).await {
                state.pending.take();
            }
            if !audit.finished() && state.pending.is_none() {
                let status = if outcome.stop_reason == Some(InvocationStopReason::Cancelled) {
                    ExecutionStatus::Cancelled
                } else if outcome.stop_reason == Some(InvocationStopReason::PublicationRecovery) {
                    ExecutionStatus::Completed
                } else {
                    ExecutionStatus::Failed
                };
                if let Err(error) = audit.finish(
                    status,
                    &json!({"view":accounting.publication, "attempted_calls":accounting.attempted}),
                ) {
                    self.retain_for_user_decision(&mut state);
                    state.pending = Some(PendingExecution {
                        scope: None,
                        audit: audit.clone(),
                        worker: None,
                        worker_scope: None,
                        reaped: Arc::new(AtomicBool::new(true)),
                    });
                    tracing::error!("Code Mode preparation terminal audit failed: {error:#}");
                }
            }
            if self.borrowed.is_none()
                && state.view.as_ref().is_some_and(|view| {
                    view.requires_publication_decision() && view.retain_private().is_ok()
                })
            {
                let phase = self
                    .store
                    .execution_view_control(self.session_id)
                    .ok()
                    .flatten()
                    .filter(|control| {
                        matches!(
                            control.phase,
                            ExecutionViewPhase::RecoveryRequired | ExecutionViewPhase::Publishing
                        )
                    })
                    .map(|_| ExecutionViewPhase::RecoveryRequired)
                    .unwrap_or(ExecutionViewPhase::AwaitingDecision);
                if let Err(error) =
                    self.persist_view(&mut state, None, phase, ExecutionViewAuthority::Execution)
                {
                    tracing::error!("Code Mode decision view was not retained: {error:#}");
                }
            }
        }
        if outcome.stop_reason.is_none()
            && accounting.audit.as_ref().is_some_and(|audit| {
                audit
                    .state
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .capacity_exhausted
            })
        {
            outcome.stop_reason = Some(InvocationStopReason::SessionCapacity);
        }
        self.runs.lock().await.finish_run(key, &outcome);
        outcome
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
    let change = |change: &agent_sandbox::snapshot::SnapshotChange| {
        json!({
        "root":format!("{:?}",change.root), "path":change.path.to_string_lossy(),
            "native_path":NativePath::from_path(&change.path), "kind":format!("{:?}",change.kind)
        })
    };
    json!({"publication": match view.state() {
            SnapshotState::Published => "published",
            SnapshotState::RecoveryRequired => "recovery_required",
            _ => "pending",
        },
        "applied": report.applied.iter().map(change).collect::<Vec<_>>(),
        "conflicts": report.conflicts.iter().map(|c|json!({"change":change(&c.change),"reason":c.reason})).collect::<Vec<_>>(),
        "cancelled": report.cancelled,
        "recovery_required":report.recovery_required.iter().map(|r|json!({
            "root":format!("{:?}",r.root),"target":r.target.to_string_lossy(),"directory":r.directory.to_string_lossy(),
            "native_target":NativePath::from_path(&r.target),
            "native_directory":NativePath::from_path(&r.directory),"reason":r.reason})).collect::<Vec<_>>(),
        "recovery_material":report.recovery_material.iter().map(|p|json!({
            "path":p.to_string_lossy(),"native_path":NativePath::from_path(p)})).collect::<Vec<_>>()})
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
    audit: Option<Arc<ExecutionAudit>>,
    created_view: bool,
    execution_id: Option<String>,
    publication: Option<Value>,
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
    native: Option<agent_code_mode::NativeRequest>,
    operation_id: u64,
    reply: oneshot::Sender<Result<Value, CodeModeError>>,
}

struct TrackedCall {
    operation_id: u64,
    operation: String,
    name: Option<String>,
    tool_call_id: String,
    started: Instant,
    native: bool,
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
                native: None,
                operation_id: context.request_id(),
                reply: tx,
            })
            .map_err(|_| tool_error("execution admission is closed"))?;
        rx.await
            .map_err(|_| tool_error("gateway drain remains pending"))?
    }

    async fn native(
        &self,
        context: &BridgeRequestContext,
        request: agent_code_mode::NativeRequest,
    ) -> Result<Value, CodeModeError> {
        request.validate()?;
        if !self.observer.accepting.load(Ordering::Acquire) {
            return Err(tool_error("execution admission is closed"));
        }
        let (spec, _, args) = native::spec(&request);
        let id = format!("{}:{}", self.observer.execution_id, context.request_id());
        let (tx, rx) = oneshot::channel();
        self.tx
            .send(BridgeCall {
                request: InvocationRequest {
                    call: ToolCall {
                        id: id.clone(),
                        name: spec.name.into(),
                        arguments: args.to_string(),
                    },
                    metadata: InvocationMetadata {
                        invocation_id: id,
                        ..Default::default()
                    },
                    observation_only: false,
                    rejection: None,
                },
                native: Some(request),
                operation_id: context.request_id(),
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

fn accepted_operation(tracked: &TrackedCall) -> Value {
    json!({
        "id": tracked.operation_id,
        "operation": tracked.operation,
        "name": tracked.name,
        "state": "accepted",
        "tool_call_id": tracked.tool_call_id,
    })
}

fn note_operation(audit: Option<&ExecutionAudit>, operation: Value) {
    if let Some(audit) = audit {
        audit.set_operation(operation);
    }
}

fn record_completed_operation(
    audit: Option<&ExecutionAudit>,
    outcome: &InvocationOutcome,
    tracked: &TrackedCall,
) -> Result<()> {
    let result = if let Some(audit) = audit {
        let parsed = serde_json::from_str::<Value>(&outcome.content)
            .unwrap_or_else(|_| json!({"text": clip_text(&outcome.content, 4_000)}));
        Some(audit.artifact("operation_result", &parsed)?)
    } else {
        None
    };
    let mut operation = accepted_operation(tracked);
    operation["state"] = json!("completed");
    operation["duration_ms"] = json!(tracked.started.elapsed().as_millis() as u64);
    if !outcome.ok() {
        operation["error_kind"] = json!(if tracked.native { "native" } else { "tool" });
    }
    if let Some(result) = result {
        operation["result"] = result;
    }
    note_operation(audit, operation);
    Ok(())
}

fn publication_summary(view: &Value) -> Value {
    let count = |field: &str| view[field].as_array().map_or(0, Vec::len);
    json!({
        "publication":view["publication"].as_str().map(|s|s.chars().take(48).collect::<String>()),
        "applied_count":count("applied"),"conflict_count":count("conflicts"),
        "recovery_count":count("recovery_required"), "cancelled":view["cancelled"].as_bool()
    })
}

fn attach_replay(result: &mut Value, audit: &ExecutionAudit) {
    if let Some(ui) = audit.last_payload() {
        result["ui"] = ui;
    }
    const MAX: usize = agent_kernel::code_mode::MAX_MODEL_RESULT_BYTES;
    if result.to_string().len() > MAX {
        result["view"] = publication_summary(&result["view"]);
        result["details_omitted"] = json!(true);
    }
    for key in ["ui", "result", "summary", "expected_effect"] {
        if result.to_string().len() <= MAX {
            break;
        }
        result[key] = Value::Null;
    }
}

fn emit_stage(
    audit: Option<&ExecutionAudit>,
    ctx: &CodeModeContext<'_>,
    execution_id: &str,
    session_id: i64,
    phase: agent_ipc::code_mode::CodeModePhase,
    stage: &str,
    summary: &str,
    expected_effect: &str,
    elapsed_ms: u128,
    ok: Option<bool>,
) {
    use agent_ipc::code_mode::{CodeModeEvent, CodeModeIdentity};
    tracing::info!(
        execution_id,
        tool_call_id = %ctx.control_call.id,
        session_id,
        stage,
        elapsed_ms = elapsed_ms as u64,
        "code_mode"
    );
    let tool_stage = stage.starts_with("tool.");
    let mut display = audit
        .map(|audit| {
            audit
                .state
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .display
                .clone()
        })
        .unwrap_or_else(
            || json!({"version":1,"program":null,"response":null,"error":null,"view_id":null}),
        );
    display["stage"] = json!(stage);
    if !tool_stage {
        display["summary"] = json!(clip_text(summary, 500));
        display["expected_effect"] = json!(clip_text(expected_effect, 500));
    }
    display["elapsed_ms"] = json!(elapsed_ms as u64);
    let event = CodeModeEvent {
        identity: CodeModeIdentity {
            execution_id: execution_id.into(),
            call_id: ctx.control_call.id.clone(),
            control_request_id: ctx.request_id,
            parent_call_id: ctx.parent_identity.and_then(|i| i.parent_call_id.clone()),
            session_id: session_id.to_string(),
            agent_id: audit
                .map(|audit| audit.agent_id.clone())
                .unwrap_or_else(|| {
                    ctx.parent_identity
                        .map_or_else(|| "main".into(), |i| i.agent_id.clone())
                }),
            trace_id: ctx.parent_identity.and_then(|i| i.trace_id.clone()),
        },
        phase,
        request_id: None,
        summary: stage.into(),
        display: Some(display.clone()),
        ok,
    };
    if let Ok(mut event) = event.into_ui_event() {
        if let Some(audit) = audit {
            if let agent_ipc::events::UiEvent::Custom { payload, .. } = &mut event {
                if audit.finished() {
                    if let Some(saved) = audit
                        .state
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .last_payload
                        .clone()
                    {
                        *payload = saved;
                    }
                } else {
                    if audit
                        .event(&json!({"kind":"display","payload":payload}))
                        .is_err()
                    {
                        return;
                    }
                    let mut state = audit.state.lock().unwrap_or_else(|e| e.into_inner());
                    state.display = display;
                    state.last_payload = Some(payload.clone());
                }
            }
        }
        let _ = ctx.io.ui_tx.send(event);
    }
}

fn intent_text(value: &str, fallback: &str) -> String {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        fallback.to_owned()
    } else {
        clip_text(trimmed, 500)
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

fn program_result(output: Option<&Value>) -> String {
    let Some(value) = output else {
        return String::new();
    };
    let text = match value {
        Value::String(text) => text.clone(),
        Value::Null => return String::new(),
        other => serde_json::to_string_pretty(other).unwrap_or_else(|_| other.to_string()),
    };
    let trimmed = text.trim();
    if trimmed.is_empty() {
        String::new()
    } else {
        clip_text(trimmed, 2000)
    }
}

fn program_hash(source: &str) -> String {
    format!("{:016x}", xxhash_rust::xxh3::xxh3_64(source.as_bytes()))
}

fn stage_context(stage: &str, execution_id: &str) -> String {
    format!("stage={stage} execution_id={execution_id}")
}

fn execution_id_of(detail: &str) -> Option<&str> {
    detail
        .split("execution_id=")
        .nth(1)
        .and_then(|rest| rest.split([' ', '\n']).next())
        .filter(|id| !id.is_empty() && *id != "unassigned")
}

fn emit_failed(
    ui: &agent_kernel::channels::UiSink,
    execution_id: &str,
    call_id: &str,
    request_id: u64,
    session_id: i64,
    agent_id: &str,
    stage: &str,
) {
    use agent_ipc::code_mode::{CodeModeEvent, CodeModeIdentity, CodeModePhase};
    let display = json!({
        "version":1, "program":null,"response":null,"view_id":null,
        "stage": "execution.failed",
        "summary": "",
        "expected_effect": "",
        "elapsed_ms":0,
        "error": {"kind":"host","message":stage},
    });
    if let Ok(event) = (CodeModeEvent {
        identity: CodeModeIdentity {
            execution_id: execution_id.into(),
            call_id: call_id.into(),
            control_request_id: request_id,
            parent_call_id: None,
            session_id: session_id.to_string(),
            agent_id: agent_id.into(),
            trace_id: None,
        },
        phase: CodeModePhase::Finished,
        request_id: None,
        summary: "execution.failed".into(),
        display: Some(display),
        ok: Some(false),
    })
    .into_ui_event()
    {
        let _ = ui.send(event);
    }
}

fn stage_of(detail: &str) -> &str {
    detail
        .split("stage=")
        .nth(1)
        .and_then(|rest| rest.split([' ', '\n']).next())
        .unwrap_or("execution")
}

fn error_code(detail: &str) -> &'static str {
    if detail.contains("source changed during snapshot") {
        "SOURCE_CHANGED_DURING_SNAPSHOT"
    } else if detail.contains("source changed during copy")
        || detail.contains("source file identity changed")
    {
        "SOURCE_CHANGED_DURING_COPY"
    } else if detail.contains("snapshot preparation timed out") {
        "SNAPSHOT_PREPARATION_TIMED_OUT"
    } else if detail.contains("snapshot source byte budget exceeded") {
        "SNAPSHOT_SOURCE_BUDGET_EXCEEDED"
    } else if detail.contains("sync snapshot file")
        || detail.contains("snapshot file sync worker panicked")
    {
        "SNAPSHOT_SYNC_FAILED"
    } else if detail.contains("timed out") {
        "EXECUTION_TIMED_OUT"
    } else if stage_of(detail) == "queued" {
        "CODE_MODE_BUSY"
    } else {
        "CODE_MODE_FAILED"
    }
}

#[cfg(test)]
mod trace_tests {
    use super::*;

    #[tokio::test]
    async fn only_identical_retransmissions_share_a_result() {
        let mut book = RunBook::new();
        let key = RunKey {
            request_id: 1,
            digest: 12,
        };
        let conflict = RunKey { digest: 13, ..key };
        let next = RunKey {
            request_id: 2,
            ..key
        };
        assert!(matches!(book.admit(key), Admit::Start));
        let Admit::Wait(rx) = book.admit(key) else {
            panic!("missing waiter")
        };
        assert!(matches!(book.admit(conflict), Admit::Conflict));
        assert!(matches!(book.admit(next), Admit::Busy));
        book.finish_run(
            key,
            &CodeModeOutcome {
                empty_program: false,
                model_result: "result".into(),
                is_error: false,
                attempted_calls: 1,
                stop_reason: None,
            },
        );
        assert_eq!(rx.await.unwrap().model_result, "result");
        assert!(matches!(book.admit(key), Admit::Cached(_)));
        assert!(matches!(book.admit(conflict), Admit::Conflict));
        assert!(matches!(book.admit(next), Admit::Start));
    }

    #[test]
    fn terminal_record_survives_oversized_optional_display_and_manifest() {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(SessionStore::open(dir.path()).unwrap());
        store
            .upsert_meta(husk_store::SessionMeta {
                id: 1,
                ..Default::default()
            })
            .unwrap();
        let limits = ExecutionLimits {
            page_bytes: 4096,
            ..Default::default()
        };
        let audit =
            ExecutionAudit::begin(store.clone(), 1, "terminal".into(), "main".into(), &limits)
                .unwrap();
        audit.state.lock().unwrap().last_payload = Some(json!({"message":"x".repeat(8192)}));
        let mut result = json!({"view":{"publication":"published","applied":vec!["long-path";3000]},"result":"x".repeat(2000)});
        audit.finish(ExecutionStatus::Completed, &result).unwrap();
        assert_eq!(
            store.execution_info(audit.scope()).unwrap().status,
            ExecutionStatus::Completed
        );
        attach_replay(&mut result, &audit);
        assert!(result.to_string().len() <= agent_kernel::code_mode::MAX_MODEL_RESULT_BYTES);
        assert_eq!(result["view"]["applied_count"], 3000);
    }

    #[test]
    fn failure_detail_keeps_the_stage_and_error_code() {
        let detail = "stage=snapshot_preparation execution_id=abc\nsource changed during snapshot preparation";
        assert_eq!(stage_of(detail), "snapshot_preparation");
        assert_eq!(error_code(detail), "SOURCE_CHANGED_DURING_SNAPSHOT");
        assert_eq!(
            error_code("stage=snapshot_preparation snapshot preparation timed out"),
            "SNAPSHOT_PREPARATION_TIMED_OUT"
        );
        assert_eq!(
            error_code("stage=snapshot_preparation snapshot source byte budget exceeded"),
            "SNAPSHOT_SOURCE_BUDGET_EXCEEDED"
        );
        assert_eq!(
            error_code("stage=snapshot_preparation sync snapshot file: input/output error"),
            "SNAPSHOT_SYNC_FAILED"
        );
        assert_eq!(stage_of("worker_start_failed"), "execution");
        assert_eq!(error_code("worker_start_failed"), "CODE_MODE_FAILED");
    }

    #[test]
    fn new_view_launch_does_not_inherit_a_closed_views_manifest() {
        let temp = tempfile::tempdir().unwrap();
        let store = SessionStore::open_at(temp.path(), &temp.path().join("store")).unwrap();
        store
            .upsert_meta(husk_store::SessionMeta {
                id: 1,
                ..Default::default()
            })
            .unwrap();
        let manifest = store
            .retain_execution_view_manifest(1, "old", &json!({"old":true}))
            .unwrap();
        store
            .compare_exchange_execution_view(
                1,
                0,
                &ExecutionViewControl {
                    view_id: "old".into(),
                    revision: 1,
                    phase: ExecutionViewPhase::Closed,
                    needs_user_decision: false,
                    manifest: Some(manifest),
                    in_flight_execution: None,
                    recovery_refs: vec![],
                },
                ExecutionViewAuthority::UserDecision,
            )
            .unwrap();
        begin_launch_intent(&store, 1, "new", "execution").unwrap();
        let control = store.execution_view_control(1).unwrap().unwrap();
        assert_eq!(control.view_id, "new");
        assert!(control.manifest.is_none());
        assert!(!control.needs_user_decision);
        assert_eq!(control.in_flight_execution.as_deref(), Some("execution"));
    }
}

fn host_failure(stage: &str, code: &str, reason: &str) -> CodeModeOutcome {
    CodeModeOutcome {
        empty_program: false,
        model_result: json!({
            "invocation": "failed",
            "stage": stage,
            "error_code": code,
            "reason": reason,
        })
        .to_string(),
        is_error: true,
        attempted_calls: 0,
        stop_reason: None,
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

fn release_finished_view(store: &SessionStore, session_id: i64) -> Result<()> {
    let Some(control) = store
        .execution_view_control(session_id)
        .map_err(|error| anyhow::anyhow!(error))?
    else {
        return Ok(());
    };
    if control.needs_user_decision
        || control.phase == ExecutionViewPhase::RecoveryRequired
        || control.in_flight_execution.is_some()
        || control.phase == ExecutionViewPhase::Closed
    {
        return Ok(());
    }
    close_execution_view(store, session_id, &control.view_id)
}

fn close_execution_view(store: &SessionStore, session_id: i64, view_id: &str) -> Result<()> {
    let Some(current) = store
        .execution_view_control(session_id)
        .map_err(|error| anyhow::anyhow!(error))?
    else {
        return Ok(());
    };
    if current.view_id != view_id || current.phase == ExecutionViewPhase::Closed {
        return Ok(());
    }
    if current.needs_user_decision || current.phase == ExecutionViewPhase::RecoveryRequired {
        bail!("private view still needs a decision");
    }
    let next = ExecutionViewControl {
        view_id: current.view_id.clone(),
        revision: current
            .revision
            .checked_add(1)
            .context("view revision overflow")?,
        phase: ExecutionViewPhase::Closed,
        needs_user_decision: false,
        manifest: None,
        in_flight_execution: None,
        recovery_refs: Vec::new(),
    };
    store
        .compare_exchange_execution_view(
            session_id,
            current.revision,
            &next,
            ExecutionViewAuthority::Execution,
        )
        .map_err(|error| anyhow::anyhow!(error))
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
    let owner = current.as_ref().filter(|control| {
        control.view_id == view_id && control.phase != ExecutionViewPhase::Closed
    });
    let mut entries = owner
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
    let needs = owner.is_some_and(|control| control.needs_user_decision);
    let blocked = entries.iter().any(|entry| entry.unprovable);
    let recovering = owner.is_some_and(|control| {
        matches!(
            control.phase,
            ExecutionViewPhase::RecoveryRequired | ExecutionViewPhase::Publishing
        )
    });
    let snapshot = owner.and_then(|control| control.manifest.clone());
    let phase = if blocked || recovering {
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
        needs_user_decision: needs || blocked || recovering,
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
    /// Set without the child mutex. `wait` holds that mutex for the whole
    /// run, so `try_lock` in `start_kill` always failed and the process lived
    /// on after the turn was marked interrupted.
    kill: Option<Arc<AtomicBool>>,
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

fn session_limit(error: &anyhow::Error) -> bool {
    matches!(error.downcast_ref::<husk_store::ExecutionError>(),
        Some(husk_store::ExecutionError::Limit { resource, .. }) if *resource == "execution_count" || resource.starts_with("session_"))
}

struct AuditState {
    error: Option<String>,
    capacity_exhausted: bool,
    finished: bool,
    display: Value,
    last_payload: Option<Value>,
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
            state: Mutex::new(AuditState {
                error: None,
                capacity_exhausted: false,
                finished: false,
                display: json!({"version":1,"stage":"execution.started","summary":"","expected_effect":"","elapsed_ms":0,"program":null,"response":null,"error":null,"view_id":null}),
                last_payload: None,
            }),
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
                state.capacity_exhausted = session_limit(&error);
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
    fn set_operation(&self, operation: Value) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.finished {
            return;
        }
        state.display["operation"] = operation;
    }
    fn set_error(&self, error: Value) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.finished || !state.display["error"].is_null() {
            return;
        }
        state.display["error"] = error;
    }
    fn set_view_id(&self, view_id: &str) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.finished {
            return;
        }
        state.display["view_id"] = json!(view_id);
    }
    fn last_payload(&self) -> Option<Value> {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .last_payload
            .clone()
    }
    fn artifact(&self, phase: &str, value: &impl serde::Serialize) -> Result<Value> {
        let output = self.write(|| {
            let output = self.store.retain_execution_output(
                self.scope(),
                "application/json",
                &serde_json::to_vec(value)?,
            )?;
            self.store
                .append_execution_event(self.scope(), &json!({"phase":phase,"output":output}))?;
            Ok(serde_json::to_value(output)?)
        })?;
        if matches!(phase, "program" | "response") {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            state.display[phase] = output.clone();
            if phase == "response" {
                state.display["error"] = serde_json::to_value(value)?
                    .get("error")
                    .cloned()
                    .unwrap_or(Value::Null);
            }
        }
        Ok(output)
    }
    fn finish(&self, status: ExecutionStatus, value: &Value) -> Result<()> {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        // The store reserves one 4096-byte frame. Only host-generated scalars
        // and references belong here. Program output and paths live in the
        // response artifact and the durable publication manifest.
        let mut terminal = json!({
            "execution_id": self.execution_id,
            "attempted_calls": value["attempted_calls"].as_u64(),
            "output": state.display["response"],
            "view": publication_summary(&value["view"]),
            "audit_error": state.error.is_some(),
        });
        if let Some(mut payload) = state.last_payload.clone() {
            let ok = status == ExecutionStatus::Completed;
            payload["phase"] = json!("finished");
            payload["ok"] = json!(ok);
            payload["summary"] = json!(if ok {
                "execution.completed"
            } else if status == ExecutionStatus::Cancelled {
                "execution.cancelled"
            } else {
                "execution.failed"
            });
            state.display["stage"] = payload["summary"].clone();
            payload["display"] = state.display.clone();
            if let Err(error) = self
                .store
                .append_execution_event(self.scope(), &json!({"kind":"display","payload":payload}))
            {
                tracing::warn!(%error, "terminal display omitted");
                terminal["display_omitted"] = json!(true);
            }
            state.last_payload = Some(payload);
        }
        if let Err(error) = self
            .store
            .finish_execution(self.scope(), status, Some(&terminal))
        {
            state.error = Some(error.to_string());
            return Err(error.into());
        }
        state.finished = true;
        Ok(())
    }
    fn finished(&self) -> bool {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .finished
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
