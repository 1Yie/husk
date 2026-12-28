//! Session-owned workspace staging, independent of invocation and Host storage.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};

use agent_capabilities::{PathScope, RootAccess, WorkspaceCtx};
use agent_kernel::permissions::PermissionMode;
use agent_kernel::tools::registry::{ToolContext, ToolCtx};
use agent_sandbox::snapshot::{
    ChangeKind, PublishReport, RetainedSnapshot, RootId, SnapshotBudget, SnapshotChange,
    SnapshotPreference, SnapshotState, WorkspaceSnapshot,
};
use anyhow::{bail, Context, Result};

/// A running service and the explicit tool operation that can stop it.
#[derive(Debug, Clone, serde::Serialize)]
pub struct PublicationBlocker {
    pub summary: String,
    pub tool: &'static str,
    pub args: serde_json::Value,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PublicationApproval {
    ToolApprovals,
    UserDecision,
}

/// The session retains this owner while invocation contexts and processes lease its files.
pub struct SessionExecutionView {
    workspace: PathBuf,
    roots: BTreeMap<RootId, PathBuf>,
    snapshot: WorkspaceSnapshot,
    requires_publication_decision: Arc<AtomicBool>,
}

impl SessionExecutionView {
    /// Prepare a private view of the workspace and its currently linked roots.
    pub fn prepare(
        ctx: &ToolCtx,
        storage_root: &Path,
        budget: SnapshotBudget,
        preference: SnapshotPreference,
    ) -> Result<Self> {
        let workspace = ctx.root()?.canonicalize()?;
        let mut sources = vec![workspace.clone()];
        for linked in ctx.linked_roots().iter() {
            let path = linked.path.canonicalize()?;
            if !sources.contains(&path) {
                sources.push(path);
            }
        }
        let storage_root = storage_root.canonicalize()?;
        let snapshot = WorkspaceSnapshot::prepare(&sources, &storage_root, budget, preference)?;
        Self::from_snapshot(workspace, snapshot)
    }

    /// Install a snapshot that was prepared outside the session lock.
    pub fn from_snapshot(workspace: PathBuf, snapshot: WorkspaceSnapshot) -> Result<Self> {
        let lease = snapshot.lease()?;
        let roots = lease
            .roots()
            .map(|root| Ok((root, lease.source_root(root)?.to_path_buf())))
            .collect::<Result<_>>()?;
        drop(lease);
        Ok(Self {
            workspace,
            roots,
            snapshot,
            requires_publication_decision: Arc::new(AtomicBool::new(false)),
        })
    }

    /// Keep the private directory and return the identity needed to reopen it.
    pub fn retain_private(&self) -> Result<RetainedSnapshot> {
        self.snapshot.retain_private()
    }

    /// Rebuild a view from a retained directory whose identity still matches.
    pub fn reopen_retained(
        workspace: &Path,
        record: &RetainedSnapshot,
        needs_decision: bool,
    ) -> Result<Self> {
        let snapshot = WorkspaceSnapshot::reopen(record)?;
        let lease = snapshot.lease()?;
        let roots = lease
            .roots()
            .map(|root| Ok((root, lease.source_root(root)?.to_path_buf())))
            .collect::<Result<_>>()?;
        drop(lease);
        Ok(Self {
            workspace: workspace.canonicalize()?,
            roots,
            snapshot,
            requires_publication_decision: Arc::new(AtomicBool::new(needs_decision)),
        })
    }

    /// Add linked directories that were granted after preparation.
    ///
    /// Existing roots stay in place. A rejected batch leaves this view usable
    /// for status and stop. Live access changes stay on the shared grant list.
    pub fn admit_linked(&mut self, ctx: &ToolCtx) -> Result<()> {
        self.check_workspace(ctx)?;
        let mut added = Vec::new();
        for linked in ctx.linked_roots().iter() {
            let path = linked.path.canonicalize()?;
            if self.roots.values().any(|existing| existing == &path) || added.contains(&path) {
                continue;
            }
            added.push(path);
        }
        if added.is_empty() {
            return Ok(());
        }
        let ids = self
            .snapshot
            .append_roots_checked(&added, |_, _| Ok(()))
            .context("linked root admission was rejected")?;
        for (id, path) in ids.into_iter().zip(added) {
            self.roots.insert(id, path);
        }
        Ok(())
    }

    /// Bind a derived invocation context without changing its logical or Host roots.
    pub fn bind(&self, mut ctx: ToolCtx) -> Result<ToolCtx> {
        self.check_workspace(&ctx)?;
        ctx.install_workspace_lease(self.snapshot.lease()?)?;
        Ok(ctx)
    }

    pub fn state(&self) -> SnapshotState {
        self.snapshot.state()
    }

    pub fn workspace(&self) -> &Path {
        &self.workspace
    }

    pub fn retain_for_user_decision(&mut self) {
        self.requires_publication_decision
            .store(true, Ordering::Release);
    }

    pub fn requires_publication_decision(&self) -> bool {
        self.requires_publication_decision.load(Ordering::Acquire)
    }

    pub(crate) fn decision_flag(&self) -> Arc<AtomicBool> {
        self.requires_publication_decision.clone()
    }

    /// Seal only after every file, invocation and process lease has been released.
    pub fn seal(&mut self) -> Result<&[SnapshotChange]> {
        self.snapshot.seal()
    }

    /// Leave the view open while any invocation, file or process lease remains.
    pub fn try_seal(&mut self) -> Result<Option<&[SnapshotChange]>> {
        self.snapshot.try_seal()
    }

    /// Report process blockers without stopping healthy services or starting Serena.
    pub async fn publication_blockers(&self, ctx: &ToolCtx) -> Result<Vec<PublicationBlocker>> {
        self.check_workspace(ctx)?;
        if self.state() != SnapshotState::Prepared {
            return Ok(Vec::new());
        }
        let bound = self.bind(ctx.with_cancel(ctx.cancel.clone().unwrap_or_default()))?;
        let lease = bound
            .workspace_lease()
            .context("execution view binding has no lease")?;
        let views = lease
            .roots()
            .map(|root| lease.working_root(root).map(Path::to_path_buf))
            .collect::<Result<BTreeSet<_>>>()?;
        let mut blockers = Vec::new();
        if let Some(slot) = ctx.service::<agent_tools_shell::services::ServiceRegistrySlot>() {
            for service in slot.0.services().await {
                if service.active
                    && service
                        .workspace_view
                        .as_ref()
                        .is_some_and(|view| views.contains(view))
                {
                    blockers.push(PublicationBlocker {
                        summary: format!("service {}: {}", service.id, service.status),
                        tool: "service",
                        args: serde_json::json!({"action": "stop", "id": service.id}),
                    });
                }
            }
        }
        if let Some(slot) = ctx.service::<agent_tools_shell::bg::BgRegistrySlot>() {
            for view in &views {
                for job in slot.0.jobs_for_view(view) {
                    let state = match job.state {
                        agent_tools_shell::bg::BgJobState::Running => "running",
                        agent_tools_shell::bg::BgJobState::Paused => "paused",
                        agent_tools_shell::bg::BgJobState::Done { .. } => continue,
                    };
                    blockers.push(PublicationBlocker {
                        summary: format!("background job {}: {state}", job.id),
                        tool: "bg_run",
                        args: serde_json::json!({"action": "kill", "id": job.id}),
                    });
                }
            }
        }
        if let Some(slot) = ctx.service::<agent_tools_serena::SerenaRegistrySlot>() {
            let status = slot.0.status(&bound).await?;
            if status != agent_tools_serena::SerenaStatus::Stopped {
                blockers.push(PublicationBlocker {
                    summary: match status {
                        agent_tools_serena::SerenaStatus::Running => "serena: running".into(),
                        _ => "serena: cleanup pending".into(),
                    },
                    tool: "serena",
                    args: serde_json::json!({"tool": "serena_stop"}),
                });
            }
        }
        Ok(blockers)
    }

    /// Re-check current permission mode and unreviewed process side effects
    /// before automatic publication (`PublicationApproval::ToolApprovals`).
    pub fn check_auto_publish(
        &self,
        mode: PermissionMode,
        ran_unreviewed_writer: bool,
    ) -> Result<()> {
        let changes = self.snapshot.diff()?;
        if changes.is_empty() {
            return Ok(());
        }
        if matches!(mode, PermissionMode::ReadOnly | PermissionMode::DontAsk) {
            bail!(
                "workspace publication blocked by current permission mode ({})",
                mode.as_str()
            );
        }
        if ran_unreviewed_writer && mode != PermissionMode::Bypass {
            for change in changes {
                let root = self
                    .roots
                    .get(&change.root)
                    .ok_or_else(|| anyhow::anyhow!("execution view has an unknown root"))?;
                let full = root.join(&change.path);
                if agent_tools_fs::is_sensitive_path(&change.path.to_string_lossy())
                    || agent_tools_fs::is_sensitive_path(&full.to_string_lossy())
                {
                    bail!(
                        "sandboxed execution modified sensitive path {}",
                        change.path.display()
                    );
                }
                if matches!(
                    change.kind,
                    ChangeKind::DeleteFile | ChangeKind::DeleteDirectory
                ) {
                    bail!("sandboxed execution deleted {}", change.path.display());
                }
            }
            if changes.len() >= 10 {
                bail!(
                    "sandboxed execution modified {} paths — requires explicit user publication",
                    changes.len()
                );
            }
        }
        Ok(())
    }

    /// Publish reviewed changes after rechecking current workspace authorization.
    pub fn publish(
        &mut self,
        ctx: &ToolCtx,
        approval: PublicationApproval,
        cancelled: impl Fn() -> bool,
    ) -> Result<PublishReport> {
        self.check_workspace(ctx)?;
        if self.requires_publication_decision() && approval != PublicationApproval::UserDecision {
            bail!("workspace publication awaits an explicit user decision");
        }
        // Validate the entire diff before publishing any root, including changes
        // made by processes whose permissions may have been revoked meanwhile.
        let paths = self
            .snapshot
            .diff()?
            .iter()
            .map(|change| {
                let root = self
                    .roots
                    .get(&change.root)
                    .ok_or_else(|| anyhow::anyhow!("execution view has an unknown root"))?;
                Ok(root.join(&change.path))
            })
            .collect::<Result<Vec<_>>>()?;
        let writable = |path: &Path| {
            matches!(
                ctx.scope_path(path),
                Ok(PathScope::Workspace(_))
                    | Ok(PathScope::Linked {
                        access: RootAccess::ReadWrite,
                        ..
                    })
            )
        };
        for path in &paths {
            if !writable(path) {
                bail!(
                    "workspace publication requires current write access to {}",
                    path.display()
                );
            }
        }
        let report = self
            .snapshot
            .publish(|| cancelled() || paths.iter().any(|path| !writable(path)))?;
        // A conflict can leave a strict subset applied. Use pinned images,
        // never a fresh read of a workspace another editor may have changed.
        if let (Some(tracker), Ok(changes)) = (
            ctx.ext.get::<husk_coding::tracker::WriteTracker>(),
            self.snapshot.diff(),
        ) {
            let applied: std::collections::BTreeSet<_> =
                report.applied.iter().map(|c| (c.root, &c.path)).collect();
            for (index, change) in changes.iter().enumerate() {
                if !applied.contains(&(change.root, &change.path)) {
                    continue;
                }
                let path = paths[index].clone();
                match self
                    .snapshot
                    .file_images(index, husk_context::hunks::MAX_HUNK_CONTENT)
                {
                    Ok(Some(images)) => tracker.lock().record_change(
                        path,
                        images.before,
                        images.after,
                        "sandbox-merge",
                        false,
                    ),
                    Ok(None) => (),
                    Err(error) => {
                        tracing::warn!(%error, path=%path.display(), "published file cannot be undone");
                        tracker
                            .lock()
                            .record_change(path, None, None, "sandbox-merge", true);
                    }
                }
            }
        }
        if self.snapshot.state() == SnapshotState::Published {
            self.requires_publication_decision
                .store(false, Ordering::Release);
        }
        Ok(report)
    }

    pub fn rollback(self) -> Result<()> {
        self.snapshot.rollback()
    }

    fn check_workspace(&self, ctx: &ToolCtx) -> Result<()> {
        if ctx.root()? != self.workspace {
            bail!("execution view belongs to a different workspace");
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn check_auto_publish_blocks_narrowed_modes_and_unreviewed_sensitive_or_delete_changes() {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().canonicalize().unwrap();
        let ws = base.join("ws");
        let storage = base.join("storage");
        std::fs::create_dir_all(&ws).unwrap();
        husk_private_fs::private_dir(&storage).unwrap();
        std::fs::write(ws.join("keep.txt"), "hello").unwrap();

        let ctx = ToolCtx::new().with_workspace(&ws);
        let budget = SnapshotBudget {
            max_bytes: 1024 * 1024,
            max_entries: 64,
            max_depth: 8,
        };

        // 1. Ordinary edit is blocked if permission mode tightened to ReadOnly/DontAsk.
        let mut view = SessionExecutionView::prepare(
            &ctx,
            &storage,
            budget.clone(),
            SnapshotPreference::PrivateCopy,
        )
        .unwrap();
        {
            let lease = view.snapshot.lease().unwrap();
            let (root_id, _) = lease.map_source(&ws).unwrap();
            std::fs::write(lease.working_root(root_id).unwrap().join("note.txt"), "ok").unwrap();
        }
        assert!(view.try_seal().unwrap().is_some());
        assert!(view
            .check_auto_publish(PermissionMode::ReadOnly, false)
            .is_err());
        assert!(view
            .check_auto_publish(PermissionMode::DontAsk, false)
            .is_err());
        assert!(view.check_auto_publish(PermissionMode::Auto, false).is_ok());
        assert!(view.check_auto_publish(PermissionMode::Auto, true).is_ok());
        view.rollback().unwrap();

        // 2. Unreviewed process touching a sensitive file or deleting a file is blocked outside Bypass.
        let mut view =
            SessionExecutionView::prepare(&ctx, &storage, budget, SnapshotPreference::PrivateCopy)
                .unwrap();
        {
            let lease = view.snapshot.lease().unwrap();
            let (root_id, _) = lease.map_source(&ws).unwrap();
            std::fs::write(
                lease.working_root(root_id).unwrap().join(".env"),
                "SECRET=1",
            )
            .unwrap();
            std::fs::remove_file(lease.working_root(root_id).unwrap().join("keep.txt")).unwrap();
        }
        assert!(view.try_seal().unwrap().is_some());
        assert!(view.check_auto_publish(PermissionMode::Auto, true).is_err());
        assert!(view
            .check_auto_publish(PermissionMode::Default, true)
            .is_err());
        assert!(view
            .check_auto_publish(PermissionMode::Bypass, true)
            .is_ok());
        view.rollback().unwrap();
    }
}
