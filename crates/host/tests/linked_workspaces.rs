//! Cross-workspace grants: once a directory is linked, the file tools reach it
//! exactly as they reach the workspace — and the reach is bounded by the
//! access level, not by the tool.

use std::sync::Arc;

use agent_capabilities::{LinkedRoot, LinkedRoots, RootAccess, WorkspaceCtx};
use agent_kernel::tools::ToolCtx;

struct Fixture {
    _dir: tempfile::TempDir,
    ws: std::path::PathBuf,
    linked: std::path::PathBuf,
    other: std::path::PathBuf,
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().canonicalize().unwrap();
    let [ws, linked, other] = ["app", "kernel", "outside"].map(|n| base.join(n));
    for d in [&ws, &linked, &other] {
        std::fs::create_dir_all(d).unwrap();
        std::fs::write(d.join("f.txt"), "line1\nline2\n").unwrap();
    }
    Fixture {
        _dir: dir,
        ws,
        linked,
        other,
    }
}

fn ctx(f: &Fixture, roots: Vec<LinkedRoot>) -> Arc<ToolCtx> {
    let handle = Arc::new(LinkedRoots::default());
    handle.set(roots);
    let mut ctx = ToolCtx::new().with_workspace(&f.ws);
    ctx.install_linked_roots(handle);
    Arc::new(ctx)
}

fn read_link(f: &Fixture, access: RootAccess) -> Vec<LinkedRoot> {
    vec![LinkedRoot {
        path: f.linked.clone(),
        access,
    }]
}

/// The point of the feature: a patch to another repository applies without any
/// extra ceremony once that repository is linked read-write.
#[tokio::test]
async fn a_read_write_link_takes_a_patch() {
    let f = fixture();
    let ctx = ctx(&f, read_link(&f, RootAccess::ReadWrite));
    let registry = husk_host::session::base_registries().0;
    let target = f.linked.join("f.txt");
    let args = serde_json::json!({
        "path": target.to_string_lossy(),
        "search": "line2",
        "replace": "line2 patched",
    });
    registry
        .dispatch("fuzzy_patch", args, ctx.clone())
        .await
        .expect("a linked read-write root is in scope")
        .commit
        .expect("staged")
        .apply
        .await
        .expect("applied");
    assert_eq!(
        std::fs::read_to_string(&target).unwrap(),
        "line1\nline2 patched\n"
    );
}

/// Reads reach a read-only link; writes refuse with the reason, and the tool
/// never falls back to the workspace or to `bash`.
#[tokio::test]
async fn a_read_only_link_reads_but_refuses_writes() {
    let f = fixture();
    let ctx = ctx(&f, read_link(&f, RootAccess::Read));
    let registry = husk_host::session::base_registries().0;
    let target = f.linked.join("f.txt");
    let read = registry
        .dispatch(
            "smart_read",
            serde_json::json!({"path": target.to_string_lossy()}),
            ctx.clone(),
        )
        .await
        .expect("reads reach a read-only link");
    assert!(read.content.contains("line1"), "{}", read.content);

    let err = registry
        .dispatch(
            "fuzzy_patch",
            serde_json::json!({
                "path": target.to_string_lossy(),
                "search": "line2",
                "replace": "x",
            }),
            ctx.clone(),
        )
        .await
        .unwrap_err()
        .to_string();
    assert!(err.contains("read-only"), "{err}");
    assert_eq!(
        std::fs::read_to_string(&target).unwrap(),
        "line1\nline2\n",
        "nothing may be written"
    );
}

/// Nothing linked → the old refusal, unchanged. A link is a grant, not a
/// widening of the default.
#[tokio::test]
async fn an_unlinked_directory_still_escapes() {
    let f = fixture();
    let ctx = ctx(&f, read_link(&f, RootAccess::ReadWrite));
    let registry = husk_host::session::base_registries().0;
    let err = registry
        .dispatch(
            "smart_read",
            serde_json::json!({"path": f.other.join("f.txt").to_string_lossy()}),
            ctx,
        )
        .await
        .unwrap_err()
        .to_string();
    assert!(err.contains("path escapes workspace"), "{err}");
}

/// A delegated child inherits the grant (the slot is `insert_shared`), so a
/// subagent can finish a cross-repository task the parent started.
#[test]
fn a_child_context_inherits_the_grant_handle() {
    let f = fixture();
    let parent = ctx(&f, read_link(&f, RootAccess::ReadWrite));
    let child = ToolCtx {
        ext: parent.ext.inheritable(),
        ..ToolCtx::new()
    };
    let target = f.linked.join("f.txt");
    assert_eq!(
        child.resolve(&target.to_string_lossy()).unwrap(),
        target,
        "the child writes to a linked root"
    );
    // Revoking on the parent handle reaches the child too: same `Arc`.
    let handle = child.ext.get::<LinkedRoots>().expect("inherited");
    handle.set(Vec::new());
    assert!(child.resolve(&target.to_string_lossy()).is_err());
}

// ---- the workspace's grant hub ------------------------------------------

fn handle_and_hub(
    f: &Fixture,
) -> (
    Arc<husk_host::links::LinkHub>,
    Arc<LinkedRoots>,
    Arc<LinkedRoots>,
) {
    let hub = husk_host::links::hub_for(&f.ws);
    let one = Arc::new(LinkedRoots::default());
    let two = Arc::new(LinkedRoots::default());
    for (id, handle) in [(1i64, &one), (2i64, &two)] {
        let (tx, _rx) = tokio::sync::mpsc::channel(8);
        hub.register(id, handle, &tx);
    }
    (hub, one, two)
}

#[test]
fn an_ancestor_grant_extends_access_without_changing_the_main_workspace() {
    let f = fixture();
    let parent = f.ws.parent().unwrap();
    let config = parent.join(".husk/config");
    std::fs::create_dir_all(&config).unwrap();
    let (hub, one, two) = handle_and_hub(&f);
    let mut ctx = ToolCtx::new().with_workspace(&f.ws);
    ctx.install_linked_roots(one.clone());
    let outside = f.linked.join("f.txt");
    let name = outside.to_string_lossy();
    assert!(ctx.resolve_read(&name).is_err());
    hub.grant_directory(parent, "read").unwrap();
    assert_eq!(one.snapshot(), two.snapshot());
    assert_eq!(ctx.resolve_read(&name).unwrap(), outside);
    assert!(ctx.resolve(&name).is_err());
    assert_eq!(ctx.resolve("f.txt").unwrap(), f.ws.join("f.txt"));
    hub.revoke(parent).unwrap();
    assert!(ctx.resolve_read(&name).is_err());
    assert!(two.snapshot().is_empty());
}

#[cfg(unix)]
#[test]
fn replacing_a_granted_directory_with_a_symlink_requires_new_approval() {
    let f = fixture();
    let (hub, one, two) = handle_and_hub(&f);
    hub.grant_directory(&f.linked, "readwrite").unwrap();
    std::fs::rename(&f.linked, f.linked.with_extension("old")).unwrap();
    std::os::unix::fs::symlink(&f.other, &f.linked).unwrap();
    hub.refresh();
    assert!(one.snapshot().is_empty());
    assert!(two.snapshot().is_empty());
    assert_eq!(hub.listing().unwrap()[0].access, None);
    assert!(hub.set_access(&f.linked, "read").is_err());
    hub.grant_directory(&f.linked, "read").unwrap();
    assert_eq!(one.snapshot()[0].path, f.other);
    assert_eq!(two.snapshot()[0].access, RootAccess::Read);
    hub.revoke(&f.other).unwrap();
    assert!(one.snapshot().is_empty());
}

#[test]
fn picking_a_nested_folder_keeps_its_exact_path() {
    let f = fixture();
    std::fs::create_dir(f.linked.join(".git")).unwrap();
    let docs = f.linked.join("docs");
    std::fs::create_dir(&docs).unwrap();
    let (hub, one, two) = handle_and_hub(&f);
    hub.grant_directory(&docs, "read").unwrap();
    assert_eq!(one.snapshot()[0].path, docs.canonicalize().unwrap());
    assert!(hub
        .grant_directory(&docs.join("missing"), "readwrite")
        .is_err());
    assert_eq!(one.snapshot().len(), 1);
    assert_eq!(one.snapshot()[0].access, RootAccess::Read);
    assert_eq!(one.snapshot(), two.snapshot());
}

#[test]
fn legacy_session_files_cannot_enable_or_widen_workspace_access() {
    let f = fixture();
    let store = husk_store::SessionStore::open(&f.ws).unwrap();
    store
        .update_session_links(1, |links| {
            links.push(husk_store::LinkedRootPref {
                path: f.linked.clone(),
                access: "readwrite".into(),
            })
        })
        .unwrap();
    let (hub, one, two) = handle_and_hub(&f);
    assert!(one.snapshot().is_empty());
    assert!(hub.listing().unwrap().is_empty());
    hub.grant_directory(&f.linked, "readwrite").unwrap();
    hub.set_access(&f.linked, "read").unwrap();
    assert_eq!(hub.listing().unwrap()[0].access.as_deref(), Some("read"));
    assert_eq!(one.snapshot()[0].access, RootAccess::Read);
    assert_eq!(one.snapshot(), two.snapshot());
    hub.revoke(&f.linked).unwrap();
    assert!(one.snapshot().is_empty());
    assert!(two.snapshot().is_empty());
    assert_eq!(store.load_session_links(1).len(), 1);
}

#[test]
fn workspace_links_can_be_managed_before_any_session_exists() {
    let f = fixture();
    let hub = husk_host::links::hub_for(&f.ws);
    hub.grant_directory(&f.linked, "read").unwrap();
    assert_eq!(hub.listing().unwrap().len(), 1);
    drop(hub);
    let (hub, one, two) = handle_and_hub(&f);
    assert_eq!(one.snapshot()[0].access, RootAccess::Read);
    assert_eq!(one.snapshot(), two.snapshot());
    hub.revoke(&f.linked).unwrap();
    assert!(two.snapshot().is_empty());
}

#[test]
fn registering_a_live_session_includes_changes_during_startup() {
    let f = fixture();
    let (hub, _, _) = handle_and_hub(&f);
    let late = Arc::new(LinkedRoots::default());
    let (tx, _rx) = tokio::sync::mpsc::channel(1);
    hub.grant_directory(&f.linked, "read").unwrap();
    hub.register(3, &late, &tx);
    assert_eq!(&*late.snapshot(), &hub.effective());
}

/// A grant reaches every session of the workspace, not only the one that made
/// it — and so does a revocation. A window that kept reaching a directory the
/// user just unlinked would be a permission the user believes they removed.
#[test]
fn a_grant_and_a_revocation_reach_every_live_session() {
    let f = fixture();
    let (hub, one, two) = handle_and_hub(&f);

    hub.grant_directory(&f.linked, "readwrite")
        .expect("granted");
    // Session 2 asked for nothing, yet the workspace-level grant is live in it.
    assert_eq!(
        two.snapshot()
            .iter()
            .map(|r| r.path.clone())
            .collect::<Vec<_>>(),
        vec![f.linked.canonicalize().unwrap()]
    );
    assert!(one
        .snapshot()
        .iter()
        .any(|r| r.access == RootAccess::ReadWrite));

    hub.revoke(&f.linked).expect("revoked");
    assert!(one.snapshot().is_empty(), "the other window lost it too");
    assert!(two.snapshot().is_empty());
    assert!(husk_host::links::hub_for(&f.ws).effective().is_empty());
}

/// A stored grant is validated on the way back out. A prefs file edited by
/// hand (or written by an older build, or left by a directory that has since
/// moved) must not become reach — the hub is the only reader of that file.
#[test]
fn a_stored_grant_that_no_longer_validates_is_not_honoured() {
    let f = fixture();
    let store = husk_store::SessionStore::open(&f.ws).unwrap();
    let inside_workspace = f.ws.join("src");
    std::fs::create_dir_all(&inside_workspace).unwrap();
    let gone = f.other.join("moved-away");
    store
        .update_prefs(|prefs| {
            prefs.linked_roots = vec![
                // Inside the workspace: a link there grants nothing new, and
                // the policy refuses it outright.
                husk_store::LinkedRootPref {
                    path: inside_workspace,
                    access: "readwrite".into(),
                },
                // Drives are unmounted, projects are moved.
                husk_store::LinkedRootPref {
                    path: gone,
                    access: "readwrite".into(),
                },
                // The one legitimate entry of the file.
                husk_store::LinkedRootPref {
                    path: f.linked.clone(),
                    access: "read".into(),
                },
            ];
        })
        .unwrap();

    let hub = husk_host::links::hub_for(&f.ws);
    let effective = hub.effective();
    assert_eq!(
        effective,
        vec![LinkedRoot {
            path: f.linked.canonicalize().unwrap(),
            access: RootAccess::Read,
        }],
        "only the entry that still validates is reach"
    );
    assert_eq!(hub.listing().unwrap().len(), 3);
}

/// A row the user can see in the pane must be removable even when it no
/// longer grants anything — "nothing changed" would be a lie that leaves the
/// entry in the file forever.
#[test]
fn a_stale_row_can_still_be_unlinked() {
    let f = fixture();
    let store = husk_store::SessionStore::open(&f.ws).unwrap();
    let gone = f.other.join("moved-away");
    store
        .update_prefs(|prefs| {
            prefs.linked_roots = vec![husk_store::LinkedRootPref {
                path: gone.clone(),
                access: "readwrite".into(),
            }]
        })
        .unwrap();
    let hub = husk_host::links::hub_for(&f.ws);
    assert!(hub.effective().is_empty(), "it grants nothing");

    let rows = hub.listing().unwrap();
    assert_eq!(rows[0].path, gone);
    assert_eq!(rows[0].access, None);
    assert!(hub.set_access(&gone, "readwrite").is_err());
    hub.revoke(&gone).expect("removing the row succeeds");
    std::fs::create_dir(&gone).unwrap();
    assert!(hub.listing().unwrap().is_empty());
    assert!(hub.effective().is_empty());
    assert!(store.load_prefs().linked_roots.is_empty());
    // A path that was never granted is still an error, not a silent success.
    assert!(hub.revoke(&f.other).is_err());
}

#[test]
fn workspace_setup_validates_all_directories_and_preserves_concurrent_grants() {
    use husk_host::links::LinkEntry;
    let f = fixture();
    let (hub, one, two) = handle_and_hub(&f);
    let entry = |path, access: &str| LinkEntry {
        path,
        access: Some(access.into()),
    };
    let mut draft = vec![
        entry(f.linked.clone(), "read"),
        entry(f.ws.clone(), "readwrite"),
    ];
    assert!(hub.configure(&[], &draft, Some("  编辑器  ")).is_err());
    assert!(hub.listing().unwrap().is_empty());
    assert!(one.snapshot().is_empty());
    assert_eq!(hub.setup().unwrap().0, None);
    hub.configure(&[], &[], Some("原名")).unwrap();
    assert_eq!(hub.setup().unwrap().0.as_deref(), Some("原名"));
    draft[1].path = f.other.clone();
    hub.configure(&[], &draft, Some("  编辑器  ")).unwrap();
    assert_eq!(one.snapshot().len(), 2);
    assert_eq!(one.snapshot(), two.snapshot());
    let before = hub.listing().unwrap();
    hub.set_access(&f.other, "read").unwrap();
    assert!(hub.configure(&before, &[], None).is_err());
    assert_eq!(hub.listing().unwrap().len(), 2);
    let current = hub.listing().unwrap();
    hub.configure(&current, &draft[..1], None).unwrap();
    assert_eq!(two.snapshot().len(), 1);
    assert_eq!(one.snapshot()[0].access, RootAccess::Read);
    let saved = husk_store::SessionStore::open(&f.ws).unwrap().load_prefs();
    assert_eq!(
        husk_host::prefs::project_name(&f.ws, saved.project_name),
        "编辑器"
    );
}

#[test]
fn previewing_a_new_project_does_not_create_a_store() {
    let f = fixture();
    let hub = husk_host::links::hub_for(&f.ws);
    assert_eq!(hub.setup().unwrap(), (None, vec![]));
    assert!(husk_store::SessionStore::open_existing(&f.ws).is_none());
    assert_eq!(husk_host::prefs::project_name(&f.ws, None), "app");
}

husk_store::isolate_test_storage!();
