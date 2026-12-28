#![cfg(unix)]
use husk_ipc::{Action, Desktop};
use std::{
    io::{BufRead, BufReader, Write},
    process::{Child, Command, Stdio},
    time::Duration,
};

struct Process(Child);
impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn desktop_and_editor_capabilities_stay_separate() {
    let temp = tempfile::Builder::new()
        .prefix("husk-core-")
        .permissions({
            use std::os::unix::fs::PermissionsExt;
            std::fs::Permissions::from_mode(0o700)
        })
        .tempdir()
        .unwrap();
    let mut proc = Process(
        Command::new(env!("CARGO_BIN_EXE_husk-core"))
            .arg(temp.path())
            .current_dir(temp.path())
            .env_remove("AGENT_SESSION_DB")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let mut key = [0; 32];
    getrandom::fill(&mut key).unwrap();
    proc.0.stdin.take().unwrap().write_all(&key).unwrap();
    let mut ready = String::new();
    BufReader::new(proc.0.stdout.take().unwrap())
        .read_line(&mut ready)
        .unwrap();
    let mut ticket: serde_json::Value = serde_json::from_str(&ready).unwrap();
    ticket["role"] = "desktop".into();
    ticket["token"] = serde_json::json!(key);
    let bytes = serde_json::to_vec(&ticket).unwrap();
    let mut desktop = Desktop::from_launcher(bytes.as_slice()).unwrap();
    let mut second = Desktop::from_launcher(bytes.as_slice()).unwrap();
    let editor = std::fs::read(temp.path().join("config/editor.ticket")).unwrap();
    assert!(Desktop::from_launcher(editor.as_slice()).is_err());
    assert_eq!(
        desktop.execute(Action::List).unwrap(),
        serde_json::json!([])
    );
    let info = desktop.execute(Action::Info).unwrap();
    assert_eq!(info["pid"], proc.0.id());
    assert_eq!(info["profile"], "pilot");
    assert!(info.get("token").is_none());
    let config = temp.path().join("config");
    let dir = config.join("mcp/example");
    std::fs::create_dir_all(&dir).unwrap();
    let manifest = dir.join("manifest.json");
    let spec = serde_json::json!({
        "name":"Example","id":"example",
        "entry":{"command":std::env::current_exe().unwrap(),"args":["hidden-argument"]}
    });
    std::fs::write(&manifest, spec.to_string()).unwrap();
    std::os::unix::fs::symlink(&dir, config.join("mcp/linked")).unwrap();
    let list = desktop.execute(Action::Connectors).unwrap();
    assert_eq!(list["items"].as_array().unwrap().len(), 1);
    assert!(!list.to_string().contains("hidden-argument"));
    let entry = &list["items"][0];
    assert_eq!(entry["supported"], true);
    let request: Action = serde_json::from_value(serde_json::json!({
        "op":"change_connector","generation":list["generation"],"epoch":list["epoch"],
        "source":entry["source"],"revision":entry["revision"],"action":"enable"
    }))
    .unwrap();
    std::fs::write(&manifest, format!("{}\n", spec)).unwrap();
    assert!(second
        .execute(request)
        .unwrap_err()
        .to_string()
        .contains("清单"));
    let mut remote = spec.clone();
    remote["entry"] = serde_json::json!({"url":"https://example.org"});
    std::fs::write(&manifest, remote.to_string()).unwrap();
    let remote = desktop.execute(Action::Connectors).unwrap();
    assert_eq!(remote["items"][0]["supported"], true);
    assert_eq!(remote["items"][0]["connected"], false);
    for extra in [
        serde_json::json!({"permissions":{"network":["example.org"]}}),
        serde_json::json!({"permissions":{"filesystem":["read:/tmp"]}}),
        serde_json::json!({"entry":{"command":"relative"}}),
        serde_json::json!({"entry":{"url":"http://example.org"}}),
        serde_json::json!({"entry":{"url":"https://example.org?token=do-not-use"}}),
        serde_json::json!({"kind":"wasm"}),
        serde_json::json!({"capabilities":{"hooks":[{"event":"on_response"}]}}),
    ] {
        let mut changed = spec.clone();
        changed
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        std::fs::write(&manifest, changed.to_string()).unwrap();
        assert_eq!(
            desktop.execute(Action::Connectors).unwrap()["items"][0]["supported"],
            false
        );
    }
    let view = desktop.execute(Action::Create).unwrap();
    let id = view["id"].as_i64().unwrap();
    assert_eq!(
        second
            .execute(Action::Inspect { id, before: None })
            .unwrap()["session"],
        id
    );
    assert!(second
        .execute(Action::Cancel {
            id,
            instance: 0,
            generation: view["generation"].as_str().unwrap().into()
        })
        .is_err());
    assert!(second
        .execute(Action::Prompt {
            request_id: "old-prompt".into(),
            id,
            generation: "old-generation".into(),
            text: "must not run".into()
        })
        .unwrap_err()
        .to_string()
        .contains("restarted"));
    assert!(second
        .execute(Action::Decide {
            id,
            instance: view["instance"].as_u64().unwrap(),
            generation: "old-generation".into(),
            request_id: 1,
            approved: true
        })
        .is_err());
    desktop
        .execute(Action::Remember {
            text: "I prefer green tea".into(),
        })
        .unwrap();
    assert!(second
        .execute(Action::Memory)
        .unwrap()
        .to_string()
        .contains("green tea"));
    drop((desktop, second));
    std::thread::sleep(Duration::from_millis(150));
    // SAFETY: this child was just spawned and has not been reaped.
    unsafe {
        libc::kill(proc.0.id() as i32, libc::SIGINT);
    }
    for _ in 0..100 {
        if let Some(status) = proc.0.try_wait().unwrap() {
            assert!(status.success());
            assert!(!temp.path().join("config/editor.ticket").exists());
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!("Core did not exit");
}
