//! Session-owned workspace staging, independent of invocation and Host storage.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use agent_capabilities::{PathScope, RootAccess, WorkspaceCtx};
use agent_kernel::tools::registry::ToolCtx;
use agent_sandbox::snapshot::{
    PublishReport, RootId, SnapshotBudget, SnapshotChange, SnapshotPreference, SnapshotState,
    WorkspaceSnapshot,
};
use anyhow::{bail, Result};

/// The session retains this owner while invocation contexts and processes lease its files.
pub struct SessionExecutionView {
    workspace: PathBuf,
    roots: BTreeMap<RootId, PathBuf>,
    snapshot: WorkspaceSnapshot,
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
        })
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

    /// Seal only after every file, invocation and process lease has been released.
    pub fn seal(&mut self) -> Result<&[SnapshotChange]> {
        self.snapshot.seal()
    }

    /// Publish reviewed changes after rechecking current workspace authorization.
    pub fn publish(
        &mut self,
        ctx: &ToolCtx,
        cancelled: impl Fn() -> bool,
    ) -> Result<PublishReport> {
        self.check_workspace(ctx)?;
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
        self.snapshot
            .publish(|| cancelled() || paths.iter().any(|path| !writable(path)))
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
