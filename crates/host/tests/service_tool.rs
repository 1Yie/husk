//! End-to-end: bash(persistent) → service registry → logs/stop,
//! through the real sandbox backend (bwrap on Linux).
#![cfg(unix)]

use std::sync::Arc;

use agent_capabilities::{SandboxCtx, WorkspaceCtx};
use agent_kernel::tools::registry::ToolCtx;
use husk_host::sandbox_prefs::{SandboxLimits, SwitchableSandbox};

/// A context with the detected backend installed, as a shell-capable host has.
fn ctx_with_sandbox(root: &std::path::Path) -> ToolCtx {
    let (detected, _loud) = agent_sandbox::detect_backend();
    let mut ctx = ToolCtx::new().with_workspace(root);
    ctx.install_sandbox(Arc::from(detected));
    agent_tools_shell::services::install_registry(&mut ctx);
    ctx
}

fn runtime() -> &'static tokio::runtime::Runtime {
    static RUNTIME: std::sync::OnceLock<tokio::runtime::Runtime> = std::sync::OnceLock::new();
    RUNTIME.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap()
    })
}

fn call(spec_name: &str, args: serde_json::Value, ctx: Arc<ToolCtx>) -> String {
    let spec = match spec_name {
        "bash" => agent_tools_shell::bash::spec(),
        "service" => agent_tools_shell::services::spec(),
        _ => unreachable!(),
    };
    runtime()
        .block_on((spec.exec)(args, ctx))
        .map(|r| r.content)
        .unwrap_or_else(|e| format!("ERR {e:?}"))
}

#[test]
fn persistent_service_lifecycle() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = Arc::new(ctx_with_sandbox(dir.path()));

    // spawn: a loop that prints immediately then idles.
    let out = call(
        "bash",
        serde_json::json!({
            "command": "for i in 1 2 3; do echo tick$i; sleep 0.2; done; echo ready; sleep 60",
            "persistent": true
        }),
        ctx.clone(),
    );
    assert!(
        out.contains("svc-"),
        "spawn should return a service id: {out}"
    );
    let id = out
        .split_whitespace()
        .find(|t| t.starts_with("id="))
        .unwrap()
        .trim_start_matches("id=")
        .to_string();

    // Readiness depends on sandbox/process scheduling, not a fixed sleep.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let logs = loop {
        let out = call(
            "service",
            serde_json::json!({"action": "logs", "id": id}),
            ctx.clone(),
        );
        if out.contains("ready") || std::time::Instant::now() >= deadline {
            break out;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    };

    // list shows it running.
    let out = call(
        "service",
        serde_json::json!({"action": "list"}),
        ctx.clone(),
    );
    assert!(out.contains(&id), "list should contain {id}: {out}");
    assert!(out.contains("running"), "{id} should be running: {out}");

    // stop kills it.
    let out = call(
        "service",
        serde_json::json!({"action": "stop", "id": id}),
        ctx.clone(),
    );
    assert!(logs.contains("ready"), "log should have 'ready': {logs}");
    assert!(out.contains("stopped"), "stop should report: {out}");

    // gone from the registry.
    let out = call("service", serde_json::json!({"action": "list"}), ctx);
    assert!(!out.contains(&id), "{id} should be gone: {out}");
}

/// Prepared macOS views reject network grants even with a live lease.
#[cfg(target_os = "macos")]
#[test]
fn private_server_with_network_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = ctx_with_sandbox(dir.path());
    #[cfg(target_os = "macos")]
    let (_storage, _view, ctx) = {
        use agent_sandbox::snapshot::{SnapshotBudget, SnapshotPreference};
        use husk_host::execution_view::SessionExecutionView;
        let storage = tempfile::tempdir().unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(storage.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let view = SessionExecutionView::prepare(
            &ctx,
            storage.path(),
            SnapshotBudget {
                max_bytes: 1024 * 1024,
                max_entries: 128,
                max_depth: 16,
            },
            SnapshotPreference::PrivateCopy,
        )
        .unwrap();
        let bound = view.bind(ctx).unwrap();
        (storage, view, bound)
    };
    let ctx = Arc::new(ctx);

    let out = call(
        "bash",
        serde_json::json!({
            "command":"python3 -m http.server 18723 --bind 127.0.0.1", "persistent":true
        }),
        ctx,
    );
    assert!(out.contains("does not grant network"), "{out}");
}

/// A listener launched `persistent` via `bash` must be reachable FROM THE HOST —
/// ordinary High-risk commands (like `python3 -m http.server`) must not demand
/// a `SnapshotLease`, while Critical commands remain refused before execution.
#[test]
fn persistent_server_reachable_from_host() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("index.html"), "hello-host").unwrap();
    // Exercise the ordinary macOS session with its default command backend.
    // Private views have a separate fail-closed contract above.
    #[cfg(target_os = "macos")]
    let ctx = {
        let mut ctx = ToolCtx::new().with_workspace(dir.path());
        ctx.install_sandbox(Arc::new(agent_sandbox::NoneBackend));
        agent_tools_shell::services::install_registry(&mut ctx);
        ctx
    };
    #[cfg(not(target_os = "macos"))]
    let ctx = ctx_with_sandbox(dir.path());
    let ctx = Arc::new(ctx);
    let addr = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap();

    let command = format!("python3 -m http.server {} --bind 127.0.0.1", addr.port());
    let out = call(
        "bash",
        serde_json::json!({"command": command, "persistent": true}),
        ctx.clone(),
    );
    assert!(out.contains("svc-"), "spawn failed: {out}");
    let id = out
        .split_whitespace()
        .find(|t| t.starts_with("id="))
        .unwrap()
        .trim_start_matches("id=")
        .to_string();

    // Give it a moment, then hit it from the host (this test process).
    let mut got = String::new();
    for _ in 0..30 {
        std::thread::sleep(std::time::Duration::from_millis(200));
        if let Ok(mut s) = std::net::TcpStream::connect(addr) {
            use std::io::{Read, Write};
            let _ = s.write_all(b"GET / HTTP/1.0\r\n\r\n");
            let mut buf = String::new();
            let _ = s.read_to_string(&mut buf);
            got = buf;
            if got.contains("hello-host") {
                break;
            }
        }
    }
    assert!(
        got.contains("hello-host"),
        "host should reach the service — got: {got}"
    );

    let out = call(
        "service",
        serde_json::json!({"action": "stop", "id": id}),
        ctx,
    );
    assert!(out.contains("stopped"), "{out}");
}

/// Ordinary unleased sessions must allow `RiskLevel::High` commands through
/// `bash` (after approval), while `RiskLevel::Critical` commands still require
/// a live `SnapshotLease` and refuse before execution.
#[test]
fn high_risk_bash_runs_without_snapshot_lease_while_critical_stays_blocked() {
    let dir = tempfile::tempdir().unwrap();

    // Unconfined `none` backend (ordinary macOS default when sandbox is off).
    let none_ctx = {
        let mut ctx = ToolCtx::new().with_workspace(dir.path());
        ctx.install_sandbox(Arc::new(agent_sandbox::NoneBackend));
        Arc::new(ctx)
    };
    let out = call(
        "bash",
        serde_json::json!({"command": "python3 -c 'print(\"high-risk-ok\")'"}),
        none_ctx,
    );
    assert!(
        !out.contains("requires a live SnapshotLease"),
        "High-risk command must not require a SnapshotLease: {out}"
    );
    assert!(out.contains("high-risk-ok"), "{out}");

    // Detected/confined backend without a live `SnapshotLease`:
    // High-risk script execution runs, while Critical (`rm -rf /`) is refused
    // before execution by `validate_config`.
    let sandbox_ctx = Arc::new(ctx_with_sandbox(dir.path()));
    let high_out = call(
        "bash",
        serde_json::json!({"command": "sh -c 'echo confined-high-ok'"}),
        sandbox_ctx.clone(),
    );
    assert!(
        !high_out.contains("requires a live SnapshotLease"),
        "High-risk command must not require a SnapshotLease: {high_out}"
    );
    assert!(high_out.contains("confined-high-ok"), "{high_out}");

    let critical_out = call(
        "bash",
        serde_json::json!({"command": "rm -rf /"}),
        sandbox_ctx.clone(),
    );
    if sandbox_ctx.sandbox().unwrap().capabilities().filesystem {
        assert!(
            critical_out.contains("requires a live SnapshotLease"),
            "Critical command on confined backend must require SnapshotLease: {critical_out}"
        );
    } else {
        assert!(
            critical_out.contains("refused")
                || critical_out.contains("requires a live SnapshotLease"),
            "Critical command must be refused before execution: {critical_out}"
        );
    }
}

/// The master switch: `enabled:false` routes process tools to the loud
/// `none` backend — same ToolCtx, live toggle, no session restart. The host
/// installs the switchable wrapper; the context itself reads nothing global.
#[test]
fn sandbox_disabled_routes_to_none() {
    let dir = tempfile::tempdir().unwrap();
    // Local, injected switch source: the test never touches the process-global
    // overrides, so it can run in parallel with other sandbox tests.
    // The sandbox default is off; this test is about the ON → OFF flip, so it
    // starts from an explicitly enabled switch.
    let switch = Arc::new(std::sync::RwLock::new(SandboxLimits {
        enabled: Some(true),
        ..Default::default()
    }));
    let (detected, _loud) = agent_sandbox::detect_backend();
    let mut ctx = ToolCtx::new().with_workspace(dir.path());
    let src = switch.clone();
    ctx.install_sandbox(Arc::new(SwitchableSandbox::with_limits(
        Arc::from(detected),
        move || src.read().unwrap().clone(),
    )));
    let ctx = Arc::new(ctx);
    let on = ctx.sandbox().unwrap().id();
    assert_ne!(on, "none-simulated");

    switch.write().unwrap().enabled = Some(false);
    assert_eq!(ctx.sandbox().unwrap().id(), "none");
    assert!(!ctx.sandbox().unwrap().capabilities().filesystem);

    // Even `none` sanitizes the host environment. A temporary HOME under
    // /private/tmp matches the value denylist and must stay unset in the child.
    let home = std::env::var("HOME")
        .ok()
        .filter(|value| agent_sandbox::env_sanitize::is_safe_env("HOME", value));
    let expected = format!("child-home={}", home.as_deref().unwrap_or("unset"));
    let out = call(
        "bash",
        serde_json::json!({"command": r#"printf 'child-home=%s\n' "${HOME-unset}""#}),
        ctx.clone(),
    );
    assert!(out.starts_with("── exit 0 "), "{out}");
    assert_eq!(out.lines().last(), Some(expected.as_str()), "{out}");

    *switch.write().unwrap() = SandboxLimits {
        enabled: Some(true),
        ..Default::default()
    };
    assert_eq!(ctx.sandbox().unwrap().id(), on);
}

/// A session sees only its own services: each context with its own registry
/// lists nothing of the other's, and stopping by the other's id is refused.
#[test]
fn services_are_scoped_to_the_owning_registry() {
    let dir = tempfile::tempdir().unwrap();
    let mut a = ctx_with_sandbox(dir.path());
    agent_tools_shell::services::install_registry(&mut a);
    let mut b = ctx_with_sandbox(dir.path());
    agent_tools_shell::services::install_registry(&mut b);
    let (a, b) = (Arc::new(a), Arc::new(b));

    let out = call(
        "bash",
        serde_json::json!({ "command": "sleep 60", "persistent": true }),
        a.clone(),
    );
    let id = out
        .split_whitespace()
        .find(|t| t.starts_with("id="))
        .expect("spawn returns an id")
        .trim_start_matches("id=")
        .to_string();

    let theirs = call(
        "service",
        serde_json::json!({ "action": "list" }),
        b.clone(),
    );
    assert!(theirs.contains("no services running"), "leaked: {theirs}");
    let stop = call(
        "service",
        serde_json::json!({ "action": "stop", "id": id }),
        b,
    );
    assert!(
        stop.contains("ERR") || stop.contains("no service"),
        "{stop}"
    );

    let mine = call(
        "service",
        serde_json::json!({ "action": "list" }),
        a.clone(),
    );
    assert!(mine.contains(&id), "{mine}");
    call(
        "service",
        serde_json::json!({ "action": "stop", "id": id }),
        a,
    );
}
