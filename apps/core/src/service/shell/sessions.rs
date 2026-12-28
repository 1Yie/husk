//! Desktop data operations. Runs inside the profile owner, with a selection
//! supplied by the calling window. Native dialogs stay in the Tauri process.

mod agents;
mod history;
mod memory;
mod models;
mod preferences;
mod workspace;

pub(super) use history::{deletion_receipt, session_view};
pub(super) use husk_host::command::workspace_paths_match;
use husk_host::command::SessionTarget;
use husk_host::session_manager::SessionManager;
pub(super) use models::test_provider_config_op;
use std::sync::Mutex;
pub(super) use workspace::{configure_links, workspace_query};

type Reply = Result<serde_json::Value, String>;

/// New sidebar callers do not consume this legacy full-list field. Crucially
/// the bounded branch never calls sidebar_rows (or serializes its full output).
pub(super) fn workspace_switch_sessions(
    mgr: &SessionManager,
    payload: Option<&serde_json::Value>,
) -> serde_json::Value {
    compatibility_sessions(payload, || {
        mgr.sidebar_rows()
            .iter()
            .map(|(id, title, preview, active, running, pinned)| {
                serde_json::json!({
                    "id": id, "title": title, "preview": preview, "active": active,
                    "running": running, "pinned": pinned
                })
            })
            .collect()
    })
}

fn compatibility_sessions(
    payload: Option<&serde_json::Value>,
    full: impl FnOnce() -> Vec<serde_json::Value>,
) -> serde_json::Value {
    if payload
        .and_then(|p| p.get("sidebar"))
        .and_then(|v| v.as_bool())
        == Some(true)
    {
        serde_json::json!([])
    } else {
        serde_json::json!(full())
    }
}

pub(super) fn session_target(path: Option<&str>, id: Option<i64>) -> Result<SessionTarget, String> {
    SessionTarget::parse(path, id)
}

fn check_workspace(mgr: &SessionManager, root: &str) -> Result<(), String> {
    if !mgr.workspace_active || !workspace_paths_match(root, &mgr.workspace_root) {
        return Err("工作区已切换，请重新选择会话".into());
    }
    Ok(())
}

pub(super) fn dispatch(
    state: std::sync::Arc<Mutex<SessionManager>>,
    op: String,
    id: Option<i64>,
    path: Option<String>,
    payload: Option<serde_json::Value>,
    selected: i64,
    paths: &agent_paths::AppPaths,
    runtime: &tokio::runtime::Handle,
) -> Result<serde_json::Value, String> {
    // These handlers take short snapshots as needed, leaving the manager
    // available to the event forwarder during disk I/O and background jobs.
    match op.as_str() {
        "history_raw"
        | "history_page"
        | "pin"
        | "pin_global"
        | "archive"
        | "rename"
        | "changes_feed"
        | "tool_rows_feed"
        | "code_mode_execution_read" => {
            return history::session_operation(&state, &op, id, path, payload)
        }
        "export" => return history::export(&state, path, id),
        "subagent_transcript" => {
            return history::subagent_transcript(&state, path, id, payload, paths)
        }
        "active_children" => return history::active_children(&state, path, id),
        "bg_list" | "bg_logs" | "bg_control" => {
            return history::background(&state, &op, path, id, payload, runtime)
        }
        "workspace_setup" => return workspace::setup(&state, path),
        "workspace_info" => return workspace::info(&state, selected, paths),
        "projects" => return workspace::projects(&state, selected),
        "artifact_source" => return workspace::artifact_source(&state, selected, payload),
        "stat_paths" => return workspace::stat_paths(&state, selected, payload),
        "recent_artifacts" => return workspace::recent_artifacts(),
        "linked_roots" | "link_root" | "unlink_root" | "set_link_access" => {
            return workspace::links(&state, &op, path, id, payload)
        }
        "workspace_changes" => return workspace::changes(&state, path),
        "git_info" => return workspace_query(&state, workspace::git_info_response)?,
        "list_files" => return workspace::list_files(&state, payload),
        "list_skills" => {
            return workspace_query(&state, |root, _| {
                serde_json::json!(agents::scan_skills(root))
            })
        }
        "remove_mcp" => return agents::remove_mcp(&state, payload, paths),
        "get_provider_api_key" => return models::provider_api_key(payload, paths),
        "get_onboarding_state" => return preferences::onboarding(&state, paths),
        "set_onboarding_state" => return preferences::set_onboarding(payload),
        _ => {}
    }

    // Keep the selected workspace stable for these operations. Only handlers
    // taking ownership of the guard may release it before finishing.
    let mut mgr = state.lock().map_err(|e| e.to_string())?;
    match op.as_str() {
        "list" => Ok(workspace_switch_sessions(&mgr, None)),
        "set_orch" => {
            session_target(path.as_deref(), id)?;
            let mode = serde_json::from_value(
                payload
                    .as_ref()
                    .and_then(|p| p.get("mode"))
                    .cloned()
                    .unwrap_or_default(),
            )
            .map_err(|e| e.to_string())?;
            mgr.set_orch_for(selected, mode)?;
            Ok(serde_json::json!({"mode":mode}))
        }
        "set_fast_mode" => {
            session_target(path.as_deref(), id)?;
            let tier = serde_json::from_value(
                payload
                    .as_ref()
                    .and_then(|p| p.get("tier"))
                    .cloned()
                    .ok_or("set_fast_mode needs payload.tier")?,
            )
            .map_err(|e| e.to_string())?;
            let fast_mode = mgr.set_fast_mode_for(selected, tier)?;
            Ok(serde_json::json!({ "fast_mode": fast_mode }))
        }
        "model_info" => models::info(&mut mgr, selected, payload),
        "get_app_config" => models::config(&mut mgr, selected, paths),
        "save_app_config" => models::save(payload, paths),
        "usage_stats" => Ok(serde_json::json!({ "sessions": mgr.usage_stats() })),
        "agent_overview" => agents::overview(mgr, selected, paths),
        "get_instructions" => Ok(mgr.instructions()),
        "set_instructions" => agents::set_instructions(&mgr, payload),
        "create_skill" => agents::create_skill(&mgr, payload),
        "read_skill" => agents::read_skill(&mgr, payload),
        "delete_skill" => agents::delete_skill(&mgr, payload),
        "create_subagent" => agents::create_subagent(&mgr, payload, paths),
        "read_subagent" => agents::read_subagent(&mgr, payload, paths),
        "delete_subagent" => agents::delete_subagent(&mgr, payload, paths),
        "read_rule" => agents::read_rule(&mgr, payload, paths),
        "save_rule" => agents::save_rule(&mgr, payload, paths),
        "delete_rule" => agents::delete_rule(&mgr, payload, paths),
        "add_mcp" => agents::add_mcp(mgr, payload, paths),
        "get_default_prefs" => preferences::defaults(),
        "get_appearance" => preferences::appearance(),
        "set_appearance" => preferences::set_appearance(payload),
        "get_sandbox_info" => preferences::sandbox(),
        "memory_page_save"
        | "memory_page_delete"
        | "memory_page_revision"
        | "memory_page_auto"
        | "memory_page_lock"
        | "memory_page_backup"
        | "memory_page_restore" => memory::page(mgr, &op, payload),
        "memory_overview" => memory::overview(mgr),
        "semantic_progress" => memory::semantic_progress(),
        "semantic_retry" => memory::semantic_retry(),
        "semantic_cancel" => memory::semantic_cancel(),
        "semantic_remove" => memory::semantic_remove(),
        "memory_explain" | "memory_review" | "memory_correct" => memory::review(&mgr, &op, payload),
        "memory_set" => memory::set(&mgr, payload),
        "memory_forget" => memory::forget(&mgr, payload),
        "memory_remove_fact" => memory::remove_fact(&mgr, payload),
        "memory_clear" => memory::clear(&mgr, payload),
        _ => Err(format!("unknown session op: {op}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_operations_reject_a_stale_workspace_before_touching_the_same_id() {
        husk_store::enable_test_storage();
        let tmp = tempfile::tempdir().unwrap();
        let a = tmp.path().join("a");
        let b = tmp.path().join("b");
        std::fs::create_dir(&a).unwrap();
        std::fs::create_dir(&b).unwrap();
        let paths =
            agent_paths::AppPaths::new(tmp.path().join("config"), tmp.path().join("data"), ".husk");
        let (mut mgr, _events) =
            super::SessionManager::spawn_at(Some(a.clone()), paths.clone()).unwrap();
        let store_a = mgr.active_store().unwrap();
        store_a.set_pinned(1, true).unwrap();
        mgr.switch_workspace(b.clone()).unwrap();
        let store_b = mgr.active_store().unwrap();
        store_b
            .snapshot(1, &[husk_llm::types::ChatMessage::user("only B")])
            .unwrap();
        let state = std::sync::Arc::new(Mutex::new(mgr));
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let call = |op: &str, root: Option<&std::path::Path>, id| {
            super::dispatch(
                state.clone(),
                op.to_owned(),
                id,
                root.map(|p| p.to_string_lossy().into_owned()),
                Some(serde_json::json!({"tools": ["write"], "pinned": true, "child_id": 1})),
                1,
                &paths,
                runtime.handle(),
            )
        };
        for op in [
            "history_page",
            "history_raw",
            "changes_feed",
            "tool_rows_feed",
            "code_mode_execution_read",
            "subagent_transcript",
        ] {
            for (path, id) in [
                (None, Some(1)),
                (Some(&b), None),
                (Some(&b), Some(0)),
                (Some(&b), Some(-1)),
            ] {
                assert!(call(op, path.map(|p| p.as_path()), id).is_err(), "{op}");
            }
            assert!(
                call(op, Some(&a), Some(1))
                    .unwrap_err()
                    .contains("工作区已切换"),
                "{op}"
            );
        }
        assert!(call("workspace_changes", Some(&a), None)
            .unwrap_err()
            .contains("工作区已切换"));
        assert!(call("pin_global", None, Some(1)).is_err());
        call("pin_global", Some(&a), Some(1)).unwrap();
        assert!(store_a.meta(1).unwrap().pinned_global);
        assert!(!store_b.meta(1).unwrap().pinned_global);
        assert_eq!(store_b.list().len(), 1);
        let page = call("history_page", Some(&a.join("../b")), Some(1)).unwrap();
        assert_eq!(page["history_total"], 1);
        // The real window mutation and same-ID stale-target assertions are
        // exercised through the IPC dispatcher in tests/windows_ui.py.
        let mut manager = state.lock().unwrap();
        let fork = manager.fork_session(1).unwrap();
        assert_eq!(fork, 2);
        let warnings = manager.delete_session(fork).unwrap();
        let receipt = super::deletion_receipt(
            fork,
            manager.active_id,
            warnings,
            super::session_view(&store_b, manager.active_id, None),
        );
        assert_eq!(receipt["deleted"], 2);
        assert_eq!(receipt["active"], 1);
        assert!(manager.delete_session(2).is_err());
        drop(manager);
        assert!(call("history_page", Some(&b), Some(2)).is_err());
    }

    #[test]
    fn dispatch_validates_domain_requests_and_rejects_unknown_operations() {
        let tmp = tempfile::tempdir().unwrap();
        let paths =
            agent_paths::AppPaths::new(tmp.path().join("config"), tmp.path().join("data"), ".husk");
        let manager =
            std::sync::Arc::new(Mutex::new(SessionManager::empty(paths.clone()).unwrap()));
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        for (op, expected) in [
            (
                "get_provider_api_key",
                "get_provider_api_key requires provider",
            ),
            ("set_appearance", "set_appearance needs payload"),
            ("memory_page_save", "缺少页面参数"),
            ("memory_forget", "memory_forget needs payload"),
            ("artifact_source", "artifact_source needs payload.path"),
            (
                "memory_page_unknown",
                "unknown session op: memory_page_unknown",
            ),
        ] {
            let result = dispatch(
                manager.clone(),
                op.to_owned(),
                None,
                None,
                None,
                0,
                &paths,
                runtime.handle(),
            );
            assert_eq!(result.unwrap_err(), expected, "{op}");
        }
    }

    #[test]
    fn failed_post_delete_view_preserves_commit_and_cleanup_error() {
        let receipt = super::deletion_receipt(1, 2, vec!["cleanup".into()], Err("read".into()));
        assert_eq!(receipt["deleted"], 1);
        assert_eq!(receipt["active"], 2);
        assert_eq!(receipt["view_failed"], true);
        assert_eq!(receipt["warnings"].as_array().unwrap().len(), 2);
        assert!(receipt.get("history").is_none());
    }

    #[test]
    fn sidebar_ops_and_workspace_switch_do_not_leak_the_legacy_full_list() {
        for op in ["sidebar", "sidebar_page", "sidebar_rows", "sidebar_row"] {
            assert!(super::super::sidebar::handles(op));
        }
        assert!(!super::super::sidebar::handles("projects"));
        let payload = serde_json::json!({"sidebar": true});
        assert_eq!(
            super::compatibility_sessions(Some(&payload), || panic!(
                "bounded caller must not list"
            )),
            serde_json::json!([])
        );
        let legacy = serde_json::json!({"id": 9, "title": "legacy", "active": true});
        assert_eq!(
            super::compatibility_sessions(None, || vec![legacy.clone()]),
            serde_json::json!([legacy])
        );
    }

    #[test]
    fn trace_workspace_guard_accepts_normalized_paths_and_rejects_other_workspaces() {
        let directory = tempfile::tempdir().unwrap();
        let workspace = directory.path().join("workspace");
        let other = directory.path().join("other");
        std::fs::create_dir_all(&workspace).unwrap();
        std::fs::create_dir_all(&other).unwrap();
        let with_dot = workspace.join(".").to_string_lossy().into_owned();
        assert!(workspace_paths_match(&with_dot, &workspace));
        assert!(!workspace_paths_match("", &workspace));
        assert!(!workspace_paths_match(&other.to_string_lossy(), &workspace));
        assert!(!workspace_paths_match(
            &directory.path().join("missing").to_string_lossy(),
            &workspace
        ));
    }

    #[cfg(unix)]
    #[test]
    fn trace_workspace_guard_accepts_a_symlink_to_the_active_workspace() {
        let directory = tempfile::tempdir().unwrap();
        let workspace = directory.path().join("workspace");
        let alias = directory.path().join("alias");
        std::fs::create_dir(&workspace).unwrap();
        std::os::unix::fs::symlink(&workspace, &alias).unwrap();
        assert!(workspace_paths_match(&alias.to_string_lossy(), &workspace));
    }
}
