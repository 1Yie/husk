use super::SessionManager;
use crate::plugins::save_connector;
use agent_paths::AppPaths;
use serde_json::{json, Value};
use std::{fs, path::Path, sync::Arc};

fn install(dir: &Path, value: Value) {
    fs::create_dir_all(dir).unwrap();
    fs::write(dir.join("manifest.json"), value.to_string()).unwrap();
}

fn mixed(id: &str) -> Value {
    json!({"id":id,"name":id,"kind":"mcp","custom":42,
        "entry":{"command":"old","env":{"FOO":"bar"},"timeout":30},
        "capabilities":{"commands":[{"name":id,"description":"test","action":"prompt:test"}],
        "hooks":[{"event":"before_tool_execute","run":{"command":"true"}}]}})
}

#[test]
fn selected_connector_preserves_other_fields_and_sibling() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let paths = AppPaths::new(root.join("config"), root.join("data"), ".test");
    let local = paths.workspace_dir(root).join("plugins/custom");
    let global = paths.config_file("mcp/daily");
    let source = local.to_str().unwrap();
    let mut expected = mixed("daily");
    install(&local, expected.clone());
    install(&global, expected.clone());
    let form =
        json!({"id":"daily","name":"edited","entry":{"command":"new","args":["a b","","\n","\""]}});
    assert!(save_connector(root, &paths, None, form.clone()).is_err());
    assert!(save_connector(&root.join("other"), &paths, Some(source), form.clone()).is_err());
    let mut invalid = form.clone();
    invalid["entry"] = Value::Null;
    assert!(save_connector(root, &paths, Some(source), invalid).is_err());
    assert_eq!(
        fs::read_to_string(local.join("manifest.json")).unwrap(),
        expected.to_string()
    );
    let path = save_connector(root, &paths, Some(source), form.clone()).unwrap();
    expected["name"] = form["name"].clone();
    expected["entry"]["command"] = form["entry"]["command"].clone();
    expected["entry"]["args"] = form["entry"]["args"].clone();
    assert_eq!(
        serde_json::from_slice::<Value>(&fs::read(&path).unwrap()).unwrap(),
        expected
    );
    assert!(SessionManager::remove_plugin(root, "other", source, &paths).is_err());
    SessionManager::remove_plugin(root, "daily", source, &paths).unwrap();
    assert!(!local.exists());
    assert_eq!(
        fs::read_to_string(global.join("manifest.json")).unwrap(),
        mixed("daily").to_string()
    );
}

// The process-wide preferences and session database must start empty.
#[test]
fn workspace_plugin_lifecycle() {
    const PROBE: &str = "HUSK_PLUGIN_TEST_ROOT";
    let Some(dir) = std::env::var_os(PROBE) else {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().canonicalize().unwrap();
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "session_manager::plugin_tests::workspace_plugin_lifecycle",
                "--nocapture",
            ])
            .env(PROBE, &base)
            .env("HOME", &base)
            .env("AGENT_SESSION_DB", base.join("sessions.db"))
            .status()
            .unwrap();
        assert!(status.success());
        return;
    };
    let base = Path::new(&dir);
    let paths = AppPaths::new(base.join("config"), base.join("data"), ".test");
    let (mut mgr, _rx) = SessionManager::spawn_at(None, paths.clone()).unwrap();
    assert!(mgr.plugin_reload_parts().is_none());
    let a = base.join("a");
    let b = base.join("b");
    fs::create_dir_all(&b).unwrap();
    let local = paths.workspace_dir(&a).join("plugins/daily");
    let source = local.to_str().unwrap();
    let mut manifest = mixed("daily");
    manifest["entry"] = json!({"command":"/bin/sh","env":{"READY":base.join("ready")},"args":["-c",r#"
test -f "$READY" || exit 1
while IFS= read -r line; do
    id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9]*\).*/\1/p')
    case "$line" in
        *notifications/initialized*) continue ;;
        *initialize*) result='{"protocolVersion":"2024-11-05","capabilities":{"tools":{}},"serverInfo":{"name":"fixture","version":"1"}}' ;;
        *tools/list*) result='{"tools":[{"name":"pid"}]}' ;;
        *tools/call*) result='{"content":[{"type":"text","text":"'"$$"'"}]}' ;;
        *) continue ;;
    esac
    printf '{"jsonrpc":"2.0","id":%s,"result":%s}\n' "$id" "$result"
done
"#]});
    install(&local, manifest);
    mgr.switch_workspace(a.clone()).unwrap();
    mgr.store
        .snapshot(
            mgr.active_id,
            &[agent_llm::types::ChatMessage::user("keep")],
        )
        .unwrap();
    let runtime = mgr.plugin_reload_parts().unwrap();
    assert_eq!(runtime.reconnect("daily", source).unwrap()["ok"], false);
    assert!(runtime.hooks.is_empty());
    mgr.trust_plugin("daily", source).unwrap();
    assert_eq!(runtime.hooks.len(), 1);
    assert_eq!(mgr.plugin_overview()[0]["connected"], false);
    fs::write(base.join("ready"), "").unwrap();
    assert_eq!(runtime.reconnect("daily", source).unwrap()["ok"], true);
    let pid = || {
        super::plugin_runtime()
            .block_on(
                runtime
                    .snapshot()
                    .unwrap()
                    .dispatch_tool_call("daily__pid", json!({})),
            )
            .unwrap()
            .trim()
            .parse::<u32>()
            .unwrap()
    };
    let first = pid();
    mgr.switch_workspace(b).unwrap();
    mgr.reload_plugins();
    assert!(mgr.plugin_commands().is_empty());
    assert!(mgr.plugin_reload_parts().unwrap().hooks.is_empty());
    assert_eq!(pid(), first);
    mgr.switch_workspace(a).unwrap();
    assert!(Arc::ptr_eq(&runtime, &mgr.plugin_reload_parts().unwrap()));
    assert_eq!(mgr.plugin_commands()[0]["name"], "daily");
    assert_eq!(runtime.hooks.len(), 1);
    assert_eq!(runtime.reconnect("daily", source).unwrap()["ok"], true);
    assert_ne!(pid(), first);
    assert_eq!(mgr.plugin_overview()[0]["connected"], true);
    // A lower-priority source must never borrow the live workspace connection.
    let sibling = paths.config_file("plugins/other-dir");
    install(
        &sibling,
        json!({"id":"daily","name":"global","capabilities":{
            "commands":[{"name":"global","description":"test","action":"prompt:test"}]
        }}),
    );
    let global = sibling.to_str().unwrap();
    let before = pid();
    assert!(runtime.reconnect("daily", global).is_err());
    mgr.set_plugin_enabled("daily", global, false).unwrap();
    assert_eq!(pid(), before);
    let rows = mgr.plugin_overview();
    let row = |dir: &str| rows.iter().find(|row| row["dir"] == dir).unwrap();
    assert_eq!(row(global)["enabled"], false);
    assert_ne!(row(global)["connected"], true);
    assert_eq!(row(source)["enabled"], true);
    assert_eq!(row(source)["connected"], true);
    SessionManager::remove_plugin(&mgr.workspace_root, "daily", global, &paths).unwrap();
    mgr.set_plugin_enabled("daily", source, false).unwrap();
    assert_eq!(runtime.reconnect("daily", source).unwrap()["ok"], false);
    assert!(runtime.hooks.is_empty());
    assert!(runtime.snapshot().unwrap().exported_tools().is_empty());
    SessionManager::remove_plugin(&mgr.workspace_root, "daily", source, &paths).unwrap();
    assert!(mgr.reload_plugins().is_empty());
}
