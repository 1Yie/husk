use std::path::Path;
use std::sync::{atomic::AtomicBool, Arc};

use agent_capabilities::{LinkedRoot, LinkedRoots, RootAccess, WorkspaceCtx};
use agent_kernel::tools::registry::ToolCtx;
use agent_sandbox::snapshot::{SnapshotBudget, SnapshotPreference, SnapshotState};
use husk_host::execution_view::{PublicationApproval, SessionExecutionView};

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
    assert!(view.try_seal().unwrap().is_none());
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
    assert_eq!(view.try_seal().unwrap().unwrap().len(), 1);
    let report = view
        .publish(&base, PublicationApproval::ToolApprovals, || false)
        .unwrap();
    assert_eq!(report.applied.len(), 1);
    assert!(report.conflicts.is_empty());
    assert_eq!(view.state(), SnapshotState::Published);
    assert_eq!(
        std::fs::read_to_string(root.join("file")).unwrap(),
        "private"
    );
}

#[cfg(target_os = "macos")]
#[test]
fn serena_stdio_probe() {
    use std::io::{BufRead, Write};
    if std::env::var_os("HUSK_SERENA_PROBE").is_none() {
        return;
    }
    for line in std::io::stdin().lock().lines() {
        let request: serde_json::Value = serde_json::from_str(&line.unwrap()).unwrap();
        let Some(id) = request.get("id") else {
            continue;
        };
        let result = match request["method"].as_str().unwrap() {
            "initialize" => serde_json::json!({
                "protocolVersion":"2024-11-05",
                "capabilities":{},
                "serverInfo":{"name":"husk-probe","version":"1"}
            }),
            "tools/list" => serde_json::json!({"tools":[]}),
            _ => serde_json::json!({"content":[{"type":"text","text":"ok"}]}),
        };
        writeln!(
            std::io::stdout(),
            "{}",
            serde_json::json!({
                "jsonrpc":"2.0", "id":id, "result":result
            })
        )
        .unwrap();
        std::io::stdout().flush().unwrap();
    }
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn process_blockers_report_explicit_stops_and_release_before_publication() {
    use agent_capabilities::SandboxCtx;
    use std::time::Duration;

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("workspace");
    std::fs::create_dir(&root).unwrap();
    let mut base = ToolCtx::new().with_workspace(&root);
    base.install_sandbox(Arc::new(agent_sandbox::MacSandboxExec));
    agent_tools_shell::services::install_registry(&mut base);
    agent_tools_shell::bg::install_registry(&mut base);
    let serena = Arc::new(agent_tools_serena::SerenaRegistry::with_env(
        agent_tools_serena::SerenaLaunch {
            program: Some(std::env::current_exe().unwrap().display().to_string()),
            source: String::new(),
            modes: Vec::new(),
            argv_override: Some(vec![
                "--exact".into(),
                "serena_stdio_probe".into(),
                "--nocapture".into(),
                "--quiet".into(),
            ]),
        },
        vec![
            ("HUSK_SERENA_PROBE".into(), "1".into()),
            ("RUST_TEST_THREADS".into(), "1".into()),
        ],
    ));
    base.ext
        .insert_shared(Arc::new(agent_tools_serena::SerenaRegistrySlot(
            serena.clone(),
        )));
    let mut view = prepare(&base, temp.path());
    assert!(view.publication_blockers(&base).await.unwrap().is_empty());
    assert_eq!(serena.spawn_count(), 0);
    let bound = scoped(&view, &base);
    (agent_tools_shell::bash::spec::<ToolCtx>().exec)(
        serde_json::json!({
            "command":"printf service > service-effect; while :; do :; done",
            "persistent":true
        }),
        bound.clone(),
    )
    .await
    .unwrap();
    (agent_tools_shell::bg::spec::<ToolCtx>().exec)(
        serde_json::json!({
            "action":"run",
            "command":"printf job > job-effect; while :; do :; done",
            "notify":false
        }),
        bound.clone(),
    )
    .await
    .unwrap();
    let bridge = tokio::time::timeout(Duration::from_secs(10), serena.bridge(&*bound))
        .await
        .unwrap()
        .unwrap();
    let io = bound.workspace_io().unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        while io.read_to_string(Path::new("service-effect")).is_err()
            || io.read_to_string(Path::new("job-effect")).is_err()
        {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    drop(io);
    let blockers = view.publication_blockers(&base).await.unwrap();
    assert_eq!(
        blockers.iter().map(|item| item.tool).collect::<Vec<_>>(),
        vec!["service", "bg_run", "serena"]
    );
    assert!(view.try_seal().unwrap().is_none());
    assert!(bridge.is_healthy());
    assert!(!root.join("service-effect").exists());
    assert!(!root.join("job-effect").exists());
    let other = prepare(&base, temp.path());
    assert!(other.publication_blockers(&base).await.unwrap().is_empty());
    other.rollback().unwrap();
    let tools = [
        agent_tools_shell::services::spec::<ToolCtx>(),
        agent_tools_shell::bg::spec::<ToolCtx>(),
        agent_tools_serena::spec::<ToolCtx>(),
    ];
    for blocker in blockers {
        let tool = tools.iter().find(|tool| tool.name == blocker.tool).unwrap();
        (tool.exec)(blocker.args, bound.clone()).await.unwrap();
    }
    assert!(view.publication_blockers(&base).await.unwrap().is_empty());
    assert!(!bridge.is_healthy());
    drop(bound);
    assert_eq!(view.try_seal().unwrap().unwrap().len(), 2);
    let report = view
        .publish(&base, PublicationApproval::ToolApprovals, || false)
        .unwrap();
    assert_eq!(report.applied.len(), 2);
    assert!(report.conflicts.is_empty());
    assert_eq!(
        std::fs::read_to_string(root.join("service-effect")).unwrap(),
        "service"
    );
    assert_eq!(
        std::fs::read_to_string(root.join("job-effect")).unwrap(),
        "job"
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
fn failed_view_keeps_later_edits_pending_until_an_explicit_decision() {
    for conflict in [false, true] {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("workspace");
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join("file"), "original").unwrap();
        let base = ToolCtx::new().with_workspace(&root);
        let mut view = prepare(&base, temp.path());
        let first = scoped(&view, &base);
        write(&first, Path::new("file"), b"before failure");
        view.retain_for_user_decision();
        drop(first);
        let later = scoped(&view, &base);
        write(&later, Path::new("file"), b"later successful edit");
        drop(later);
        assert!(view.requires_publication_decision());
        assert!(view.try_seal().unwrap().is_some());
        assert!(view
            .publish(&base, PublicationApproval::ToolApprovals, || false)
            .is_err());
        assert_eq!(
            std::fs::read_to_string(root.join("file")).unwrap(),
            "original"
        );
        if conflict {
            std::fs::write(root.join("file"), "concurrent edit").unwrap();
        }
        let report = view
            .publish(&base, PublicationApproval::UserDecision, || false)
            .unwrap();
        if conflict {
            assert_eq!(report.conflicts.len(), 1);
            assert!(report.applied.is_empty());
            assert!(view.requires_publication_decision());
            assert_eq!(
                std::fs::read_to_string(root.join("file")).unwrap(),
                "concurrent edit"
            );
        } else {
            assert_eq!(report.applied.len(), 1);
            assert!(!view.requires_publication_decision());
            assert_eq!(
                std::fs::read_to_string(root.join("file")).unwrap(),
                "later successful edit"
            );
        }
    }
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
    view.retain_for_user_decision();
    assert!(view
        .publish(&base, PublicationApproval::UserDecision, || false)
        .is_err());
    assert_eq!(view.state(), SnapshotState::Sealed);
    assert!(!root.join("local").exists());
    assert!(!linked.join("file").exists());
    grants.set(vec![LinkedRoot {
        path: linked.clone(),
        access: RootAccess::Read,
    }]);
    assert!(view
        .publish(&base, PublicationApproval::UserDecision, || false)
        .is_err());
    grants.set(vec![LinkedRoot {
        path: linked.clone(),
        access: RootAccess::ReadWrite,
    }]);
    assert_eq!(
        view.publish(&base, PublicationApproval::UserDecision, || false)
            .unwrap()
            .applied
            .len(),
        2
    );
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
    let report = view
        .publish(&base, PublicationApproval::ToolApprovals, || false)
        .unwrap();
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
        .publish(&base, PublicationApproval::ToolApprovals, || {
            grants.set(Vec::new());
            false
        })
        .unwrap();
    assert!(report.cancelled);
    assert!(report.applied.is_empty());
    assert!(!linked.join("file").exists());
}

#[test]
fn retained_private_bytes_reopen_after_the_view_is_dropped() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("workspace");
    std::fs::create_dir(&root).unwrap();
    std::fs::write(root.join("file"), "original").unwrap();
    let base = ToolCtx::new().with_workspace(&root);
    let view = prepare(&base, temp.path());
    let ctx = scoped(&view, &base);
    write(&ctx, Path::new("file"), b"private");
    drop(ctx);
    let workspace = view.workspace().to_path_buf();
    let retained = view.retain_private().unwrap();
    drop(view);
    assert_eq!(
        std::fs::read(retained.roots[0].working.join("file")).unwrap(),
        b"private"
    );
    let reopened = SessionExecutionView::reopen_retained(&workspace, &retained, true).unwrap();
    assert!(reopened.requires_publication_decision());
    let ctx = scoped(&reopened, &base);
    assert_eq!(
        ctx.workspace_io()
            .unwrap()
            .read_to_string(Path::new("file"))
            .unwrap(),
        "private"
    );
    assert_eq!(
        std::fs::read_to_string(root.join("file")).unwrap(),
        "original"
    );
}

#[test]
fn admitting_a_new_root_keeps_the_old_lease_and_a_rejected_batch() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("workspace");
    let linked = temp.path().join("linked");
    let nested = root.join("nested");
    std::fs::create_dir(&root).unwrap();
    std::fs::create_dir(&linked).unwrap();
    std::fs::create_dir(&nested).unwrap();
    let linked = linked.canonicalize().unwrap();
    std::fs::write(root.join("file"), "original").unwrap();
    std::fs::write(linked.join("file"), "linked").unwrap();
    let grants = Arc::new(LinkedRoots::default());
    let mut base = ToolCtx::new().with_workspace(&root);
    base.install_linked_roots(grants.clone());
    let mut view = prepare(&base, temp.path());
    let old = scoped(&view, &base);
    write(&old, Path::new("file"), b"private");
    grants.set(vec![LinkedRoot {
        path: nested.canonicalize().unwrap(),
        access: RootAccess::ReadWrite,
    }]);
    assert!(view.admit_linked(&base).is_err());
    assert!(
        old.workspace_io()
            .unwrap()
            .read_to_string(Path::new("file"))
            .unwrap()
            == "private"
    );
    grants.set(vec![LinkedRoot {
        path: linked.clone(),
        access: RootAccess::ReadWrite,
    }]);
    view.admit_linked(&base).unwrap();
    assert!(old
        .workspace_io()
        .unwrap()
        .open(&linked.join("file"))
        .is_err());
    let fresh = scoped(&view, &base);
    assert_eq!(
        fresh
            .workspace_io()
            .unwrap()
            .read_to_string(&linked.join("file"))
            .unwrap(),
        "linked"
    );
    assert_eq!(
        std::fs::read_to_string(root.join("file")).unwrap(),
        "original"
    );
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

#[tokio::test]
async fn blueprint_edits_find_nodes_created_by_an_earlier_call_in_the_view() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("workspace");
    std::fs::create_dir(&root).unwrap();
    let base = ToolCtx::new().with_workspace(&root);
    let view = prepare(&base, temp.path());
    let ctx = scoped(&view, &base);
    let tool = agent_coding::blueprint::edit::spec();
    for args in [
        serde_json::json!({"action": "create", "node": "core", "owns": ["src/**"]}),
        serde_json::json!({"action": "update", "node": "core", "body": "Private revision."}),
    ] {
        let out = (tool.exec)(args, ctx.clone()).await.unwrap();
        let commit = out.commit.unwrap();
        (commit.verify)().unwrap();
        commit.apply.await.unwrap();
    }
    assert!(ctx
        .workspace_io()
        .unwrap()
        .read_to_string(Path::new(".blueprint/core.md"))
        .unwrap()
        .contains("Private revision."));
    assert!(!root.join(".blueprint").exists());
    let out = (tool.exec)(
        serde_json::json!({"action": "delete", "node": "core"}),
        ctx.clone(),
    )
    .await
    .unwrap();
    out.commit.unwrap().apply.await.unwrap();
    assert!(ctx
        .workspace_io()
        .unwrap()
        .read_optional(Path::new(".blueprint/core.md"))
        .unwrap()
        .is_none());
    drop(ctx);
    view.rollback().unwrap();
    assert!(!root.join(".blueprint").exists());
}

#[cfg(unix)]
#[tokio::test]
async fn blueprint_lookup_rejects_a_private_symlink_to_host_data() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("workspace");
    std::fs::create_dir(&root).unwrap();
    std::fs::create_dir(root.join(".blueprint")).unwrap();
    let outside = temp.path().join("private-host.md");
    std::fs::write(&outside, "HOST_PRIVATE_SENTINEL").unwrap();
    let base = ToolCtx::new().with_workspace(&root);
    let view = prepare(&base, temp.path());
    let ctx = scoped(&view, &base);
    let private = ctx.workspace_io().unwrap().io_root(Path::new(".")).unwrap();
    std::os::unix::fs::symlink(&outside, private.join(".blueprint/escaped.md")).unwrap();
    let result = (agent_coding::blueprint::edit::spec().exec)(
        serde_json::json!({"action": "create", "node": "core", "owns": ["src/**"]}),
        ctx.clone(),
    )
    .await;
    let error = result.err().expect("private symlink must be rejected");
    assert!(!error.to_string().contains("HOST_PRIVATE_SENTINEL"));
    assert!(!root.join(".blueprint/core.md").exists());
    drop(ctx);
    view.rollback().unwrap();
    assert_eq!(
        std::fs::read_to_string(outside).unwrap(),
        "HOST_PRIVATE_SENTINEL"
    );
}
