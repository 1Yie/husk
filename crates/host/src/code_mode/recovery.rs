//! Recovery only for pending files left by older Husk versions.
//! No tool registration, new snapshots or script execution.
use super::*;
use crate::execution_view::{PublicationApproval, SessionExecutionView};
use agent_sandbox::snapshot::{
    RetainedEntry, RetainedRoot, RetainedSnapshot, SnapshotBudget, SnapshotPreference,
    SnapshotState, WorkspaceSnapshot,
};
use husk_store::{ExecutionViewAuthority, ExecutionViewControl, ExecutionViewPhase, NativePath};

pub(super) struct SessionState {
    view: Option<SessionExecutionView>,
    view_id: Option<String>,
    revision: u64,
    publication: Option<Value>,
}

impl SessionState {
    pub(super) fn restore(
        store: &SessionStore,
        session_id: i64,
        storage: &std::path::Path,
    ) -> Self {
        cleanup_closed_view(store, session_id, storage);
        let restored = restore_retained_view(store, session_id);
        Self {
            view: restored.view,
            view_id: restored.view_id,
            revision: restored.revision,
            publication: None,
        }
    }
}
impl HostCodeModeHandler {
    pub fn has_unresolved_view(&self) -> bool {
        self.state
            .try_lock()
            .map_or(true, |s| s.view_id.is_some() || s.view.is_some())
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
            "drain_pending":false,
            "control":control,
            "publication_report":state.publication.as_ref().or_else(||manifest.as_ref().and_then(|m|m.get("publication"))),
            "audit_error":null,"worker_reaped":null}))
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
}
impl Drop for HostCodeModeHandler {
    fn drop(&mut self) {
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

struct LaunchEntry {
    execution_id: String,
    identity: Option<agent_sandbox::exit_proof::ProcessIdentity>,
    unprovable: bool,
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
        settle_entries(entries);
    })
}

fn settle_entries(entries: &mut Vec<LaunchEntry>) {
    entries.retain_mut(|entry| {
        if entry.unprovable {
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

#[cfg(unix)]
#[test]
fn retained_edits_reopen_without_running_a_program() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempfile::tempdir().unwrap();
    let base = tmp.path().canonicalize().unwrap();
    let root = base.join("project");
    let storage = base.join("retained");
    std::fs::create_dir(&root).unwrap();
    std::fs::create_dir(&storage).unwrap();
    std::fs::set_permissions(&storage, std::fs::Permissions::from_mode(0o700)).unwrap();
    std::fs::write(root.join("file"), "original").unwrap();
    let ctx = ToolCtx::new().with_workspace(&root);
    let store = SessionStore::open_at(&root, &base.join("store")).unwrap();
    store
        .upsert_meta(husk_store::SessionMeta {
            id: 1,
            ..Default::default()
        })
        .unwrap();
    let mut view = SessionExecutionView::prepare(
        &ctx,
        &storage,
        SnapshotBudget {
            max_bytes: 1024 * 1024,
            max_entries: 128,
            max_depth: 16,
        },
        SnapshotPreference::PrivateCopy,
    )
    .unwrap();
    {
        let scoped = view
            .bind(ctx.with_cancel(Arc::new(AtomicBool::new(false))))
            .unwrap();
        Arc::new(scoped)
            .workspace_io()
            .unwrap()
            .stage_write(std::path::Path::new("file"))
            .unwrap()
            .apply(Some(b"pending"), true)
            .unwrap();
    }
    view.retain_for_user_decision();
    let record = view.retain_private().unwrap();
    persist_retained_view(
        &store,
        1,
        Some("legacy-view"),
        &root,
        true,
        &record,
        None,
        None,
        ExecutionViewAuthority::Execution,
    )
    .unwrap();
    drop(view);
    let state = SessionState::restore(&store, 1, &storage);
    assert_eq!(state.view_id.as_deref(), Some("legacy-view"));
    let mut view = state.view.unwrap();
    assert!(view.requires_publication_decision());
    assert_eq!(
        std::fs::read_to_string(root.join("file")).unwrap(),
        "original"
    );
    view.seal().unwrap();
    view.publish(&ctx, PublicationApproval::UserDecision, || false)
        .unwrap();
    assert_eq!(
        std::fs::read_to_string(root.join("file")).unwrap(),
        "pending"
    );
}
