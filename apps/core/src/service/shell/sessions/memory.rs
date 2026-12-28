//! Workspace memory and semantic model management.
use super::{Reply, SessionManager};
use std::sync::MutexGuard;

// Open the same per-workspace store used by the session actor.
fn open_memory(mgr: &SessionManager) -> Result<husk_context::memory::MemoryStore, String> {
    let dir = husk_store::app_data_dir().ok_or("未设置记忆库数据目录")?;
    husk_context::memory::MemoryStore::open(&dir.join("memory.db"), &mgr.workspace_root)
}

pub(super) fn page(
    mgr: MutexGuard<'_, SessionManager>,
    op: &str,
    payload: Option<serde_json::Value>,
) -> Reply {
    let p = payload.as_ref().ok_or("缺少页面参数")?;
    if !mgr.workspace_active {
        return Err("请先打开工作区".into());
    }
    let store = open_memory(&mgr)?;
    if p.get("workspace").and_then(|v| v.as_str())
        != Some(store.workspace_id().to_string().as_str())
    {
        return Err("工作区已切换，请重新打开记忆设置".into());
    }
    drop(mgr);
    match op {
        "memory_page_auto" => {
            store.set_auto_pages(p["enabled"].as_bool().ok_or("缺少开关状态")?)?;
            return Ok(serde_json::Value::Null);
        }
        "memory_page_backup" => return Ok(serde_json::Value::String(store.backup_pages()?)),
        "memory_page_restore" => {
            return Ok(serde_json::json!(
                store.restore_pages(p["archive"].as_str().ok_or("缺少备份")?)?
            ))
        }
        _ => (),
    }
    if op == "memory_page_save" {
        let draft = serde_json::from_value(p["draft"].clone()).map_err(|e| e.to_string())?;
        return serde_json::to_value(store.save_page(draft)?).map_err(|e| e.to_string());
    }
    let id = p["id"].as_u64().ok_or("缺少页面编号")?;
    let version = p["version"].as_u64().ok_or("缺少页面版本")?;
    if op == "memory_page_lock" {
        store.lock_page(id, version, p["locked"].as_bool().ok_or("缺少锁定状态")?)?;
        Ok(serde_json::Value::Null)
    } else if op == "memory_page_delete" {
        store.delete_page(id, version)?;
        Ok(serde_json::Value::Null)
    } else {
        serde_json::to_value(store.page_revision(id, version)?).map_err(|e| e.to_string())
    }
}

pub(super) fn overview(mgr: MutexGuard<'_, SessionManager>) -> Reply {
    let saved = husk_host::prefs::checked_defaults().map_err(|e| e.to_string())?;
    let (enabled, distill) = (saved.memory_enabled, saved.memory_distill);
    let mut out = serde_json::json!({
        "enabled": enabled,
        "distill": distill,
        "runtime": {
            "profile": husk_ipc::managed::name(),
            "path": husk_store::app_data_dir().map(|dir| dir.join("memory.db")),
            "pid": std::process::id(),
            "version": super::super::BUILD,
        },
        "semantic": saved.semantic_recall,
        // On but not ready while the model is still loading.
        "semantic_ready": husk_context::memory::semantic::is_ready(),
        // Whether this build carries the encoder at all — a build
        // without it must not draw a switch that can do nothing.
        "semantic_available": husk_context::memory::semantic::available(),
        // The model's name for the row, and whether its weights are
        // already on disk — turning the switch back on must not offer
        // a download the machine does not need.
        "semantic_model": husk_context::memory::semantic::model_name(),
        "semantic_cached": husk_context::memory::semantic::model_cached(),
        "persona": [],
        "facts": [],
        "episodes": 0,
    });
    match open_memory(&mgr) {
        Ok(s) => {
            let active_workspace = mgr.workspace_active;
            drop(mgr);
            if active_workspace {
                out["auto_pages"] = serde_json::json!(s.auto_pages_enabled()?);
                out["page_workspace"] = serde_json::json!(s.workspace_id().to_string());
                out["pages"] =
                    serde_json::to_value(s.memory_pages()?).map_err(|e| e.to_string())?;
            }
            let active = s.active_preferences()?;
            out["persona"]=s.all_persona()?.into_iter().map(|p|{
                let confirmed=active.iter().any(|a|a.key==p.key && a.scope==p.scope && a.value==p.value);
                serde_json::json!({"key":p.key,"value":p.value,"scope":p.scope,"confirmed":confirmed})
            }).collect();
            out["facts"] = s.review_rows()?.into_iter().map(|f|serde_json::json!({
                "id":f.id,"text":f.text(),"confidence":f.confidence,"created_at":f.recorded_at,
                "version":f.tx.to_string(),"state":f.state,"layer":f.layer,"basis":f.basis
            })).collect();
            out["episodes"] = serde_json::json!(s.count_episodes().unwrap_or(0));
        }
        Err(error) => out["error"] = serde_json::json!(error),
    }
    Ok(out)
}

// The settings pane can poll progress without opening the memory store.
pub(super) fn semantic_progress() -> Reply {
    Ok(serde_json::to_value(husk_context::memory::semantic::progress()).unwrap_or_default())
}

pub(super) fn semantic_retry() -> Reply {
    husk_context::memory::semantic::retry();
    semantic_progress()
}

pub(super) fn semantic_cancel() -> Reply {
    husk_context::memory::semantic::cancel();
    semantic_progress()
}

pub(super) fn semantic_remove() -> Reply {
    Ok(serde_json::json!({
        "removed": husk_context::memory::semantic::remove_model(),
    }))
}

pub(super) fn review(mgr: &SessionManager, op: &str, payload: Option<serde_json::Value>) -> Reply {
    let data = payload.as_ref().ok_or("missing memory request")?;
    let id = data["id"].as_u64().ok_or("missing memory id")?;
    let store = open_memory(mgr)?;
    if op == "memory_explain" {
        return serde_json::to_value(store.explain(id)?).map_err(|e| e.to_string());
    }
    let expected = data["version"]
        .as_str()
        .and_then(|s| s.parse::<u64>().ok())
        .ok_or("missing memory version")?;
    let effective = data
        .get("effective")
        .map(|t| t.as_u64().ok_or("invalid effective time"))
        .transpose()?;
    let result = if op == "memory_correct" {
        let value = data["value"].as_str().ok_or("missing replacement")?;
        let until = data
            .get("until")
            .map(|t| t.as_u64().ok_or("invalid end time"))
            .transpose()?;
        store.correct(id, expected, value, effective, until)?
    } else {
        let decision =
            serde_json::from_value(data["decision"].clone()).map_err(|e| e.to_string())?;
        let view = data["view"]
            .as_str()
            .and_then(|v| v.parse().ok())
            .ok_or("missing review snapshot")?;
        store.review_at(id, expected, decision, effective, Some(view))?
    };
    Ok(serde_json::json!({"id":result.id,"version":result.tx.to_string()}))
}

pub(super) fn set(mgr: &SessionManager, payload: Option<serde_json::Value>) -> Reply {
    let p = payload.ok_or("memory_set needs payload")?;
    let key = p
        .get("key")
        .and_then(|v| v.as_str())
        .ok_or("memory_set needs key")?;
    let value = p
        .get("value")
        .and_then(|v| v.as_str())
        .ok_or("memory_set needs value")?;
    let s = open_memory(mgr)?;
    // Scope is optional on the wire: an older pane writes global.
    let scope = match p.get("scope").and_then(|v| v.as_str()) {
        Some("workspace") => husk_context::memory::PersonaScope::Workspace,
        _ => husk_context::memory::PersonaScope::Global,
    };
    s.set_persona_scoped(scope, key, value)?;
    Ok(serde_json::json!({ "success": true }))
}

pub(super) fn forget(mgr: &SessionManager, payload: Option<serde_json::Value>) -> Reply {
    let p = payload.ok_or("memory_forget needs payload")?;
    let key = p
        .get("key")
        .and_then(|v| v.as_str())
        .ok_or("memory_forget needs key")?;
    let s = open_memory(mgr)?;
    // Scope is optional on the wire: a pane that names one deletes that
    // row alone — the same label may be a separate entry in the other
    // scope — while an older pane still means it everywhere.
    let removed = match p.get("scope").and_then(|v| v.as_str()) {
        Some("workspace") => {
            s.remove_persona_scoped(husk_context::memory::PersonaScope::Workspace, key)?
        }
        Some("global") => {
            s.remove_persona_scoped(husk_context::memory::PersonaScope::Global, key)?
        }
        _ => s.remove_persona(key)?,
    };
    Ok(serde_json::json!({ "success": true, "removed": removed }))
}

pub(super) fn remove_fact(mgr: &SessionManager, payload: Option<serde_json::Value>) -> Reply {
    let p = payload.ok_or("memory_remove_fact needs payload")?;
    let fid = p
        .get("id")
        .and_then(|v| v.as_u64())
        .ok_or("memory_remove_fact needs id")?;
    let s = open_memory(mgr)?;
    let removed = s.remove_fact(fid)?;
    Ok(serde_json::json!({ "success": true, "removed": removed }))
}

pub(super) fn clear(mgr: &SessionManager, payload: Option<serde_json::Value>) -> Reply {
    let p = payload.ok_or("memory_clear needs payload")?;
    let table = p
        .get("table")
        .and_then(|v| v.as_str())
        .ok_or("缺少清理范围")?;
    let s = open_memory(mgr)?;
    if table == "all"
        && mgr.workspace_active
        && p["workspace"].as_str() != Some(s.workspace_id().to_string().as_str())
    {
        return Err("工作区已切换，请重新打开记忆设置".into());
    }
    let removed = s.clear(table)?;
    Ok(serde_json::json!({ "success": true, "removed": removed }))
}
