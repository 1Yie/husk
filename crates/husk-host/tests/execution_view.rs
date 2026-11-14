use std::path::Path;
use std::sync::{atomic::AtomicBool, Arc};

use agent_capabilities::{LinkedRoot, LinkedRoots, RootAccess, WorkspaceCtx};
use agent_kernel::tools::registry::ToolCtx;
use agent_sandbox::snapshot::{SnapshotBudget, SnapshotPreference, SnapshotState};
use husk_host::execution_view::SessionExecutionView;

fn prepare(ctx: &ToolCtx, storage: &Path) -> SessionExecutionView {
    let storage = storage.join("snapshots");
    std::fs::create_dir_all(&storage).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&storage, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    SessionExecutionView::prepare(
        ctx,
        &storage,
        SnapshotBudget {
            max_bytes: 1024 * 1024,
            max_entries: 128,
            max_depth: 16,
        },
        SnapshotPreference::PrivateCopy,
    )
    .unwrap()
}

fn scoped(view: &SessionExecutionView, ctx: &ToolCtx) -> Arc<ToolCtx> {
    Arc::new(
        view.bind(ctx.with_cancel(Arc::new(AtomicBool::new(false))))
            .unwrap(),
    )
}

fn write(ctx: &Arc<ToolCtx>, path: &Path, bytes: &[u8]) {
    ctx.workspace_io()
        .unwrap()
        .stage_write(path)
        .unwrap()
        .apply(Some(bytes), true)
        .unwrap();
}

#[test]
fn contexts_share_private_edits_and_preserve_host_services_and_logical_paths() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("workspace");
    std::fs::create_dir(&root).unwrap();
    std::fs::write(root.join("file"), "original").unwrap();
    struct HostStorage(std::path::PathBuf);
    let host = Arc::new(HostStorage(temp.path().join("host-state")));
    let mut base = ToolCtx::new().with_workspace(&root);
    base.ext.insert_shared(host.clone());
    let mut view = prepare(&base, temp.path());
    let first = scoped(&view, &base);
    write(&first, Path::new("file"), b"private");
    let second = scoped(&view, &base);
    assert_eq!(first.root().unwrap(), base.root().unwrap());
    assert!(Arc::ptr_eq(
        &host,
        &second.require::<HostStorage>("Host storage").unwrap()
    ));
    assert_eq!(host.0, temp.path().join("host-state"));
    assert_eq!(
        second
            .workspace_io()
            .unwrap()
            .read_to_string(Path::new("file"))
            .unwrap(),
        "private"
    );
    assert_eq!(
        std::fs::read_to_string(root.join("file")).unwrap(),
        "original"
    );
    assert!(view.seal().is_err());
    drop(first);
    assert!(view.seal().is_err());
    let file = second
        .workspace_io()
        .unwrap()
        .open(Path::new("file"))
        .unwrap();
    drop(second);
    assert!(view.seal().is_err());
    drop(file);
    assert_eq!(view.seal().unwrap().len(), 1);
    let report = view.publish(&base, || false).unwrap();
    assert_eq!(report.applied.len(), 1);
    assert!(report.conflicts.is_empty());
    assert_eq!(view.state(), SnapshotState::Published);
    assert_eq!(
        std::fs::read_to_string(root.join("file")).unwrap(),
        "private"
    );
}

#[test]
fn separate_sessions_keep_independent_views_of_the_same_workspace() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("workspace");
    std::fs::create_dir(&root).unwrap();
    std::fs::write(root.join("file"), "original").unwrap();
    let base = ToolCtx::new().with_workspace(&root);
    let first = prepare(&base, temp.path());
    let second = prepare(&base, temp.path());
    let first_ctx = scoped(&first, &base);
    let second_ctx = scoped(&second, &base);
    write(&first_ctx, Path::new("file"), b"first session");
    assert_eq!(
        second_ctx
            .workspace_io()
            .unwrap()
            .read_to_string(Path::new("file"))
            .unwrap(),
        "original"
    );
    let other = ToolCtx::new().with_workspace(temp.path());
    assert!(first.bind(other).is_err());
    drop((first_ctx, second_ctx));
    first.rollback().unwrap();
    second.rollback().unwrap();
    assert_eq!(
        std::fs::read_to_string(root.join("file")).unwrap(),
        "original"
    );
}

#[test]
fn revoking_a_link_blocks_live_io_and_the_entire_publication() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("workspace");
    let linked = temp.path().join("linked");
    std::fs::create_dir(&root).unwrap();
    std::fs::create_dir(&linked).unwrap();
    let linked = linked.canonicalize().unwrap();
    let grants = Arc::new(LinkedRoots::default());
    grants.set(vec![LinkedRoot {
        path: linked.clone(),
        access: RootAccess::ReadWrite,
    }]);
    let mut base = ToolCtx::new().with_workspace(&root);
    base.install_linked_roots(grants.clone());
    let mut view = prepare(&base, temp.path());
    let ctx = scoped(&view, &base);
    write(&ctx, Path::new("local"), b"pending");
    write(&ctx, &linked.join("file"), b"pending");
    grants.set(Vec::new());
    assert!(ctx
        .workspace_io()
        .unwrap()
        .open(&linked.join("file"))
        .is_err());
    drop(ctx);
    assert_eq!(view.seal().unwrap().len(), 2);
    assert!(view.publish(&base, || false).is_err());
    assert_eq!(view.state(), SnapshotState::Sealed);
    assert!(!root.join("local").exists());
    assert!(!linked.join("file").exists());
    grants.set(vec![LinkedRoot {
        path: linked.clone(),
        access: RootAccess::Read,
    }]);
    assert!(view.publish(&base, || false).is_err());
    grants.set(vec![LinkedRoot {
        path: linked.clone(),
        access: RootAccess::ReadWrite,
    }]);
    assert_eq!(view.publish(&base, || false).unwrap().applied.len(), 2);
    assert_eq!(
        std::fs::read_to_string(linked.join("file")).unwrap(),
        "pending"
    );
}

#[test]
fn publishing_preserves_a_concurrent_host_edit() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("workspace");
    std::fs::create_dir(&root).unwrap();
    std::fs::write(root.join("file"), "original").unwrap();
    let base = ToolCtx::new().with_workspace(&root);
    let mut view = prepare(&base, temp.path());
    let ctx = scoped(&view, &base);
    write(&ctx, Path::new("file"), b"private edit");
    drop(ctx);
    view.seal().unwrap();
    std::fs::write(root.join("file"), "concurrent host edit").unwrap();
    let report = view.publish(&base, || false).unwrap();
    assert!(report.applied.is_empty());
    assert_eq!(report.conflicts.len(), 1);
    assert_eq!(
        std::fs::read_to_string(root.join("file")).unwrap(),
        "concurrent host edit"
    );
}

#[test]
fn revocation_at_a_publication_checkpoint_stops_before_host_changes() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("workspace");
    let linked = temp.path().join("linked");
    std::fs::create_dir(&root).unwrap();
    std::fs::create_dir(&linked).unwrap();
    let linked = linked.canonicalize().unwrap();
    let grants = Arc::new(LinkedRoots::default());
    grants.set(vec![LinkedRoot {
        path: linked.clone(),
        access: RootAccess::ReadWrite,
    }]);
    let mut base = ToolCtx::new().with_workspace(&root);
    base.install_linked_roots(grants.clone());
    let mut view = prepare(&base, temp.path());
    let ctx = scoped(&view, &base);
    write(&ctx, &linked.join("file"), b"pending");
    drop(ctx);
    view.seal().unwrap();
    let report = view
        .publish(&base, || {
            grants.set(Vec::new());
            false
        })
        .unwrap();
    assert!(report.cancelled);
    assert!(report.applied.is_empty());
    assert!(!linked.join("file").exists());
}

#[test]
fn new_root_authorization_cannot_fall_through_to_the_original_workspace() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("workspace");
    let linked = temp.path().join("linked");
    std::fs::create_dir(&root).unwrap();
    std::fs::create_dir(&linked).unwrap();
    let linked = linked.canonicalize().unwrap();
    std::fs::write(linked.join("file"), "original").unwrap();
    let grants = Arc::new(LinkedRoots::default());
    let mut base = ToolCtx::new().with_workspace(&root);
    base.install_linked_roots(grants.clone());
    let mut view = prepare(&base, temp.path());
    let ctx = scoped(&view, &base);
    grants.set(vec![LinkedRoot {
        path: linked.clone(),
        access: RootAccess::ReadWrite,
    }]);
    let io = ctx.workspace_io().unwrap();
    assert!(io.open(&linked.join("file")).is_err());
    assert!(io.stage_write(&linked.join("file")).is_err());
    drop((io, ctx));
    assert!(view.seal().unwrap().is_empty());
    assert_eq!(
        std::fs::read_to_string(linked.join("file")).unwrap(),
        "original"
    );
}
