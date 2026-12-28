//! Real named pipes on Windows CI, real Unix sockets on macOS and Linux.
//! Re-exec this single test so user paths are never changed in a parallel test.
use husk_ipc::{locks, managed, window::Window};
use std::{
    io::{BufRead, BufReader},
    path::PathBuf,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

struct Daemon(Child);
impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
fn launch() -> Daemon {
    launch_binary(std::path::Path::new(env!("CARGO_BIN_EXE_husk-core")))
}

fn launch_binary(binary: &std::path::Path) -> Daemon {
    let mut p = Daemon(
        Command::new(binary)
            .arg("--managed")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let mut response = String::new();
    BufReader::new(p.0.stdout.take().unwrap())
        .read_line(&mut response)
        .unwrap();
    let hello: serde_json::Value = serde_json::from_str(&response).unwrap();
    assert_eq!(hello["pid"], p.0.id());
    p
}
fn wait(p: &mut Daemon) {
    let start = Instant::now();
    while p.0.try_wait().unwrap().is_none() {
        assert!(start.elapsed() < Duration::from_secs(10));
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(p.0.wait().unwrap().success());
}

#[test]
fn native_update_barrier() {
    if std::env::var_os("HUSK_TEST_MAINTENANCE_CHILD").is_none() {
        #[cfg(windows)]
        if std::env::var("HUSK_DISPOSABLE_WINDOWS_RUNNER").as_deref() != Ok("yes") {
            eprintln!("Run only on a disposable Windows CI account");
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let user = tmp.path().canonicalize().unwrap();
        assert!(Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "native_update_barrier", "--nocapture"])
            .current_dir(&user)
            .env("HOME", &user)
            .env("CFFIXED_USER_HOME", &user)
            .env("XDG_DATA_HOME", user.join("data"))
            .env("XDG_CONFIG_HOME", user.join("config"))
            .env_remove("AGENT_SESSION_DB")
            .env("HUSK_TEST_MAINTENANCE_CHILD", tmp.path())
            .status()
            .unwrap()
            .success());
        return;
    }
    let home = PathBuf::from(std::env::var_os("HUSK_TEST_MAINTENANCE_CHILD").unwrap())
        .canonicalize()
        .unwrap();
    let dir = dirs::home_dir().unwrap().join(".husk");
    assert_eq!(managed::home_root().unwrap(), dir);
    #[cfg(not(windows))]
    assert!(dir.starts_with(&home));
    #[cfg(windows)]
    assert_eq!(
        std::env::var("HUSK_DISPOSABLE_WINDOWS_RUNNER").as_deref(),
        Ok("yes")
    );
    assert!(
        !dir.exists() && !dir.is_symlink(),
        "Only run with a fresh profile"
    );
    for option in ["--help", "--version"] {
        let output = Command::new(env!("CARGO_BIN_EXE_husk-core"))
            .arg(option)
            .output()
            .unwrap();
        assert!(output.status.success());
        assert!(String::from_utf8(output.stdout)
            .unwrap()
            .contains(husk_ipc::protocol::BUILD));
        assert!(!dir.exists(), "diagnostics must not initialize a profile");
    }
    let root = home.join("workspace");
    std::fs::create_dir(&root).unwrap();
    // A historical storage directory is a valid workspace. Only creating
    // another profile owner there would conflict with managed storage.
    #[cfg(not(windows))]
    for base in [dirs::data_dir().unwrap(), dirs::config_dir().unwrap()] {
        let protected = base.join("agent-rs");
        std::fs::create_dir_all(&protected).unwrap();
        assert_eq!(
            managed::workspace(&protected).unwrap(),
            protected.canonicalize().unwrap()
        );
        assert!(managed::custom_profile(&protected).is_err());
        assert!(!protected.join(".core-owner").exists());
        std::fs::remove_dir(&protected).unwrap();
    }
    let generation = |file: &str| -> serde_json::Value {
        serde_json::from_slice(&std::fs::read(dir.join("config").join(file)).unwrap()).unwrap()
    };
    let editor = std::env::var_os("HUSK_TEST_ACP_BIN");
    #[cfg(windows)]
    assert!(
        editor.is_some(),
        "The Windows release check requires husk-acp"
    );
    if let Some(editor) = editor.as_deref() {
        // Start from an empty profile. The Unix protocol harness cannot test
        // named pipes, so exercise the same handoff with the native client.
        editor_eof(&root, editor);
        let desktop = generation("desktop.ticket");
        let acp = generation("editor.ticket");
        assert!(desktop["pid"].as_u64().is_some_and(|pid| pid > 0));
        assert_eq!(desktop["pid"], acp["pid"]);
        assert_eq!(desktop["generation"], acp["generation"]);
        assert!(desktop["token"] != acp["token"]);
        let (window, _events) = Window::connect_to(false, Some(&root), false).unwrap();
        let info = window.session("workspace_info", None, None, None).unwrap();
        assert_eq!(info["runtime"]["pid"], desktop["pid"]);
        for path in [dir.parent().unwrap(), &dir, &dir.join("config")] {
            let selected = window
                .session("switch_workspace", None, path.to_str(), None)
                .unwrap();
            assert_eq!(
                selected["root"],
                path.canonicalize().unwrap().to_str().unwrap()
            );
            assert!(selected["active"].as_i64().unwrap() > 0);
        }
        let _guard = window.prepare_update().unwrap();
        assert_eq!(
            generation("retired.json")["generation"],
            desktop["generation"]
        );
        assert!(!dir.join("config/desktop.ticket").exists());
        assert!(!dir.join("config/editor.ticket").exists());
        assert!(locks::startup_permit(&dir).is_err());
    }
    #[cfg(unix)]
    {
        // Replacing the executable must not detach a live client. Once idle,
        // the old process must not serve the next launch during the grace period.
        let copy = home.join("husk-core");
        let staged = home.join("rebuilt");
        std::fs::copy(env!("CARGO_BIN_EXE_husk-core"), &copy).unwrap();
        let mut original = launch_binary(&copy);
        let before = generation("desktop.ticket");
        let (window, events) = Window::connect_to(false, Some(&root), false).unwrap();
        std::fs::copy(&copy, &staged).unwrap();
        std::fs::rename(&staged, &copy).unwrap();
        let selected = window
            .session("switch_workspace", None, home.to_str(), None)
            .unwrap();
        assert_eq!(selected["root"], home.to_str().unwrap());
        assert_eq!(
            generation("desktop.ticket")["generation"],
            before["generation"]
        );
        drop(events);
        wait(&mut original);
        assert_eq!(
            generation("retired.json")["generation"],
            before["generation"]
        );
        assert!(!dir.join("config/desktop.ticket").exists());
        let mut rebuilt = launch_binary(&copy);
        let _events = window.reconnect().unwrap();
        assert_eq!(window.selection().root, home);
        assert_ne!(
            generation("desktop.ticket")["generation"],
            before["generation"]
        );
        let guard = window.prepare_update().unwrap();
        wait(&mut rebuilt);
        drop(guard);

        if let Some(editor) = editor.as_deref() {
            // Race the first idle tick. All six launchers must reach a single
            // replacement, even when the stale listener accepts one of them.
            std::fs::copy(&copy, &staged).unwrap();
            let mut idle = launch_binary(&copy);
            let old = generation("desktop.ticket");
            std::fs::rename(&staged, &copy).unwrap();
            editor_eof(&root, editor);
            wait(&mut idle);
            let next = generation("desktop.ticket");
            assert_eq!(generation("retired.json")["generation"], old["generation"]);
            assert_ne!(next["generation"], old["generation"]);
            assert_eq!(generation("editor.ticket")["pid"], next["pid"]);
            let _events = window.reconnect().unwrap();
            let info = window.session("workspace_info", None, None, None).unwrap();
            assert_eq!(info["runtime"]["pid"], next["pid"]);
            let _guard = window.prepare_update().unwrap();
        }
    }
    let mut old = launch();
    let first = generation("desktop.ticket");
    assert_eq!(first["pid"], old.0.id());
    assert_eq!(first["profile"], "husk-core");
    assert!(dir.join("data/memory.db").is_file());
    for nested in ["dev", "husk-core", "husk-core-dev"] {
        assert!(!dir.join(nested).exists());
    }
    #[cfg(windows)]
    {
        use husk_ipc::windows::{private_file, Pipe};
        for role in ["desktop.ticket", "editor.ticket"] {
            private_file(&dir.join("config").join(role)).unwrap();
        }
        let socket = std::path::Path::new(first["socket"].as_str().unwrap());
        let epoch = first["generation"].as_str().unwrap();
        assert!(Pipe::connect(socket, 0, epoch).is_err());
        assert!(Pipe::connect(socket, old.0.id(), "00000000000000000000000000000000").is_err());
    }
    // Hit one listening endpoint concurrently. On Windows this also exercises
    // busy-pipe recovery and a disconnect between accept and authentication.
    let pid = old.0.id();
    std::thread::scope(|scope| {
        let rendezvous = std::sync::Arc::new(std::sync::Barrier::new(8));
        for _ in 0..8 {
            let barrier = rendezvous.clone();
            let root = &root;
            scope.spawn(move || {
                barrier.wait();
                for _ in 0..5 {
                    let mut d = husk_ipc::Desktop::managed(root).unwrap();
                    assert_eq!(d.execute(husk_ipc::Action::Info).unwrap()["pid"], pid);
                }
            });
        }
    });
    if let Some(editor) = editor.as_deref() {
        editor_eof(&root, editor);
    }
    let (before, _before_events) = Window::connect_to(false, Some(&root), false).unwrap();
    old.0.kill().unwrap();
    old.0.wait().unwrap();
    old = launch();
    let next = generation("desktop.ticket");
    assert_ne!(first["generation"], next["generation"]);
    assert_ne!(first["token"], next["token"]);
    assert!(before.session("workspace_info", None, None, None).is_err());
    let (client, _events) = Window::connect(false).unwrap();
    let (observer, mut events) = Window::connect(false).unwrap();
    let view = client
        .session("switch_workspace", None, root.to_str(), None)
        .unwrap();
    let id = view["active"].as_i64().unwrap();
    assert!(id > 0);
    // A payload above the line limit must use the negotiated, bounded stream.
    let long = "長文\n".repeat(40000);
    let info = client
        .session("workspace_info", None, None, Some(long.into()))
        .unwrap();
    assert_eq!(info["runtime"]["pid"], old.0.id());
    let too_big = client
        .session(
            "workspace_info",
            None,
            None,
            Some("x".repeat(4 * 1024 * 1024).into()),
        )
        .unwrap_err();
    assert!(
        too_big.contains("4 MiB") && !too_big.contains("unknown"),
        "{too_big}"
    );
    let settings = |window: &Window, action: &str, config: serde_json::Value| {
        window.session(
            "device_settings",
            None,
            None,
            Some(serde_json::json!({"kind":"computer","action":action,"config":config})),
        )
    };
    let mut initial = settings(&client, "get", serde_json::Value::Null).unwrap()["config"].clone();
    let stale = initial.clone();
    initial["enabled"] = false.into();
    let expected = settings(&client, "save", initial).unwrap();
    assert_ne!(expected["config"]["revision"], stale["revision"]);
    assert!(settings(&observer, "save", stale).is_err());
    assert_eq!(
        settings(&observer, "get", serde_json::Value::Null).unwrap(),
        expected
    );
    // This local control needs no model or external process. Verify that a
    // second window after installation can recover the original response.
    let intent = serde_json::json!({
        "op":"command", "id":id, "path":root,
        "payload":"UndoLastTurn", "request_id":"pre-update-undo"
    });
    let accepted = client.call(intent.clone()).unwrap();
    assert_eq!(accepted["state"], "accepted");
    // Admission does not imply the undo has committed or released its actor.
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let receipt = client
            .call(serde_json::json!({
                "op":"receipt", "id":id, "path":root, "request_id":"pre-update-undo"
            }))
            .unwrap();
        assert_eq!(receipt["turn"], accepted["turn"]);
        if receipt["state"] == "completed" {
            let status = client
                .session("stream_status", Some(id), root.to_str(), None)
                .unwrap();
            if status["stream"]["running"] == false {
                break;
            }
        } else {
            assert_eq!(receipt["state"], "accepted", "{receipt}");
        }
        assert!(Instant::now() < deadline, "undo did not settle: {receipt}");
        std::thread::sleep(Duration::from_millis(20));
    }
    let guard = client.prepare_update().unwrap();
    wait(&mut old);
    let mut announced = false;
    while let Ok(event) = events.receive() {
        if event["control"] == "upgrading" {
            announced = true;
            break;
        }
    }
    assert!(announced);
    assert!(locks::startup_permit(&dir).is_err());
    let rival = Command::new(env!("CARGO_BIN_EXE_husk-core"))
        .arg("--managed")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut rival = Daemon(rival);
    let deadline = Instant::now() + Duration::from_secs(5);
    while rival.0.try_wait().unwrap().is_none() {
        assert!(
            Instant::now() < deadline,
            "installer allowed a second writer"
        );
        std::thread::sleep(Duration::from_millis(40));
    }
    assert!(!rival.0.wait().unwrap().success());
    assert!(observer
        .session("workspace_info", None, None, None)
        .is_err());
    // A window that observed an explicit stop must not enter the automatic
    // startup path (the installer is still holding startup.lock for 15s).
    observer.set_stopped(true);
    let passive = Instant::now();
    assert!(observer.reconnect().is_err());
    assert!(passive.elapsed() < Duration::from_secs(5));
    assert!(!dir.join("config/desktop.ticket").exists());
    // Simulate a failed package swap. No durable maintenance flag can strand
    // the old program. The same client can attach again to its original id.
    #[cfg(windows)]
    {
        let mut staged = Command::new(std::env::current_exe().unwrap());
        staged.args(["--exact", "installer_fixture"]);
        guard.launch_installer(&staged).unwrap();
        drop(guard);
        let deadline = Instant::now() + Duration::from_secs(10);
        while !home.join("installer-ready").exists() {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(
            locks::startup_permit(&dir).is_err(),
            "GUI exit released installer fence"
        );
        std::fs::write(home.join("installer-done"), b"ok").unwrap();
        while locks::startup_permit(&dir).is_err() {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    #[cfg(unix)]
    drop(guard);
    let mut replacement = launch();
    let passive_events = observer.reconnect().unwrap();
    assert_eq!(
        observer
            .session("workspace_info", None, None, None)
            .unwrap()["runtime"]["pid"],
        replacement.0.id()
    );
    drop(passive_events);
    let _events = client.reconnect().unwrap();
    assert_eq!(client.selection().active, id);
    assert_eq!(
        settings(&client, "get", serde_json::Value::Null).unwrap(),
        expected
    );
    assert_eq!(
        client.session("workspace_info", None, None, None).unwrap()["runtime"]["pid"],
        replacement.0.id()
    );
    // The stale client was offline when another window deleted its
    // selection. Reconnection must stay usable without picking a new target.
    let (stale, old_events) = Window::connect_to(false, Some(&root), false).unwrap();
    assert_eq!(stale.selection().active, id);
    let replayed = stale.call(intent.clone()).unwrap();
    assert_eq!(replayed["turn"], accepted["turn"]);
    assert_eq!(replayed["generation"], accepted["generation"]);
    assert_eq!(replayed["state"], "completed");
    let mut changed = intent;
    changed["payload"] = serde_json::json!({"Prompt":{"text":"changed payload"}});
    assert!(stale.call(changed).unwrap_err().contains("different input"));
    drop(old_events);
    client
        .session("delete", Some(id), root.to_str(), None)
        .unwrap();
    let restored = stale.reconnect().unwrap();
    assert_eq!(stale.selection().root, root);
    assert_eq!(stale.selection().active, 0);
    assert!(stale.call(serde_json::json!({"op":"command","path":root,"id":id,"payload":{"Prompt":{"text":"stale"}}})).is_err());
    drop(restored);
    let _guard = client.prepare_update().unwrap();
    wait(&mut replacement);
    assert!(!dir.join("config/desktop.ticket").exists());
}

fn editor_eof(root: &std::path::Path, editor: &std::ffi::OsStr) {
    use std::io::Write;
    let mut children = Vec::new();
    for _ in 0..6 {
        let mut p = Daemon(
            Command::new(editor)
                .arg("--workspace")
                .arg(root)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap(),
        );
        p.0.stdin
            .take()
            .unwrap()
            .write_all(
                br#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":1}}
"#,
            )
            .unwrap();
        children.push(p);
    }
    for mut p in children {
        wait(&mut p);
        let mut response = String::new();
        BufReader::new(p.0.stdout.take().unwrap())
            .read_line(&mut response)
            .unwrap();
        let result: serde_json::Value = serde_json::from_str(&response).unwrap();
        assert_eq!(result["result"]["protocolVersion"], 1);
    }
}

#[cfg(windows)]
#[test]
fn installer_fixture() {
    let Some(temp) = std::env::var_os("HUSK_TEST_MAINTENANCE_CHILD") else {
        return;
    };
    assert_eq!(
        std::env::var("HUSK_DISPOSABLE_WINDOWS_RUNNER").as_deref(),
        Ok("yes")
    );
    let home = PathBuf::from(temp);
    std::fs::write(home.join("installer-ready"), b"started").unwrap();
    let until = Instant::now() + Duration::from_secs(15);
    while !home.join("installer-done").exists() {
        assert!(Instant::now() < until);
        std::thread::sleep(Duration::from_millis(20));
    }
}
