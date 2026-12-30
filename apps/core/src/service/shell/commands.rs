use super::*;
use husk_host::command::SessionTarget;

fn test_service(home: &Path) -> Service {
    Service {
        manifests: Default::default(),
        settings: Default::default(),
        automations: super::super::automations::Manager::new(&home.join("data"), false),
        devices: device_settings::Devices::new(home.join("native")),
        windows: Default::default(),
        upgrade: Default::default(),
        discovery: home.join("config"),
        profile: managed::name(),
        grant_file: None,
        grant_root: None,
        gate: Default::default(),
        runtime: Err("test".into()),
        memory_version: Default::default(),
        projects: Default::default(),
        root: None,
        paths: agent_paths::AppPaths::new(home.join("config"), home.join("data"), ".husk"),
        editor_token: [0; 32],
        grants: None,
        generation: "test".into(),
        token: [0; 32],
    }
}

#[test]
fn lost_upgrade_owner_cannot_commit_while_disconnect_waits_for_the_lease() {
    let tmp = tempfile::tempdir().unwrap();
    let core = test_service(tmp.path());
    let coordinator = "installer";
    core.windows
        .entries
        .lock()
        .unwrap()
        .insert(coordinator.into(), Weak::new());
    let ticket = core
        .upgrade(coordinator, "upgrade_begin", &json!({}))
        .unwrap();
    // Reproduce the interval between unregistering the event connection and
    // expire() obtaining the lease lock from an already admitted commit.
    core.windows.entries.lock().unwrap().remove(coordinator);
    let error = core
        .upgrade(coordinator, "upgrade_commit", &ticket)
        .unwrap_err();
    assert!(error.contains("disconnected"));
    assert!(!core.upgrade.stopping());
    assert!(!core.upgrade.active());
    assert!(core.gate.enter().is_some());
}

#[test]
fn opening_a_workspace_after_a_manager_panic_never_reuses_the_poisoned_state() {
    // Exercise the actual process-wide store, without a parallel test owning
    // an actor or replacing the data directory during shutdown.
    const CHILD: &str = "HUSK_TEST_MANAGER_PANIC_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let thread = std::thread::current();
        let result = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", thread.name().unwrap()])
            .env(CHILD, "1")
            .env_remove("AGENT_SESSION_DB")
            .output()
            .unwrap();
        let output = String::from_utf8_lossy(&result.stdout);
        assert!(
            result.status.success() && output.contains("1 passed"),
            "{output}{}",
            String::from_utf8_lossy(&result.stderr)
        );
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().canonicalize().unwrap();
    let root = home.join("project");
    std::fs::create_dir(&root).unwrap();
    let core = test_service(&home);
    husk_host::office::init_store(core.paths.data_dir.clone());
    let open = || Selection::open(&core, &root, None, false, None, true);
    let first = open().unwrap();
    let old = Arc::downgrade(&first.manager);
    let interrupt = |selection: &Selection| {
        let manager = selection.manager.clone();
        assert!(std::thread::spawn(move || {
            let _guard = manager.lock().unwrap();
            panic!("interrupted workspace operation");
        })
        .join()
        .is_err());
    };
    interrupt(&first);
    // A client still owns this workspace. It must not be displaced.
    assert!(open().is_err());
    assert!(first.manager.is_poisoned());
    drop(first);
    assert!(core.gate.drain());
    assert!(open().is_err());
    assert!(core.gate.resume());
    let restarted = open().unwrap();
    assert_eq!(restarted.root, root);
    assert!(old.upgrade().is_none());
    assert!(!restarted.manager.is_poisoned());
    assert!(core.idle());
    // A system shutdown can arrive before the next idle sweep.
    interrupt(&restarted);
    drop(restarted);
    let core = Arc::new(core);
    core.gate.shutdown();
    tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap()
        .block_on(async {
            core.collect_inactive(&mut Default::default());
        });
    assert!(core.idle());
    drop(core);
    let db = home.join("data/memory.db");
    assert_eq!(husk_store::app_data_dir().unwrap(), home.join("data"));
    drain_memory(&db, std::time::Instant::now() + Duration::from_secs(10)).unwrap();
    // The next owner must actually be able to acquire the database.
    drop(redb::Database::open(&db).unwrap());
}

#[cfg(test)]
#[test]
fn a_blocked_workspace_read_is_independent_of_controls_and_selection() {
    use std::sync::{mpsc, Arc, Mutex};
    use std::time::Duration;

    let tmp = tempfile::tempdir().unwrap();
    let a = tmp.path().join("a");
    let b = tmp.path().join("b");
    std::fs::create_dir(&a).unwrap();
    std::fs::create_dir(&b).unwrap();
    husk_store::enable_test_storage();
    let paths =
        agent_paths::AppPaths::new(tmp.path().join("config"), tmp.path().join("data"), ".husk");
    let (mgr, _events) =
        husk_host::session_manager::SessionManager::spawn_at(Some(a), paths).unwrap();
    let id = mgr.active_id;
    let root = mgr.workspace_root.to_string_lossy().into_owned();
    let kernel = Arc::new(Mutex::new(mgr));
    let (entered, ready) = mpsc::channel();
    let (release, gate) = mpsc::channel();
    let reader = kernel.clone();
    let blocked = std::thread::spawn(move || {
        super::sessions::workspace_query(&reader, |_, active| {
            assert!(active);
            entered.send(()).unwrap();
            gate.recv_timeout(Duration::from_secs(5)).unwrap();
            serde_json::json!("old result")
        })
    });
    ready.recv_timeout(Duration::from_secs(5)).unwrap();
    let submit = |cmd| {
        agent_cmd_inner(
            kernel.clone(),
            cmd,
            Some(SessionTarget {
                id,
                root: root.clone(),
            }),
        )
    };
    submit(UiCommand::Cancel).unwrap();
    assert!(kernel.lock().unwrap().active().unwrap().cancelled());
    let stale = submit(UiCommand::ToolDecision {
        request_id: 7,
        approved: false,
        action: None,
    });
    assert!(stale.unwrap_err().contains("审批 #7 已失效"));
    kernel.lock().unwrap().switch_workspace(b).unwrap();
    release.send(()).unwrap();
    assert!(blocked
        .join()
        .unwrap()
        .unwrap_err()
        .contains("工作区已切换"));
}

#[cfg(test)]
#[test]
fn submissions_require_the_active_workspace_and_session() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("workspace");
    std::fs::create_dir(&root).unwrap();
    husk_store::enable_test_storage();
    let paths =
        agent_paths::AppPaths::new(tmp.path().join("config"), tmp.path().join("data"), ".husk");
    let (mgr, _events) = SessionManager::spawn_at(Some(root), paths).unwrap();
    let target = SessionTarget {
        root: mgr.workspace_root.to_string_lossy().into_owned(),
        id: mgr.active_id,
    };
    let store = mgr.active_store().unwrap();
    let kernel = std::sync::Arc::new(std::sync::Mutex::new(mgr));
    for cmd in [
        UiCommand::Cancel,
        UiCommand::Enqueue {
            text: "/diff".into(),
        },
        UiCommand::Prompt {
            text: "/clear".into(),
        },
        UiCommand::SetPermissionMode {
            mode: "auto".into(),
        },
    ] {
        for wrong in [
            None,
            Some(SessionTarget {
                id: target.id + 1,
                ..target.clone()
            }),
            Some(SessionTarget {
                root: tmp.path().to_string_lossy().into_owned(),
                ..target.clone()
            }),
        ] {
            assert!(agent_cmd_inner(kernel.clone(), cmd.clone(), wrong).is_err());
        }
    }
    assert!(store.meta(target.id).unwrap().queued_prompts.is_empty());
    agent_cmd_inner(
        kernel,
        UiCommand::Enqueue {
            text: "/diff".into(),
        },
        Some(target),
    )
    .unwrap();
}

fn agent_cmd_inner(
    kernel: std::sync::Arc<std::sync::Mutex<SessionManager>>,
    cmd: UiCommand,
    target: Option<SessionTarget>,
) -> Result<(), String> {
    SessionManager::submit(&kernel, &target.ok_or("missing session target")?, cmd)
}
