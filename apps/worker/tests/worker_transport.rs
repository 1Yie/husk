//! Exercise installed sibling discovery, private staging and the real sandbox.
#![cfg(any(windows, target_os = "macos", target_os = "linux"))]
use agent_sandbox::{snapshot::WorkerScope, spawn::spawn_isolated};
use serde_json::{json, Value};
use std::path::Path;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

#[tokio::test]
async fn isolated_worker_round_trip() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let paths = agent_paths::AppPaths::new(root.join("config"), root.join("data"), ".husk");
    husk_private_fs::private_dir(&paths.data_dir).unwrap();

    #[cfg(target_os = "linux")]
    if std::env::var_os("HUSK_CODE_MODE_CGROUP").is_none() {
        let result = husk_host::runtime::installed_code_mode_runtime(&paths);
        assert!(result.err().is_some_and(|e| e.contains("cgroup")));
        eprintln!("No cgroup delegated, verified refusal");
        return;
    }

    // Explicitly distinguish the installed child from the Cargo harness.
    // Cargo can put test executables anywhere, independently of the worker.
    let exe = std::env::current_exe().unwrap();
    const INSTALLED: &str = "HUSK_TEST_INSTALLED_TRANSPORT";
    if std::env::var_os(INSTALLED).is_none() {
        let package = root.join("bin");
        husk_private_fs::private_dir(&package).unwrap();
        let copy = |file: &Path| {
            let dest = package.join(file.file_name().unwrap());
            std::fs::copy(file, &dest).unwrap();
            dest
        };
        let worker = Path::new(env!("CARGO_BIN_EXE_husk-code-mode-worker"));
        copy(worker);
        #[cfg(target_os = "linux")]
        copy(&worker.with_file_name("agent-sandbox-launcher"));
        let status = std::process::Command::new(copy(&exe))
            .env(INSTALLED, "1")
            .args(["--exact", "isolated_worker_round_trip", "--nocapture"])
            .status()
            .unwrap();
        assert!(status.success());
        return;
    }
    let cfg = husk_host::runtime::installed_code_mode_runtime(&paths).unwrap();
    assert!(!cfg.worker.executable.starts_with(&cfg.storage_root));
    assert!(!cfg
        .storage_root
        .starts_with(cfg.worker.executable.parent().unwrap()));
    assert_eq!(
        cfg.storage_root.canonicalize().unwrap(),
        paths.data_dir.join("code-mode")
    );
    assert!(cfg
        .worker
        .executable
        .canonicalize()
        .unwrap()
        .starts_with(paths.data_dir.join("code-mode-worker")));
    #[cfg(target_os = "linux")]
    assert!(cfg
        .worker
        .linux_launcher
        .as_ref()
        .is_some_and(|p| p.starts_with(&paths.data_dir)));

    for script in [false, true] {
        let mut spec = cfg.worker.clone();
        if script {
            spec.args.push("--tools-only".into());
        }
        let private = WorkerScope::prepare(&cfg.storage_root).unwrap();
        let mut child = spawn_isolated(private, &spec).unwrap();
        let mut input = child.stdin.take().unwrap();
        let mut output = BufReader::new(child.stdout.take().unwrap()).lines();
        let run = async {
            let Some(line) = output.next_line().await.unwrap() else {
                let mut error = Vec::new();
                if let Some(stderr) = child.stderr.take() {
                    stderr.take(8192).read_to_end(&mut error).await.unwrap();
                }
                panic!(
                    "Worker exited before ready (tools_only={script}): {:?}: {}",
                    child.wait().await,
                    String::from_utf8_lossy(&error)
                );
            };
            let ready: Value = serde_json::from_str(&line).unwrap();
            assert_eq!(ready["type"], "ready");
            if !script {
                assert_eq!(ready["version"], agent_code_mode::PROTOCOL_VERSION);
            }
            let body = "if (typeof require !== 'undefined' || typeof fetch !== 'undefined') throw Error('ambient access'); return 21 * 2;";
            let source = if script {
                husk_host::code_mode::tools_only_source(body, b"{}").unwrap()
            } else {
                body.into()
            };
            let start = json!({"type":"start","version":ready["version"],"request":{
                "execution_id":"sandbox-check","source":source}});
            input
                .write_all(format!("{start}\n").as_bytes())
                .await
                .unwrap();
            input.flush().await.unwrap();
            let mut listed = false;
            loop {
                let reply: Value =
                    serde_json::from_str(&output.next_line().await.unwrap().unwrap()).unwrap();
                match reply["type"].as_str() {
                    Some("waiting") => continue,
                    Some("request") if script && !listed => {
                        let request = &reply["request"];
                        assert_eq!(request["operation"]["op"], "list");
                        let frame = json!({"type":"result","id":request["id"],"result":{
                            "Ok":{"tools":[{"name":"read","description":"test"}],"next_cursor":null}}});
                        input
                            .write_all(format!("{frame}\n").as_bytes())
                            .await
                            .unwrap();
                        input.flush().await.unwrap();
                        listed = true;
                    }
                    Some("finish") => {
                        if script {
                            assert_eq!(reply["result"]["Ok"]["output"], json!(["42"]), "{reply}");
                            assert!(listed);
                        } else {
                            assert_eq!(reply["result"]["Ok"], 42, "{reply}");
                        }
                        break;
                    }
                    _ => panic!("Unexpected frame: {reply}"),
                }
            }
            drop(input);
            assert!(child.wait().await.unwrap().success());
        };
        tokio::time::timeout(std::time::Duration::from_secs(20), run)
            .await
            .unwrap();
    }
}
