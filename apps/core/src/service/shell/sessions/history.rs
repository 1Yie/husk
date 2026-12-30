//! Session history, sidebar mutations and live child processes.
use super::super::{feeds, sidebar};
use super::{
    check_workspace, session_target, workspace_paths_match, Mutex, Reply, SessionManager,
    SessionTarget,
};

/// History slice size returned by `open`/`fork`/workspace switches and
/// each `history_page` call — ~5-10 turns worth of stream items, enough
/// for several viewports without mounting the whole session.
const HISTORY_PAGE: usize = 80;
/// Trace rows can contain large tool results; use smaller pages than chat.
const RAW_HISTORY_PAGE: usize = 40;

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct CodeModeExecutionRead {
    agent_id: String,
    execution_id: String,
    read: CodeModeRead,
}

#[derive(serde::Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum CodeModeRead {
    Events { from_sequence: u64 },
    Output { output_id: String, offset: u64 },
}

fn code_mode_execution_read(
    store: &husk_store::SessionStore,
    session_id: i64,
    request: CodeModeExecutionRead,
) -> Result<serde_json::Value, String> {
    use husk_store::{ExecutionLimits, ExecutionScope};
    if session_id <= 0 {
        return Err("invalid session ID".into());
    }
    store
        .meta(session_id)
        .ok_or_else(|| "unknown session".to_string())?;
    let scope = ExecutionScope {
        session_id,
        agent_id: &request.agent_id,
        execution_id: &request.execution_id,
    };
    store
        .execution_info(scope)
        .map_err(|error| error.to_string())?;
    let limits = ExecutionLimits::default();
    match request.read {
        CodeModeRead::Events { from_sequence } => {
            if from_sequence > i64::MAX as u64 {
                return Err("invalid execution sequence".into());
            }
            let page = store
                .execution_events(scope, from_sequence, 64, limits.page_bytes)
                .map_err(|error| error.to_string())?;
            Ok(serde_json::json!({
                "kind": "events", "events": page.events,
                "next_sequence": page.next_sequence, "complete": page.complete,
                "status": serde_json::to_value(page.execution.status).map_err(|e| e.to_string())?
            }))
        }
        CodeModeRead::Output { output_id, offset } => {
            if offset > i64::MAX as u64 {
                return Err("invalid output offset".into());
            }
            let chunk = store
                .execution_output(scope, &output_id, offset, limits.page_bytes)
                .map_err(|error| error.to_string())?;
            Ok(serde_json::json!({
                "kind": "output", "output": chunk.output, "offset": chunk.offset,
                "bytes": chunk.bytes, "next_offset": chunk.next_offset, "complete": chunk.complete
            }))
        }
    }
}

/// Persisted meta fields that seed a rebuilt view — read once per response
/// instead of one full workspace scan per field.
struct PersistedSeed {
    usage: Option<husk_store::SessionUsage>,
    runs: Option<u32>,
    tasks: Option<u32>,
    queued: Vec<String>,
    queue_revision: u64,
}

impl PersistedSeed {
    fn of(store: &husk_store::SessionStore, id: i64) -> Self {
        match store.meta(id) {
            Some(m) => Self {
                usage: m.usage,
                runs: m.runs,
                tasks: m.tasks,
                queued: m.queued_prompts,
                queue_revision: m.queue_revision,
            },
            None => Self {
                usage: None,
                runs: None,
                tasks: None,
                queued: Vec::new(),
                queue_revision: 0,
            },
        }
    }
}

pub(in crate::service::shell) fn session_view(
    store: &husk_store::SessionStore,
    id: i64,
    local: Option<&[husk_llm::ChatMessage]>,
) -> Result<serde_json::Value, String> {
    let (history, total, turns, offset, revision) = if id == 0 {
        Default::default()
    } else {
        SessionManager::display_view(store, id, None, HISTORY_PAGE, local)
            .map_err(|e| e.to_string())?
    };
    let seed = PersistedSeed::of(store, id);
    Ok(serde_json::json!({
        "active": id, "history": history, "history_total": total, "turn_total": turns,
        "turn_offset": offset, "run_total": seed.runs, "task_total": seed.tasks,
        "usage": seed.usage, "queued_prompts": seed.queued, "revision": revision, "queue_revision":seed.queue_revision,
        "interrupted": if id > 0 {store.interrupted_queue(id).map_err(|e|e.to_string())?} else {None},
    }))
}

pub(in crate::service::shell) fn deletion_receipt(
    id: i64,
    active: i64,
    mut warnings: Vec<String>,
    result: Result<serde_json::Value, String>,
) -> serde_json::Value {
    let mut view = result.unwrap_or_else(|error| {
        warnings.push(format!("会话已删除，读取下一会话失败: {error}"));
        serde_json::json!({"active": active, "view_failed": true})
    });
    view["deleted"] = id.into();
    view["warnings"] = warnings.into();
    view
}

pub(super) fn session_operation(
    state: &Mutex<SessionManager>,
    op: &str,
    id: Option<i64>,
    path: Option<String>,
    payload: Option<serde_json::Value>,
) -> Result<serde_json::Value, String> {
    // Register mutation guard up front so even partial failures after disk
    // commits invalidate the sidebar snapshot; call `bump_now()` while still
    // holding the manager lock so concurrent polls cannot read a stale revision.
    let mut mutation = sidebar::Mutation::for_op(op);
    if matches!(op, "pin" | "pin_global" | "archive" | "rename") {
        let SessionTarget { root, id } = session_target(path.as_deref(), id)?;
        let active_store = {
            let mgr = state.lock().map_err(|e| e.to_string())?;
            if mgr.workspace_active && workspace_paths_match(&root, &mgr.workspace_root) {
                mgr.active_store()
            } else {
                None
            }
        };
        let target_path = std::path::Path::new(&root);
        let canon = target_path
            .canonicalize()
            .unwrap_or_else(|_| target_path.to_path_buf());
        if husk_host::external::editor_attached(&canon, id) {
            return Err("编辑器正在使用此会话，请在编辑器中关闭后再修改".into());
        }
        let is_office = husk_host::office::is_office_root(&canon);
        let Some(store) = active_store
            .or_else(|| husk_store::SessionStore::open_existing(&canon).map(std::sync::Arc::new))
        else {
            return Err("session not found".into());
        };
        let (ok, key) = match op {
            "pin" => {
                let pinned = payload
                    .as_ref()
                    .and_then(|p| p.get("pinned"))
                    .and_then(|v| v.as_bool())
                    .ok_or("pin needs payload.pinned")?;
                (
                    store.set_pinned(id, pinned).map_err(|e| e.to_string())?,
                    "pinned",
                )
            }
            "pin_global" => {
                let pinned = payload
                    .as_ref()
                    .and_then(|p| p.get("pinned"))
                    .and_then(|v| v.as_bool())
                    .ok_or("pin_global needs payload.pinned")?;
                (
                    store
                        .set_pinned_global(id, pinned && !is_office)
                        .map_err(|e| e.to_string())?,
                    "pinned",
                )
            }
            "archive" => {
                let archived = payload
                    .as_ref()
                    .and_then(|p| p.get("archived"))
                    .and_then(|v| v.as_bool())
                    .ok_or("archive needs payload.archived")?;
                (
                    store
                        .set_archived(id, archived)
                        .map_err(|e| e.to_string())?,
                    "archived",
                )
            }
            "rename" => {
                let title = payload
                    .as_ref()
                    .and_then(|p| p.get("title"))
                    .and_then(|v| v.as_str())
                    .ok_or("rename needs payload.title")?;
                (
                    store.rename(id, title).map_err(|e| e.to_string())?,
                    "renamed",
                )
            }
            _ => unreachable!(),
        };
        if !ok {
            return Err("session not found".into());
        }
        let archived_flag = op == "archive"
            && payload
                .as_ref()
                .and_then(|p| p.get("archived"))
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
        if archived_flag {
            if let Err(error) = store.clear_last_active(id) {
                tracing::warn!(%error, session = id, "failed to clear last_active on archive");
            }
        }
        state
            .lock()
            .map_err(|e| e.to_string())?
            .refresh_active_metas(&store);
        mutation.bump_now();
        return Ok(serde_json::json!({ key: ok }));
    }
    let mgr = state.lock().map_err(|e| e.to_string())?;
    let SessionTarget { root, id } = session_target(path.as_deref(), id)?;
    check_workspace(&mgr, &root)?;
    if matches!(
        op,
        "history_raw"
            | "history_page"
            | "changes_feed"
            | "tool_rows_feed"
            | "code_mode_execution_read"
    ) {
        let store = mgr.active_store().ok_or("no active workspace")?;
        let local = mgr.conflict_history(id);
        drop(mgr);
        if store.meta_checked(id).map_err(|e| e.to_string())?.is_none() {
            return Err("session not found".into());
        }
        if matches!(
            op,
            "changes_feed" | "tool_rows_feed" | "code_mode_execution_read"
        ) {
            if op == "code_mode_execution_read" {
                let request =
                    serde_json::from_value(payload.ok_or("missing execution read payload")?)
                        .map_err(|e| e.to_string())?;
                return code_mode_execution_read(&store, id, request);
            }
            let tools: Vec<&str> = payload
                .as_ref()
                .and_then(|p| p.get("tools"))
                .and_then(|v| v.as_array())
                .map(|a| a.iter().filter_map(|t| t.as_str()).collect())
                .unwrap_or_default();
            if tools.is_empty() {
                return Err(format!("{op} needs tools"));
            }
            let input = payload.as_ref().ok_or("Missing feed options")?;
            return feeds::read(&store, &root, id, op, &tools, input);
        }
        return match op {
            "history_raw" => {
                let before = payload
                    .as_ref()
                    .and_then(|p| p.get("before"))
                    .and_then(|v| v.as_u64())
                    .map(|v| v as usize);
                // Both halves of the anchor are needed to check it; a partial one
                // is ignored rather than guessed at.
                let anchor_len = payload
                    .as_ref()
                    .and_then(|p| p.get("anchor_len"))
                    .and_then(|v| v.as_u64())
                    .map(|v| v as usize);
                let anchor = payload
                    .as_ref()
                    .and_then(|p| p.get("anchor"))
                    .and_then(|v| v.as_str());
                let anchor = anchor_len.zip(anchor);
                // The anchor is checked against the same snapshot as the page.
                let page =
                    SessionManager::raw_snapshot(&store, id, before, RAW_HISTORY_PAGE, anchor)
                        .map_err(|e| e.to_string())?;
                let end = before.unwrap_or(page.total).min(page.total);
                Ok(serde_json::json!({
                    "history_start": end.saturating_sub(page.history.len()),
                    "history_end": end,
                    "history": page.history,
                    "history_total": page.total,
                    "history_revision": page.revision,
                    "history_anchor_len": page.anchor_len,
                    "history_anchor": page.anchor,
                    "turn_total": page.turns,
                    "turn_offset": page.turn_offset,
                }))
            }
            // `before` is the exclusive end index into persisted chat history.
            "history_page" => {
                let before = payload
                    .as_ref()
                    .and_then(|p| p.get("before"))
                    .and_then(|v| v.as_u64())
                    .map(|v| v as usize);
                let (mut history, total, turns, turn_from, _) = SessionManager::display_view(
                    &store,
                    id,
                    before,
                    HISTORY_PAGE,
                    local.as_deref(),
                )
                .map_err(|e| e.to_string())?;
                let mgr = state.lock().map_err(|e| e.to_string())?;
                check_workspace(&mgr, &root)?;
                mgr.display_device_previews(id, &mut history);
                drop(mgr);
                Ok(
                    serde_json::json!({ "history": history, "history_total": total, "turn_total": turns, "turn_offset": turn_from }),
                )
            }
            _ => Err(format!("unknown session read: {op}")),
        };
    }
    Err("unknown session operation".into())
}

pub(super) fn export(
    state: &Mutex<SessionManager>,
    path: Option<String>,
    id: Option<i64>,
) -> Reply {
    let SessionTarget { root, id } = session_target(path.as_deref(), id)?;
    let store = state
        .lock()
        .map_err(|e| e.to_string())?
        .session_store(&root)
        .ok_or("未找到工作区")?;
    let (title, markdown) = SessionManager::export_session_markdown(&store, id)
        .map_err(|e| e.to_string())?
        .ok_or("会话还没有可导出的记录")?;
    Ok(serde_json::json!({"title":title, "markdown":markdown}))
}

// `subagent_transcript` — one delegated child's saved history. A child is
// identified by the pair the stream tagged it with: its session and its id.
// A new process starts its child ids past every transcript on disk, so an id
// no longer repeats across processes — but the session is still part of the
// key, since two sessions in one workspace can each have a child 3. The
// directory is the one `SubagentHost::persist` writes to (the workspace state
// dir), so the file a child left behind is exactly the one this reads. Only the
// root read takes the kernel lock — the file I/O below is plain disk work.
pub(super) fn subagent_transcript(
    state: &Mutex<SessionManager>,
    path: Option<String>,
    id: Option<i64>,
    payload: Option<serde_json::Value>,
    paths: &agent_paths::AppPaths,
) -> Reply {
    let SessionTarget { root, id } = session_target(path.as_deref(), id)?;
    let child_id = payload
        .as_ref()
        .and_then(|p| p.get("child_id"))
        .and_then(|v| v.as_u64())
        .ok_or("subagent_transcript needs payload.child_id")?;
    let (root, store) = {
        let mgr = state.lock().map_err(|e| e.to_string())?;
        check_workspace(&mgr, &root)?;
        (
            mgr.workspace_root.clone(),
            mgr.active_store().ok_or("no active workspace")?,
        )
    };
    if store.meta_checked(id).map_err(|e| e.to_string())?.is_none() {
        return Err("session not found".into());
    }
    let transcript = husk_host::subagents::transcript_dirs(&root, paths)
        .into_iter()
        .find_map(|dir| husk_host::subagents::find_transcript(&dir, id, child_id));
    let messages = match transcript {
        Some(file) => husk_host::subagents::load_transcript(&file)?,
        None => Vec::new(),
    };
    Ok(serde_json::json!({ "messages": messages }))
}

// `active_children` — the subagents a session is still running. A webview
// that reloads mid-turn loses the events that drew their cards, and the
// history page holds no row for a child that has not reported yet, so a
// reopen would show neither the card nor the 子代理 dock entry. The kernel's
// live registry is the only description left; a session with no live actor
// has no children, so the answer is empty rather than stale.
pub(super) fn active_children(
    state: &Mutex<SessionManager>,
    path: Option<String>,
    id: Option<i64>,
) -> Reply {
    let SessionTarget { root, id } = session_target(path.as_deref(), id)?;
    let (children, approvals, parent_approval, question, instance) = {
        let m = state.lock().map_err(|e| e.to_string())?;
        let (approvals, parent, question) = m
            .handle_at(&root, id)
            .map(|h| h.pending_interactions())
            .unwrap_or_default();
        (
            m.active_children(&root, id),
            approvals,
            parent,
            question,
            m.stream_status(id).and_then(|s| s["instance"].as_u64()),
        )
    };
    Ok(serde_json::json!({
        "instance":instance,"approvals": approvals,
        "parent_approval": parent_approval,
        "question": question,
        "children": children
            .iter()
            .map(|c| serde_json::json!({
                "child_id": c.child_id,
                "background": c.background,
                "label": c.label,
                "task": c.task,
                "waiting": c.waiting,
            }))
            .collect::<Vec<_>>(),
    }))
}

// Background jobs: only the registry handle is taken under the kernel
// lock. `bg_control kill` waits for the monitor to reap the job (up to a
// few seconds) and must not stall the event forwarder meanwhile.
pub(super) fn background(
    state: &Mutex<SessionManager>,
    op: &str,
    path: Option<String>,
    id: Option<i64>,
    payload: Option<serde_json::Value>,
    runtime: &tokio::runtime::Handle,
) -> Reply {
    let SessionTarget { root, id } = session_target(path.as_deref(), id)?;
    let field = |name: &str| payload.as_ref().and_then(|p| p.get(name));
    match op {
        "bg_list" => {
            let mgr = state.lock().map_err(|e| e.to_string())?;
            Ok(serde_json::json!({"jobs": mgr.bg_jobs_for_display(&root, id)}))
        }
        "bg_logs" => {
            let reg = state
                .lock()
                .map_err(|e| e.to_string())?
                .bg_registry(&root, id)
                .ok_or("会话未运行")?;
            let job = field("job")
                .and_then(|v| v.as_str())
                .ok_or("bg_logs needs job")?;
            let lines = field("lines").and_then(|v| v.as_u64()).unwrap_or(80) as usize;
            Ok(serde_json::Value::String(reg.tail(job, lines)?))
        }
        _ => {
            let job = field("job")
                .and_then(|v| v.as_str())
                .ok_or("bg_control needs job")?;
            let action = field("action")
                .and_then(|v| v.as_str())
                .ok_or("bg_control needs action")?;
            let jobs = runtime.block_on(SessionManager::control_job(
                state,
                &SessionTarget { root, id },
                job,
                action,
            ))?;
            Ok(serde_json::json!({ "jobs": jobs }))
        }
    }
}
