//! `agent_session` — session-list + switch/create commands for the sidebar.

use base64::Engine as _;
use tauri::{Manager, State};

use crate::kernel::KernelState;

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
    store: &agent_store::SessionStore,
    session_id: i64,
    request: CodeModeExecutionRead,
) -> Result<serde_json::Value, String> {
    use agent_store::{ExecutionLimits, ExecutionScope};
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

/// The rows `changes_feed` ships, as the webview reads them.
fn change_feed_rows(rows: Vec<(String, String, String)>) -> Vec<serde_json::Value> {
    rows.into_iter()
        .map(|(tool, args, content)| serde_json::json!({ "tool": tool, "args": args, "content": content }))
        .collect()
}

/// The rows `tool_rows_feed` ships, as the webview reads them. `index` is the
/// history coordinate the page the webview holds is sliced in, so the dock can
/// scroll to the row it came from instead of guessing.
fn tool_rows_feed(rows: Vec<agent_store::ToolRow>) -> Vec<serde_json::Value> {
    rows.into_iter()
        .map(|row| {
            serde_json::json!({
                "tool": row.tool,
                "args": row.args,
                "content": row.content,
                "is_error": row.is_error,
                "index": row.index,
            })
        })
        .collect()
}

/// Persisted meta fields that seed a rebuilt view — read once per response
/// instead of one full workspace scan per field.
struct PersistedSeed {
    usage: Option<agent_store::SessionUsage>,
    runs: Option<u32>,
    tasks: Option<u32>,
    queued: Vec<String>,
}

/// New sidebar callers do not consume this legacy full-list field. Crucially
/// the bounded branch never calls sidebar_rows (or serializes its full output).
fn workspace_switch_sessions(
    mgr: &husk_host::session_manager::SessionManager,
    payload: Option<&serde_json::Value>,
) -> serde_json::Value {
    compatibility_sessions(payload, || {
        mgr.sidebar_rows().iter().map(|(id,t,p,a,r,pn)| {
        serde_json::json!({"id":id,"title":t,"preview":p,"active":a,"running":r,"pinned":pn})
    }).collect()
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

impl PersistedSeed {
    fn of(mgr: &husk_host::session_manager::SessionManager, id: i64) -> Self {
        match mgr.store_meta(id) {
            Some(m) => Self {
                usage: m.usage,
                runs: m.runs,
                tasks: m.tasks,
                queued: m.queued_prompts,
            },
            None => Self {
                usage: None,
                runs: None,
                tasks: None,
                queued: Vec::new(),
            },
        }
    }
}

#[tauri::command]
pub async fn agent_session(
    app: tauri::AppHandle,
    state: State<'_, KernelState>,
    op: String,
    id: Option<i64>,
    path: Option<String>,
    payload: Option<serde_json::Value>,
) -> Result<serde_json::Value, String> {
    // Sync commands run on the main thread — and ops like
    // `set_plugin_enabled`/`reload_mcp` block for up to 8s per plugin on
    // MCP handshakes, freezing the whole UI until they finish. Shunt the
    // entire dispatch onto a blocking thread: the UI stays live while the
    // kernel lock is held, and `Runtime::new().block_on` inside
    // `load_plugins` still works because spawn_blocking threads are not a
    // tokio context.
    let kernel = state.inner().0.clone();
    tauri::async_runtime::spawn_blocking(move || {
        agent_session_inner(app, kernel, op, id, path, payload)
    })
    .await
    .map_err(|e| e.to_string())?
}

fn agent_session_inner(
    app: tauri::AppHandle,
    state: std::sync::Arc<std::sync::Mutex<husk_host::session_manager::SessionManager>>,
    op: String,
    id: Option<i64>,
    path: Option<String>,
    payload: Option<serde_json::Value>,
) -> Result<serde_json::Value, String> {
    if op == "code_mode_execution_read" {
        let request: CodeModeExecutionRead =
            serde_json::from_value(payload.ok_or("missing execution read payload")?)
                .map_err(|error| error.to_string())?;
        let requested = std::path::PathBuf::from(path.ok_or("missing workspace path")?)
            .canonicalize()
            .map_err(|error| error.to_string())?;
        let (store, root) = {
            let manager = state.lock().map_err(|error| error.to_string())?;
            (
                manager.active_store().ok_or("no active workspace")?,
                manager.workspace_root.clone(),
            )
        };
        if root.canonicalize().map_err(|error| error.to_string())? != requested {
            return Err("workspace path does not match the active store".into());
        }
        return code_mode_execution_read(&store, id.ok_or("missing session ID")?, request);
    }
    // Native dialogs (rfd → AppKit `runModal`) run on the MAIN thread via a
    // channel, and never while the kernel mutex is held: the modal loop's
    // nested runloop pumps webview IPC callbacks, and a re-entrant
    // `state.lock()` self-deadlocks the main thread (the 0.1.11 spindump:
    // NSSavePanel runModal → WebKit work → pthread mutex wait).
    // Boot opens the already-active conversation to read history. That
    // idempotent open must not force a second cold sidebar catalog scan.
    let _sidebar_mutation = super::sidebar::Mutation::for_op(if op == "open" { "" } else { &op });
    if super::sidebar::handles(&op) {
        return super::sidebar::dispatch(&state, &op, path.as_deref(), id, payload);
    }
    if op == "save_download" {
        return save_download(&app, payload);
    }
    if op == "pick_attachments" {
        let kind = payload
            .as_ref()
            .and_then(|p| p.get("kind"))
            .and_then(|v| v.as_str())
            .unwrap_or("any")
            .to_string();
        let picked = dialog_on_main(&app, move || {
            let mut dlg = rfd::FileDialog::new().set_title("添加附件");
            dlg = match kind.as_str() {
                "image" => {
                    dlg.add_filter("图片", &["png", "jpg", "jpeg", "gif", "webp", "bmp", "svg"])
                }
                "text" => dlg.add_filter(
                    "文本",
                    &[
                        "txt", "md", "markdown", "json", "yaml", "yml", "toml", "xml", "csv",
                        "log", "rs", "ts", "tsx", "js", "jsx", "py", "go", "java", "c", "cc",
                        "cpp", "h", "hpp", "css", "html", "sh", "sql", "ini", "conf", "env",
                    ],
                ),
                _ => dlg,
            };
            dlg.pick_files().unwrap_or_default()
        })
        .unwrap_or_default();
        return Ok(serde_json::json!(picked
            .iter()
            .map(|p: &std::path::PathBuf| p.to_string_lossy().to_string())
            .collect::<Vec<_>>()));
    }
    // Desktop notifications are an OS/D-Bus round-trip with nothing to do with
    // kernel state — deliver them without waiting on the manager lock.
    if op == "notify" {
        return notify_desktop(&app, payload);
    }
    // Cue tones are played by the shell for the same reason, and one more: the
    // webview's audio goes quiet exactly when the window is hidden, which is
    // when the cue matters most. `play` hands off to its own thread, so the
    // reply never waits for the tone.
    if op == "play_cue" {
        if let Some(cue) = payload
            .as_ref()
            .and_then(|p| p.get("cue"))
            .and_then(|v| v.as_str())
            .and_then(super::cue::Cue::parse)
        {
            super::cue::play(cue);
        }
        return Ok(serde_json::json!({ "ok": true }));
    }
    if op == "peek_notification_click" {
        let clicks = NOTIFICATION_CLICKS.lock().map_err(|e| e.to_string())?;
        return serde_json::to_value(clicks.front()).map_err(|e| e.to_string());
    }
    if op == "ack_notification_click" {
        let id = payload
            .as_ref()
            .and_then(|p| p.get("id"))
            .and_then(|id| id.as_u64())
            .ok_or("ack_notification_click needs an id")?;
        let mut clicks = NOTIFICATION_CLICKS.lock().map_err(|e| e.to_string())?;
        if clicks.front().is_some_and(|click| click.id == id) {
            clicks.pop_front();
        }
        return Ok(serde_json::Value::Null);
    }
    if op == "open_workspace_share" {
        let address = payload
            .as_ref()
            .and_then(|p| p.get("address")?.as_str())
            .ok_or("请填写共享地址")?;
        super::workspace_source::open_share(address)?;
        return Ok(serde_json::Value::Null);
    }
    if op == "workspace_setup" {
        let root = path.ok_or("缺少工作区")?;
        if !std::path::Path::new(&root).is_dir() {
            return Err("主目录不可用".into());
        }
        let hub = state.lock().map_err(|e| e.to_string())?.links_hub(&root);
        let (name, links) = hub.setup()?;
        return Ok(serde_json::json!({"path":hub.root(),"name":name,"links":links}));
    }
    // Choosing a directory must not activate it before the form is submitted.
    if matches!(op.as_str(), "pick_workspace_dir" | "prepare_workspace_dir") {
        let source: super::workspace_source::Source = match payload {
            Some(data) => serde_json::from_value(data).map_err(|e| e.to_string())?,
            None => Default::default(),
        };
        let path = if op == "prepare_workspace_dir" {
            let target = std::path::PathBuf::from(path.ok_or("请选择本地文件夹")?);
            source.prepare(&target)?
        } else {
            let picker = source.picker();
            let Some(target) = dialog_on_main(&app, move || picker.pick_folder()).flatten() else {
                return Ok(serde_json::Value::Null);
            };
            if let Some(destination) = source.select(target.clone())? {
                return Ok(serde_json::json!(destination));
            }
            target
        };
        let hub = state
            .lock()
            .map_err(|e| e.to_string())?
            .links_hub(&path.to_string_lossy());
        let (name, links) = hub.setup()?;
        return Ok(serde_json::json!({"path":hub.root(), "name":name, "links":links}));
    }
    // Same reason: filesystem work that has nothing to do with the running
    // session must not block behind the kernel lock.
    if op == "remove_mcp" {
        let id = payload
            .as_ref()
            .and_then(|p| p.get("id"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_lowercase();
        if !valid_slug(&id) {
            return Err("插件 ID 只能是小写字母/数字/-/ _".into());
        }
        let root = {
            let m = state.lock().map_err(|e| e.to_string())?;
            m.workspace_root.clone()
        };
        husk_host::session_manager::SessionManager::remove_plugin(
            &root,
            &id,
            payload
                .as_ref()
                .and_then(|p| p.get("source"))
                .and_then(|v| v.as_str())
                .ok_or("缺少配置来源，请刷新列表")?,
            &crate::kernel::app_paths(),
        )?;
        return Ok(serde_json::json!({ "success": true }));
    }
    // Artifact actions for the office dock — open / reveal / save-as on a
    // workspace-relative path the session produced. All three resolve under
    // the CURRENT workspace root (office mode included — the office root IS
    // the active workspace then); `..` and absolute paths are refused.
    if op == "open_path" || op == "reveal_path" {
        let rel = payload
            .as_ref()
            .and_then(|p| p.get("path"))
            .and_then(|v| v.as_str())
            .ok_or(format!("{op} needs payload.path"))?;
        let root = {
            let m = state.lock().map_err(|e| e.to_string())?;
            m.workspace_root.clone()
        };
        let target = resolve_workspace_path(&root, rel)?;
        if op == "reveal_path" {
            // macOS has a real "reveal" — elsewhere the parent dir opens.
            #[cfg(target_os = "macos")]
            let _ = std::process::Command::new("open")
                .args(["-R"])
                .arg(&target)
                .spawn();
            #[cfg(target_os = "linux")]
            {
                let dir = target.parent().unwrap_or(target.as_path()).to_path_buf();
                let _ = std::process::Command::new("xdg-open").arg(&dir).spawn();
            }
            #[cfg(target_os = "windows")]
            let _ = std::process::Command::new("explorer")
                .arg("/select,")
                .arg(&target)
                .spawn();
        } else {
            #[cfg(target_os = "macos")]
            let _ = std::process::Command::new("open").arg(&target).spawn();
            #[cfg(target_os = "linux")]
            let _ = std::process::Command::new("xdg-open").arg(&target).spawn();
            #[cfg(target_os = "windows")]
            let _ = std::process::Command::new("cmd")
                .args(["/C", "start", "", &target.to_string_lossy()])
                .spawn();
        }
        return Ok(serde_json::json!({ "success": true }));
    }
    // Save-as is a modal dialog → runs through `dialog_on_main`, kernel
    // mutex dropped between the root read and the copy (see the header).
    //「导出记录」— render the transcript under the lock, then release it
    // before the save dialog (same rule as `save_artifact`: never hold the
    // kernel mutex across a main-thread dialog).
    if op == "export" {
        let id = id.ok_or("export needs id")?;
        let (title, markdown) = {
            let m = state.lock().map_err(|e| e.to_string())?;
            m.export_session_markdown(path.as_deref(), id)
                .ok_or("会话还没有可导出的记录")?
        };
        let name = format!("{}.md", export_file_stem(&title));
        let Some(target) = dialog_on_main(&app, move || {
            rfd::FileDialog::new()
                .set_title("导出会话记录")
                .set_file_name(&name)
                .add_filter("Markdown", &["md"])
                .save_file()
        })
        .flatten() else {
            return Ok(serde_json::json!({ "saved": false }));
        };
        std::fs::write(&target, markdown).map_err(|e| format!("export: {e}"))?;
        return Ok(serde_json::json!({
            "saved": true,
            "path": target.to_string_lossy(),
        }));
    }
    if op == "save_artifact" {
        let rel = payload
            .as_ref()
            .and_then(|p| p.get("path"))
            .and_then(|v| v.as_str())
            .ok_or("save_artifact needs payload.path")?;
        let root = {
            let m = state.lock().map_err(|e| e.to_string())?;
            m.workspace_root.clone()
        };
        let src = resolve_workspace_path(&root, rel)?;
        let name = src
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| "artifact".into());
        let Some(target) = dialog_on_main(&app, move || {
            rfd::FileDialog::new()
                .set_title("另存为")
                .set_file_name(&name)
                .save_file()
        })
        .flatten() else {
            return Ok(serde_json::json!({ "saved": false }));
        };
        std::fs::copy(&src, &target).map_err(|e| format!("save_artifact: {e}"))?;
        return Ok(serde_json::json!({
            "saved": true,
            "path": target.to_string_lossy(),
        }));
    }
    // Existence check for the artifacts dock — entries come from tool args,
    // so a file renamed/deleted afterwards (e.g. `web_download` wrote
    // lemonade.png and bash renamed it to .jpg) would list a ghost row.
    // The panel filters these out; the check is a stat under the same
    // workspace-containment rules as the open/reveal ops.
    if op == "stat_paths" {
        let rels: Vec<String> = payload
            .as_ref()
            .and_then(|p| p.get("paths"))
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default();
        let root = {
            let m = state.lock().map_err(|e| e.to_string())?;
            m.workspace_root.clone()
        };
        let mut out = serde_json::Map::new();
        for rel in rels {
            let exists = resolve_workspace_path(&root, &rel)
                .map(|p| p.is_file())
                .unwrap_or(false);
            out.insert(rel, serde_json::Value::Bool(exists));
        }
        return Ok(serde_json::Value::Object(out));
    }
    //「工作」empty state — the most recent files produced under the office
    // workspace (deliverables + downloaded assets), newest first. Walks the
    // office root directly; no kernel lock needed. Hidden entries
    // (.dashi-ppt-project) and officecli crash logs are noise, not deliverables.
    if op == "recent_artifacts" {
        let mut found: Vec<(String, String, u64)> = Vec::new();
        if let Some(root) = husk_host::office::office_root() {
            collect_recent_files(&root, &root, 3, &mut found);
        }
        found.sort_by(|a, b| b.2.cmp(&a.2));
        found.truncate(100);
        return Ok(serde_json::Value::Array(
            found
                .into_iter()
                .map(|(path, name, mtime)| {
                    serde_json::json!({ "path": path, "name": name, "mtime": mtime })
                })
                .collect(),
        ));
    }
    // The settings eye button reads only the selected provider's configured
    // value. Keep the general config view masked and do not resolve handles.
    if op == "get_provider_api_key" {
        let provider = payload
            .as_ref()
            .and_then(|p| p.get("provider"))
            .and_then(|p| p.as_str())
            .ok_or("get_provider_api_key requires provider")?;
        let cfg = agent_llm::AppConfig::load(&crate::kernel::app_paths().config_dir, None)
            .map_err(|_| "无法读取模型配置".to_string())?;
        return Ok(serde_json::Value::String(
            configured_provider_api_key(&cfg, provider)?.to_string(),
        ));
    }
    // The project tree reads every recent project's session index — half a
    // second on a long-lived install. Only the snapshot is taken under the
    // kernel lock; the event forwarder needs that lock for every state change,
    // and holding it through the disk reads delayed every running session's
    // events (an approval looked ignored until the backlog drained).
    if op == "projects" {
        let snapshot = state.lock().map_err(|e| e.to_string())?.projects_snapshot();
        return serde_json::to_value(snapshot.build()).map_err(|e| e.to_string());
    }
    // `changes_feed` — every write-tool result in the WHOLE persisted log.
    // The mounted page is only the newest `HISTORY_PAGE` messages, so a
    // longer session used to reopen with fewer files than it had written:
    // the changes panel is a session-level summary, not a page-level one.
    // Only the results of `payload.tools` ship — the changes panel's writers
    // and the artifact dock's — nothing else in the transcript is needed.
    // Only the store handle is taken under the kernel lock; the journal reads
    // run without it, like `projects` above.
    if op == "changes_feed" {
        let id = id.ok_or("changes_feed needs id")?;
        let tools: Vec<&str> = payload
            .as_ref()
            .and_then(|p| p.get("tools"))
            .and_then(|v| v.as_array())
            .map(|a| a.iter().filter_map(|t| t.as_str()).collect())
            .unwrap_or_default();
        if tools.is_empty() {
            return Err("changes_feed needs tools".into());
        }
        let store = state.lock().map_err(|e| e.to_string())?.active_store();
        let rows = match store {
            Some(store) => store.tool_results(id, &tools).map_err(|e| e.to_string())?,
            None => Vec::new(),
        };
        return Ok(serde_json::json!({ "rows": change_feed_rows(rows) }));
    }
    // `tool_rows_feed` — every delegated child's tool result in the WHOLE
    // persisted log, for the subagent sidebar. Same problem as `changes_feed`:
    // the mounted page is only the newest `HISTORY_PAGE` messages, while the
    // sidebar lists the session. Unlike it, a child's failed call still names
    // the child, so failures ship too — and each row carries its history
    // `index`, which lets the sidebar point at the row the webview already
    // holds. Only the store handle is taken under the kernel lock.
    if op == "tool_rows_feed" {
        let id = id.ok_or("tool_rows_feed needs id")?;
        let tools: Vec<&str> = payload
            .as_ref()
            .and_then(|p| p.get("tools"))
            .and_then(|v| v.as_array())
            .map(|a| a.iter().filter_map(|t| t.as_str()).collect())
            .unwrap_or_default();
        if tools.is_empty() {
            return Err("tool_rows_feed needs tools".into());
        }
        let store = {
            let manager = state.lock().map_err(|e| e.to_string())?;
            if let Some(root) = path.as_deref() {
                if !manager.workspace_active
                    || !workspace_paths_match(root, &manager.workspace_root)
                {
                    return Err("工作区已切换，请重新选择会话".into());
                }
            }
            manager.active_store()
        };
        let rows = match store {
            Some(store) => store.tool_rows(id, &tools).map_err(|e| e.to_string())?,
            None => Vec::new(),
        };
        return Ok(serde_json::json!({ "rows": tool_rows_feed(rows) }));
    }
    // `subagent_transcript` — one delegated child's saved history. A child is
    // identified by the pair the stream tagged it with: its session and its id.
    // A new process starts its child ids past every transcript on disk, so an id
    // no longer repeats across processes — but the session is still part of the
    // key, since two sessions in one workspace can each have a child 3. The
    // directory is the one `SubagentHost::persist` writes to (the workspace state
    // dir), so the file a child left behind is exactly the one this reads. Only the
    // root read takes the kernel lock — the file I/O below is plain disk work.
    if op == "subagent_transcript" {
        let id = id.ok_or("subagent_transcript needs id")?;
        let child_id = payload
            .as_ref()
            .and_then(|p| p.get("child_id"))
            .and_then(|v| v.as_u64())
            .ok_or("subagent_transcript needs payload.child_id")?;
        let root = match path.as_deref().filter(|p| !p.is_empty()) {
            Some(given) => std::path::PathBuf::from(given),
            None => state
                .lock()
                .map_err(|e| e.to_string())?
                .workspace_root
                .clone(),
        };
        let state_dir = crate::kernel::app_paths().workspace_dir(&root);
        let dir = husk_host::subagents::transcript_dir(&state_dir);
        let messages = match husk_host::subagents::find_transcript(&dir, id, child_id) {
            Some(file) => husk_host::subagents::load_transcript(&file)?,
            None => Vec::new(),
        };
        return Ok(serde_json::json!({ "messages": messages }));
    }
    // `active_children` — the subagents a session is still running. A webview
    // that reloads mid-turn loses the events that drew their cards, and the
    // history page holds no row for a child that has not reported yet, so a
    // reopen would show neither the card nor the 子代理 dock entry. The kernel's
    // live registry is the only description left; a session with no live actor
    // has no children, so the answer is empty rather than stale.
    if op == "active_children" {
        let id = id.ok_or("active_children needs id")?;
        let (children, approvals, parent_approval, question) = {
            let m = state.lock().map_err(|e| e.to_string())?;
            let root = match path.as_deref().filter(|p| !p.is_empty()) {
                Some(given) => given.to_string(),
                None => m.workspace_root.to_string_lossy().into_owned(),
            };
            let approvals = m
                .handle_at(&root, id)
                .map(|h| agent_kernel::tools::delegate::pending_child_approvals(h.child_owner))
                .unwrap_or_default();
            let handle = m.handle_at(&root, id);
            (
                m.active_children(&root, id),
                approvals,
                handle.and_then(|h| h.approvals.pending()),
                handle.and_then(|h| h.ask.pending_question()),
            )
        };
        return Ok(serde_json::json!({
            "approvals": approvals,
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
        }));
    }
    // Workspace grants are independent of the foreground project and its sessions.
    if matches!(
        op.as_str(),
        "linked_roots" | "link_root" | "unlink_root" | "set_link_access" | "pick_link_dir"
    ) {
        // The pick itself is the dialog half — no kernel lock while it is up.
        if op == "pick_link_dir" {
            let picked = dialog_on_main(&app, || {
                rfd::FileDialog::new()
                    .set_title("关联工作区目录")
                    .pick_folder()
            })
            .flatten();
            return Ok(picked
                .map(|p| serde_json::json!(p.to_string_lossy()))
                .unwrap_or(serde_json::Value::Null));
        }
        if id.is_some() || payload.as_ref().and_then(|p| p.get("persist")).is_some() {
            return Err("请从项目菜单管理关联工作区".into());
        }
        let root = path.filter(|root| !root.is_empty()).ok_or("缺少工作区")?;
        let hub = state.lock().map_err(|e| e.to_string())?.links_hub(&root);
        if op != "linked_roots" {
            let field = |name: &str| {
                payload
                    .as_ref()
                    .and_then(|p| p.get(name))
                    .and_then(|v| v.as_str())
            };
            let dir = std::path::Path::new(field("path").ok_or("缺少目录")?);
            let access = field("access").unwrap_or("read");
            match op.as_str() {
                "link_root" => hub.grant_directory(dir, access)?,
                "unlink_root" => hub.revoke(dir)?,
                "set_link_access" => hub.set_access(dir, access)?,
                _ => unreachable!(),
            }
        }
        return Ok(serde_json::json!(hub.listing()?));
    }
    // Background jobs: only the registry handle is taken under the kernel
    // lock. `bg_control kill` waits for the monitor to reap the job (up to a
    // few seconds) and must not stall the event forwarder meanwhile.
    if matches!(op.as_str(), "bg_list" | "bg_logs" | "bg_control") {
        let id = id.ok_or_else(|| format!("{op} needs id"))?;
        let given = path.as_deref().filter(|root| !root.is_empty());
        let (root, reg, display) = {
            let mgr = state.lock().map_err(|e| e.to_string())?;
            let root = given
                .map(str::to_string)
                .unwrap_or_else(|| mgr.workspace_root.to_string_lossy().into_owned());
            // Only `bg_list` needs a list; control and logs need the handle.
            // The list outlives the actor: it falls back to the record the
            // session wrote, so the pane still shows what ran and how it ended.
            let display = (op == "bg_list").then(|| mgr.bg_jobs_for_display(&root, id));
            let reg = mgr.bg_registry(&root, id);
            (root, reg, display)
        };
        let field = |name: &str| payload.as_ref().and_then(|p| p.get(name));
        return match op.as_str() {
            "bg_list" => Ok(serde_json::json!({
                "jobs": display.unwrap_or_else(|| serde_json::json!([])),
            })),
            "bg_logs" => {
                let reg = reg.ok_or("会话未运行")?;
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
                let action = field("action").and_then(|v| v.as_str());
                // A restored entry is a record, live actor or not: only its
                // removal means anything, and the record is where it goes.
                if action == Some("remove") {
                    let removed = {
                        let mgr = state.lock().map_err(|e| e.to_string())?;
                        mgr.remove_bg_record(&root, id, job)
                    };
                    if let Some(jobs) = removed {
                        return Ok(serde_json::json!({ "jobs": jobs }));
                    }
                }
                let Some(reg) = reg else {
                    // No actor and no such record entry: there is no process to
                    // stop and nothing left to remove.
                    return Err("会话未运行".to_string());
                };
                match action {
                    Some("kill") => tauri::async_runtime::block_on(reg.kill(job))?,
                    Some("pause") => reg.set_paused(job, true)?,
                    Some("resume") => reg.set_paused(job, false)?,
                    Some("remove") => reg.remove(job)?,
                    other => return Err(format!("bg_control: unknown action {other:?}")),
                }
                // The pane replaces its list with this, so it is the whole one —
                // the restored entries ahead of the live jobs, as `bg_list` gives.
                let mgr = state.lock().map_err(|e| e.to_string())?;
                Ok(serde_json::json!({ "jobs": mgr.bg_jobs_for_display(&root, id) }))
            }
        };
    }
    // 「改动」— the changes panel's workspace-level source: every uncommitted
    // file of the active worktree against HEAD (staged, unstaged and
    // untracked alike) with its line counts and unified diff. The walk reads
    // HEAD blobs and renders a patch per file, so only the root is taken
    // under the kernel lock, like `projects` above — the event forwarder
    // needs that lock for every state change and must not wait on it.
    if op == "workspace_changes" {
        let given = path.as_deref().filter(|root| !root.is_empty());
        let root = match given {
            Some(root) => std::path::PathBuf::from(root),
            None => {
                let mgr = state.lock().map_err(|e| e.to_string())?;
                // No workspace selected is not a successful Git scan.
                if !mgr.workspace_active {
                    return Err("workspace_changes_failed: no active workspace".into());
                }
                mgr.workspace_root.clone()
            }
        };
        let (workspace, prefix) = workspace_changes_scope(&root)?;
        return workspace_changes_response(
            agent_context::git::worktree_changes(&workspace),
            prefix.as_deref(),
        );
    }
    let mut mgr = state.lock().map_err(|e| e.to_string())?;
    // Memory pane ops share one store open — `~/.local/share/husk/memory.db`
    // keyed by the active workspace root, same path as the session actor's.
    let open_memory = |mgr: &husk_host::session_manager::SessionManager| {
        agent_store::app_data_dir().and_then(|d| {
            agent_context::memory::MemoryStore::open(&d.join("memory.db"), &mgr.workspace_root).ok()
        })
    };
    match op.as_str() {
        "list" => Ok(
            serde_json::json!(mgr.sidebar_rows().iter().map(|(id,t,p,a,r,pn)| {
            serde_json::json!({"id":id,"title":t,"preview":p,"active":a,"running":r,"pinned":pn})
        }).collect::<Vec<_>>()),
        ),
        "new" => {
            mgr.new_session();
            Ok(serde_json::json!({"active": mgr.active_id}))
        }
        // `open` also returns the persisted history so the webview can
        // rebuild the stream for a session it has no in-memory view for
        // (first open after launch, or a view that was dropped). The live
        // actor is resumed separately — this is display-only data.
        "open" => {
            let id = id.ok_or("open needs id")?;
            let root = path.as_deref().ok_or("open needs workspace")?;
            if id <= 0 || !mgr.workspace_active || !workspace_paths_match(root, &mgr.workspace_root)
            {
                return Err("工作区已切换，请重新选择会话".into());
            }
            let _sidebar_open_mutation =
                super::sidebar::Mutation::for_op(if mgr.active_id != id { "open" } else { "" });
            mgr.open_session(id);
            // Paged: only the newest slice mounts — older pages stream in
            // on scroll-up via `history_page`. `history_total` lets the
            // webview compute `loadedStart = total - history.len()`.
            let (history, total, turns, turn_from) = mgr
                .display_history_page(id, None, HISTORY_PAGE)
                .map_err(|e| e.to_string())?;
            let persisted = PersistedSeed::of(&mgr, id);
            // `usage` is the persisted last-turn meter — seeds the header
            // stats so a reopened session doesn't read 0/… until the next
            // turn's `Usage` event.
            Ok(serde_json::json!({
                "active": mgr.active_id,
                "history": history,
                "history_total": total,
                "turn_total": turns,
                "turn_offset": turn_from,
                "run_total": persisted.runs,
                "task_total": persisted.tasks,
                "usage": persisted.usage,
                // The composer's parked queue is session state — a rebuilt
                // view seeds it from here; live updates ride `QueuedPrompts`.
                "queued_prompts": persisted.queued,
            }))
        }
        "history_raw" => {
            let id = id.ok_or("history_raw needs id")?;
            let root = path
                .as_deref()
                .filter(|root| !root.is_empty())
                .ok_or("执行轨迹需要工作区路径")?;
            if !workspace_paths_match(root, &mgr.workspace_root) {
                return Err("工作区已切换，请重新打开执行轨迹".into());
            }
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
            let page = mgr
                .store_history_page_checked(id, before, RAW_HISTORY_PAGE, anchor)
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
            let id = id.ok_or("history_page needs id")?;
            let before = payload
                .as_ref()
                .and_then(|p| p.get("before"))
                .and_then(|v| v.as_u64())
                .map(|v| v as usize);
            let (history, total, turns, turn_from) = mgr
                .display_history_page(id, before, HISTORY_PAGE)
                .map_err(|e| e.to_string())?;
            Ok(
                serde_json::json!({ "history": history, "history_total": total, "turn_total": turns, "turn_offset": turn_from }),
            )
        }
        // `delete` mirrors `open` in returning the new active id + its
        // history so the webview can rebuild the stream when the deleted
        // session was the one on screen.
        "delete" => {
            let id = id.ok_or("delete needs id")?;
            mgr.delete_session(id);
            let (history, total, turns, turn_from) = mgr
                .display_history_page(mgr.active_id, None, HISTORY_PAGE)
                .map_err(|e| e.to_string())?;
            let persisted = PersistedSeed::of(&mgr, mgr.active_id);
            Ok(
                serde_json::json!({"active": mgr.active_id, "history": history, "history_total": total, "turn_total": turns,
                "turn_offset": turn_from, "run_total": persisted.runs, "task_total": persisted.tasks, "usage": persisted.usage,
                "queued_prompts": persisted.queued}),
            )
        }
        // `fork` copies the source session's latest snapshot into a new
        // session and activates it — same return shape as `open`.
        "fork" => {
            let id = id.ok_or("fork needs id")?;
            match mgr.fork_session(id) {
                Some(new_id) => {
                    let (history, total, turns, turn_from) = mgr
                        .display_history_page(new_id, None, HISTORY_PAGE)
                        .map_err(|e| e.to_string())?;
                    let persisted = PersistedSeed::of(&mgr, new_id);
                    Ok(serde_json::json!({
                            "active": mgr.active_id,
                            "id": new_id,
                            "history": history,
                            "history_total": total,
                            "turn_total": turns,
                    "turn_offset": turn_from,
                            "run_total": persisted.runs,
                            "task_total": persisted.tasks,
                            "usage": persisted.usage,
                            "queued_prompts": persisted.queued,
                        }))
                }
                None => Err("session has no history to fork yet".into()),
            }
        }
        // Session meta edits — `pin` (workspace), `pin_global`, `archive`,
        // `rename`. Each flips a field in the session's index row; `path`
        // names the workspace (absent = the active one), so rows of every
        // listed project are editable. The sidebar re-reads `projects` after
        // the call, so only the outcome flag comes back.
        "pin" => {
            let id = id.ok_or("pin needs id")?;
            let pinned = payload
                .as_ref()
                .and_then(|p| p.get("pinned"))
                .and_then(|v| v.as_bool())
                .ok_or("pin needs payload.pinned")?;
            let ok = mgr
                .pin_session(path.as_deref(), id, pinned)
                .map_err(|e| e.to_string())?;
            Ok(serde_json::json!({ "pinned": ok }))
        }
        "pin_global" => {
            let id = id.ok_or("pin_global needs id")?;
            let pinned = payload
                .as_ref()
                .and_then(|p| p.get("pinned"))
                .and_then(|v| v.as_bool())
                .ok_or("pin_global needs payload.pinned")?;
            let ok = mgr
                .pin_session_global(path.as_deref(), id, pinned)
                .map_err(|e| e.to_string())?;
            Ok(serde_json::json!({ "pinned": ok }))
        }
        "archive" => {
            let id = id.ok_or("archive needs id")?;
            let archived = payload
                .as_ref()
                .and_then(|p| p.get("archived"))
                .and_then(|v| v.as_bool())
                .ok_or("archive needs payload.archived")?;
            let ok = mgr
                .archive_session(path.as_deref(), id, archived)
                .map_err(|e| e.to_string())?;
            Ok(serde_json::json!({ "archived": ok }))
        }
        "rename" => {
            let id = id.ok_or("rename needs id")?;
            let title = payload
                .as_ref()
                .and_then(|p| p.get("title"))
                .and_then(|v| v.as_str())
                .ok_or("rename needs payload.title")?;
            let ok = mgr
                .rename_session(path.as_deref(), id, title)
                .map_err(|e| e.to_string())?;
            Ok(serde_json::json!({ "renamed": ok }))
        }
        "workspace_info" => {
            let name = mgr.workspace_name();
            // 「最近打开」is the fallback for an EMPTY sidebar 项目 list —
            // when the sidebar already lists the recents the grid is a
            // duplicate, and a removed project's store stays on disk so
            // the empty sidebar still has something to reopen.
            let recents = if mgr.recent_workspaces().is_empty() {
                husk_host::prefs::known_workspaces()
            } else {
                Vec::new()
            };
            Ok(serde_json::json!({
                "root": if mgr.workspace_active { mgr.workspace_root.to_string_lossy().to_string() } else { String::new() },
                "active": mgr.active_id,
                "name": name,
                // The office pseudo-workspace root — the sidebar's「办公」
                // block and the composer compare against it to know when
                // they're rendering office mode.
                "office_root": husk_host::office::office_root()
                    .map(|p| p.canonicalize().unwrap_or(p).to_string_lossy().to_string())
                    .unwrap_or_default(),
                "recents": recents.iter().map(|w| {
                    serde_json::json!({ "path": w.path.to_string_lossy(), "name": w.name, "last_opened": w.last_opened })
                }).collect::<Vec<_>>(),
                "storage_warning": agent_store::session_storage_warning(),
            }))
        }
        // `removed_active` = the open workspace is gone; show the empty state.
        "remove_workspace" => {
            let p = path.ok_or("remove_workspace needs path")?;
            let was_active = mgr.remove_workspace(&p);
            Ok(serde_json::json!({ "removed_active": was_active }))
        }
        // Header chip + the dock's 改动 pill: branch and how much of the
        // worktree is uncommitted. `repo` is what tells a plain folder apart
        // from a clean repository — both report `dirty: 0`, but only the
        // repository has anything to commit.
        "git_info" => {
            if !mgr.workspace_active {
                return Ok(serde_json::json!({
                    "repo": false,
                    "branch": serde_json::Value::Null,
                    "dirty": 0,
                }));
            }
            match agent_context::git::git_snapshot(&mgr.workspace_root) {
                Ok(snap) => Ok(serde_json::json!({
                    "repo": true,
                    "branch": snap.branch,
                    "dirty": snap.dirty_count(),
                })),
                Err(_) => Ok(serde_json::json!({
                    "repo": false,
                    "branch": serde_json::Value::Null,
                    "dirty": 0,
                })),
            }
        }
        "switch_workspace" => {
            let p = path.ok_or("switch_workspace needs path")?;
            if let Some(links) = payload.as_ref().and_then(|v| v.get("links")) {
                #[derive(serde::Deserialize)]
                struct Draft {
                    name: Option<String>,
                    before: Vec<husk_host::links::LinkEntry>,
                    after: Vec<husk_host::links::LinkEntry>,
                }
                if !std::path::Path::new(&p).is_dir() {
                    return Err("主目录不可用".into());
                }
                let draft: Draft =
                    serde_json::from_value(links.clone()).map_err(|e| e.to_string())?;
                mgr.links_hub(&p)
                    .configure(&draft.before, &draft.after, draft.name.as_deref())?;
            }
            mgr.switch_workspace(std::path::PathBuf::from(p))
                .map_err(|e| e.to_string())?;
            let name = mgr.workspace_name();
            let (history, total, turns, turn_from) = mgr
                .display_history_page(mgr.active_id, None, HISTORY_PAGE)
                .map_err(|e| e.to_string())?;
            let persisted = PersistedSeed::of(&mgr, mgr.active_id);
            Ok(serde_json::json!({
                "root": mgr.workspace_root.to_string_lossy(),
                "name": name,
                "active": mgr.active_id,
                "history": history,
                "history_total": total,
                "turn_total": turns,
                "turn_offset": turn_from,
                "run_total": persisted.runs,
                "task_total": persisted.tasks,
                "usage": persisted.usage,
                "queued_prompts": persisted.queued,
                "sessions": workspace_switch_sessions(&mgr, payload.as_ref()),
            }))
        }
        "set_orch" => {
            let mode = serde_json::from_value(
                payload
                    .as_ref()
                    .and_then(|p| p.get("mode"))
                    .cloned()
                    .unwrap_or_default(),
            )
            .map_err(|e| e.to_string())?;
            mgr.set_orch(id, path.as_deref(), mode)?;
            Ok(serde_json::json!({"mode":mode}))
        }
        "set_fast_mode" => {
            let tier = serde_json::from_value(
                payload
                    .as_ref()
                    .and_then(|p| p.get("tier"))
                    .cloned()
                    .ok_or("set_fast_mode needs payload.tier")?,
            )
            .map_err(|e| e.to_string())?;
            let fast_mode = mgr.set_fast_mode(id, path.as_deref(), tier)?;
            Ok(serde_json::json!({ "fast_mode": fast_mode }))
        }
        "model_info" => {
            let info = mgr.model_info();
            Ok(serde_json::to_value(&info).map_err(|e| e.to_string())?)
        }
        // Agent overview — the settings page's read-only display of the
        // agent's configuration surfaces: system-prompt template, live
        // model info, skills, discovered MCP plugins, and the subagent spec.
        // `reload_mcp`/`trust_mcp`/`set_plugin_enabled`: snapshot the shared
        // plugin handles, DROP the manager guard, then run the reload —
        // `load_all` is seconds of MCP handshake I/O per plugin and holding
        // the mutex through it dead-queued every other op behind it.
        "reload_mcp" => {
            let parts = mgr.plugin_reload_parts();
            drop(mgr);
            let plugins = parts
                .as_ref()
                .map(husk_host::session_manager::SessionManager::reload_plugins_detached)
                .unwrap_or_default();
            Ok(serde_json::json!({ "plugins": plugins }))
        }
        // `trust_mcp` — record consent for a repo-local plugin, then reload so
        // it loads without an app restart. Its hooks run local commands, so
        // this is the gate that stands between a cloned repo and code exec.
        "trust_mcp" => {
            let id = payload
                .as_ref()
                .and_then(|p| p.get("id"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_lowercase();
            if !valid_slug(&id) {
                return Err("插件 ID 只能是小写字母/数字/-/ _".into());
            }
            let parts = mgr.plugin_reload_parts();
            drop(mgr);
            let Some(parts) = parts else {
                return Err("plugin router not installed for this workspace".into());
            };
            Ok(serde_json::json!({
                "plugins": husk_host::session_manager::SessionManager::trust_plugin_detached(
                    &parts, &id, payload.as_ref().and_then(|p| p.get("source")).and_then(|v| v.as_str()).ok_or("缺少配置来源，请刷新列表")?,
                )?,
            }))
        }
        // `set_plugin_enabled` — persist the toggle (plugin-state.json) and
        // reload: hooks stop firing / tools stop advertising on the next turn.
        "set_plugin_enabled" => {
            let id = payload
                .as_ref()
                .and_then(|p| p.get("id"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_lowercase();
            let enabled = payload
                .as_ref()
                .and_then(|p| p.get("enabled"))
                .and_then(|v| v.as_bool())
                .unwrap_or(true);
            if !valid_slug(&id) {
                return Err("插件 ID 只能是小写字母/数字/-/ _".into());
            }
            let parts = mgr.plugin_reload_parts();
            drop(mgr);
            let Some(parts) = parts else {
                return Err("plugin router not installed for this workspace".into());
            };
            Ok(serde_json::json!({
                "plugins": husk_host::session_manager::SessionManager::set_plugin_enabled_detached(
                    &parts, &id, payload.as_ref().and_then(|p| p.get("source")).and_then(|v| v.as_str()).ok_or("缺少配置来源，请刷新列表")?, enabled,
                )?,
            }))
        }
        // `usage_stats` — raw per-session token records across workspaces.
        "usage_stats" => Ok(serde_json::json!({ "sessions": mgr.usage_stats() })),
        "agent_overview" => {
            let info = mgr.model_info();
            Ok(serde_json::json!({
                "instructions": husk_host::session::SYSTEM_PROMPT_TEMPLATE,
                "model": serde_json::to_value(&info).map_err(|e| e.to_string())?,
                "skills": scan_skills(&mgr.workspace_root),
                "plugins": mgr.plugin_overview(),
                // The `delegate` TOOL is the driver, not an agent — it's
                // never listed. Rows = built-in agents + `*.md` manifests.
                // One row per name: an override manifest replaces the
                // built-in row it shadows, matching what `delegate` resolves.
                "subagents": husk_host::subagents::agent_rows(
                    &mgr.workspace_root,
                    &crate::kernel::app_paths(),
                )
                    .into_iter()
                    .map(|a| serde_json::json!({
                        "name": a.name,
                        "description": a.description,
                        "prompt": a.prompt,
                        "path": a.path,
                        "global": a.global,
                        "readonly": a.readonly,
                        "model": a.model,
                        "thinking": a.thinking,
                        "builtin": a.path.is_empty(),
                        "editable": a.path.is_empty() || husk_host::subagents::managed_agent(
                            &mgr.workspace_root, &crate::kernel::app_paths(), std::path::Path::new(&a.path),
                        ),
                    }))
                    .collect::<Vec<_>>(),
                // Rule files: standing constraints, one row per name (a
                // workspace rule shadows the global one — `discover_rules`
                // already resolved that).
                "rules": husk_host::rules::discover_rules(
                    &mgr.workspace_root,
                    &crate::kernel::app_paths(),
                )
                    .into_iter()
                    .map(|r| serde_json::json!({
                        "name": r.name,
                        "description": r.description,
                        "globs": r.globs,
                        "always": r.always,
                        "path": r.path,
                        "global": r.global,
                    }))
                    .collect::<Vec<_>>(),
            }))
        }
        // ---- editable agent surfaces (settings "智能体" panes) ----
        // `get_instructions` / `set_instructions` — the AGENTS.md pair the
        // session prompt appends verbatim (global under ~/.config/husk,
        // project at the workspace root).
        "get_instructions" => Ok(mgr.instructions()),
        "set_instructions" => {
            let scope = payload
                .as_ref()
                .and_then(|p| p.get("scope"))
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let content = payload
                .as_ref()
                .and_then(|p| p.get("content"))
                .and_then(|v| v.as_str())
                .unwrap_or("");
            mgr.set_instructions(scope, content)?;
            Ok(serde_json::json!({ "success": true }))
        }
        // `create_skill` — scaffold `<name>/SKILL.md` under the workspace
        // `.pi/skills/` (project) or `~/.pi/agent/skills/` (global).
        "create_skill" => {
            let name = payload
                .as_ref()
                .and_then(|p| p.get("name"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_lowercase();
            let desc = payload
                .as_ref()
                .and_then(|p| p.get("description"))
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let body = payload
                .as_ref()
                .and_then(|p| p.get("body"))
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let global = payload
                .as_ref()
                .and_then(|p| p.get("scope"))
                .and_then(|v| v.as_str())
                == Some("global");
            if !valid_slug(&name) {
                return Err("技能名只能是小写字母/数字/-/ _".into());
            }
            let base = if global {
                dirs::home_dir().map(|h| h.join(".pi/agent/skills"))
            } else {
                Some(mgr.workspace_root.join(".pi/skills"))
            }
            .ok_or("no skills dir")?;
            let dir = base.join(&name);
            std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
            let path = dir.join("SKILL.md");
            std::fs::write(
                &path,
                format!("---\nname: {name}\ndescription: {desc}\n---\n\n{body}\n"),
            )
            .map_err(|e| e.to_string())?;
            Ok(serde_json::json!({ "success": true, "path": path.to_string_lossy() }))
        }
        // `read_skill` / `delete_skill` — skills live in pi's dirs: global
        // `~/.pi/agent/skills/<name>/SKILL.md`, workspace
        // `<ws>/.pi/skills/<name>/SKILL.md`. Only those two are writable;
        // anything else the scanner finds (installed packs, other roots) is
        // read-only and has no delete path here.
        "read_skill" => {
            let name = payload
                .as_ref()
                .and_then(|p| p.get("name"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_lowercase();
            let skill = agent_skills::scanner::find_skill(&mgr.workspace_root, &name)
                .ok_or_else(|| format!("找不到技能 {name}"))?;
            let text = std::fs::read_to_string(&skill.path).map_err(|e| e.to_string())?;
            Ok(serde_json::json!({
                "name": skill.name,
                "description": skill.description,
                "body": strip_front_matter(&text),
                "scope": if skill.global { "global" } else { "workspace" },
                "writable": skill_is_writable(&mgr.workspace_root, &skill.path),
            }))
        }
        "delete_skill" => {
            let name = payload
                .as_ref()
                .and_then(|p| p.get("name"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_lowercase();
            let skill = agent_skills::scanner::find_skill(&mgr.workspace_root, &name)
                .ok_or_else(|| format!("找不到技能 {name}"))?;
            if !skill_is_writable(&mgr.workspace_root, &skill.path) {
                return Err("该技能不属于可写目录，不能删除".into());
            }
            let dir = skill.path.parent().ok_or("技能路径异常")?;
            std::fs::remove_dir_all(dir).map_err(|e| e.to_string())?;
            Ok(serde_json::json!({ "success": true }))
        }
        // Same shape for subagents: `read_subagent` / `delete_subagent`. A
        // builtin has no file, so deleting one fails with that message rather
        // than silently doing nothing.
        "read_subagent" => {
            let name = payload
                .as_ref()
                .and_then(|p| p.get("name"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_lowercase();
            let paths = crate::kernel::app_paths();
            let Some(source) = payload
                .as_ref()
                .and_then(|p| p.get("source"))
                .and_then(|v| v.as_str())
            else {
                if husk_host::subagents::discover_subagents(&mgr.workspace_root, &paths)
                    .iter()
                    .any(|a| a.name == name)
                {
                    return Err("子代理来源已变更，请刷新列表".into());
                }
                let (n, d, p) = husk_host::subagents::builtin_subagent(&name)
                    .ok_or_else(|| format!("找不到子代理 {name}"))?;
                return Ok(serde_json::json!({
                    "name": n,
                    "description": d,
                    "prompt": p,
                    "model": null,
                    "thinking": null,
                    "builtin": true,
                    "scope": "global",
                    "readonly": husk_host::subagents::builtin_readonly(&n),
                }));
            };
            let path =
                husk_host::subagents::selected_agent(&mgr.workspace_root, &paths, &name, source)
                    .map_err(|e| e.to_string())?;
            let text = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
            let (_, desc, body) = husk_host::subagents::split_agent(&text);
            let fm = husk_host::subagents::agent_frontmatter(&text);
            let workspace_dir = husk_host::subagents::workspace_agent_dir(
                &mgr.workspace_root,
                &crate::kernel::app_paths(),
            );
            Ok(serde_json::json!({
                "name": name,
                "description": desc.unwrap_or_default(),
                "prompt": body,
                "model": fm.model,
                "thinking": fm.thinking,
                "builtin": false,
                "readonly": fm.readonly,
                "scope": if path.starts_with(&workspace_dir) { "workspace" } else { "global" },
            }))
        }
        "delete_subagent" => {
            let name = payload
                .as_ref()
                .and_then(|p| p.get("name"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_lowercase();
            let path = husk_host::subagents::selected_agent(
                &mgr.workspace_root,
                &crate::kernel::app_paths(),
                &name,
                payload
                    .as_ref()
                    .and_then(|p| p.get("source"))
                    .and_then(|v| v.as_str())
                    .ok_or("缺少配置来源，请刷新列表")?,
            )
            .map_err(|e| e.to_string())?;
            std::fs::remove_file(&path).map_err(|e| e.to_string())?;
            Ok(serde_json::json!({ "success": true }))
        }
        // `rules` — standing constraints (rule files), distinct from skills:
        // same trio as the subagent ops, but every rule has a file. A
        // workspace rule shadows the global one of the same stem, and saving
        // into the other scope moves the file (see `rules::save_rule`).
        "read_rule" => {
            let name = payload
                .as_ref()
                .and_then(|p| p.get("name"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_lowercase();
            let rule =
                husk_host::rules::discover_rules(&mgr.workspace_root, &crate::kernel::app_paths())
                    .into_iter()
                    .find(|r| r.name.to_lowercase() == name)
                    .ok_or_else(|| format!("找不到规则 {name}"))?;
            Ok(serde_json::json!({
                "name": rule.name,
                "description": rule.description,
                "globs": rule.globs,
                "always": rule.always,
                "body": rule.body,
                "scope": if rule.global { "global" } else { "workspace" },
            }))
        }
        "save_rule" => {
            let name = payload
                .as_ref()
                .and_then(|p| p.get("name"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_lowercase();
            let description = payload
                .as_ref()
                .and_then(|p| p.get("description"))
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let globs: Vec<String> = payload
                .as_ref()
                .and_then(|p| p.get("globs"))
                .and_then(|v| v.as_array())
                .map(|rows| {
                    rows.iter()
                        .filter_map(|g| g.as_str())
                        .map(|g| g.trim().to_string())
                        .filter(|g| !g.is_empty())
                        .collect()
                })
                .unwrap_or_default();
            let always = payload
                .as_ref()
                .and_then(|p| p.get("always"))
                .and_then(|v| v.as_bool())
                .unwrap_or(globs.is_empty());
            let body = payload
                .as_ref()
                .and_then(|p| p.get("body"))
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let global = payload
                .as_ref()
                .and_then(|p| p.get("scope"))
                .and_then(|v| v.as_str())
                == Some("global");
            if !valid_slug(&name) {
                return Err("规则名只能是小写字母/数字/-/ _".into());
            }
            if body.trim().is_empty() {
                return Err("规则内容不能为空".into());
            }
            let path = husk_host::rules::save_rule(
                &mgr.workspace_root,
                &crate::kernel::app_paths(),
                &name,
                global,
                description,
                &globs,
                always,
                body,
            )
            .map_err(|e| e.to_string())?;
            Ok(serde_json::json!({ "success": true, "path": path.to_string_lossy() }))
        }
        "delete_rule" => {
            let name = payload
                .as_ref()
                .and_then(|p| p.get("name"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_lowercase();
            let paths = crate::kernel::app_paths();
            // An explicit scope deletes that file; without one the workspace
            // copy goes first — the one `read_rule` would have shown.
            let path = match payload
                .as_ref()
                .and_then(|p| p.get("scope"))
                .and_then(|v| v.as_str())
            {
                Some(scope) => {
                    let file = husk_host::rules::rule_file(
                        &mgr.workspace_root,
                        &paths,
                        &name,
                        scope == "global",
                    );
                    file.is_file().then_some(file)
                }
                None => husk_host::rules::find_rule_file(&mgr.workspace_root, &paths, &name),
            }
            .ok_or_else(|| format!("找不到规则 {name}"))?;
            std::fs::remove_file(&path).map_err(|e| e.to_string())?;
            Ok(serde_json::json!({ "success": true }))
        }
        "add_mcp" => {
            let id = payload
                .as_ref()
                .and_then(|p| p.get("id"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_lowercase();
            let name = payload
                .as_ref()
                .and_then(|p| p.get("name"))
                .and_then(|v| v.as_str())
                .unwrap_or(&id)
                .to_string();
            let http = payload
                .as_ref()
                .and_then(|p| p.get("transport"))
                .and_then(|v| v.as_str())
                == Some("http");
            let command = payload
                .as_ref()
                .and_then(|p| p.get("command"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            let url = payload
                .as_ref()
                .and_then(|p| p.get("url"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            let args = payload
                .as_ref()
                .and_then(|p| p.get("args"))
                .map(|v| serde_json::from_value::<Vec<String>>(v.clone()))
                .transpose()
                .map_err(|_| "参数必须是字符串数组")?
                .unwrap_or_default();
            let headers = payload
                .as_ref()
                .and_then(|p| p.get("headers"))
                .map(|v| {
                    serde_json::from_value::<std::collections::BTreeMap<String, String>>(v.clone())
                })
                .transpose()
                .map_err(|_| "请求头格式无效")?
                .unwrap_or_default();
            if !valid_slug(&id) {
                return Err("插件 ID 只能是小写字母/数字/-/ _".into());
            }
            // entry shape picks the transport — `{url}` = streamable HTTP,
            // `{command, args}` = spawned stdio child (mcp.rs §Transport).
            let entry = if http {
                if !(url.starts_with("http://") || url.starts_with("https://")) {
                    return Err("url 需要是 http(s) 地址".into());
                }
                let mut e = serde_json::json!({ "url": url });
                if !headers.is_empty() {
                    e["headers"] = serde_json::json!(headers);
                }
                e
            } else {
                if command.is_empty() {
                    return Err("command 不能为空".into());
                }
                serde_json::json!({ "command": command, "args": args })
            };
            let source = payload
                .as_ref()
                .and_then(|p| p.get("source"))
                .and_then(|v| v.as_str());
            let path = husk_host::plugins::save_connector(
                &mgr.workspace_root,
                &crate::kernel::app_paths(),
                source,
                new_mcp_manifest(&id, &name, entry),
            )?;
            Ok(serde_json::json!({ "success": true, "path": path.to_string_lossy() }))
        }
        "create_subagent" => {
            let name = payload
                .as_ref()
                .and_then(|p| p.get("name"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_lowercase();
            let desc = payload
                .as_ref()
                .and_then(|p| p.get("description"))
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let prompt = payload
                .as_ref()
                .and_then(|p| p.get("prompt"))
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let model = payload
                .as_ref()
                .and_then(|p| p.get("model"))
                .and_then(|v| v.as_str());
            let thinking = payload
                .as_ref()
                .and_then(|p| p.get("thinking"))
                .and_then(|v| v.as_str());
            let global = match payload
                .as_ref()
                .and_then(|p| p.get("scope"))
                .and_then(|v| v.as_str())
            {
                Some("global") => true,
                Some("workspace") if mgr.workspace_active => false,
                _ => return Err("请选择可用的子代理位置".into()),
            };
            // 权限: `true` = read-only registry, `false` = may write, absent =
            // leave whatever the manifest already said.
            let readonly = payload
                .as_ref()
                .and_then(|p| p.get("readonly"))
                .and_then(|v| v.as_bool());
            if !valid_slug(&name) {
                return Err("子代理名只能是小写字母/数字/-/ _".into());
            }
            if prompt.trim().is_empty() {
                return Err("提示词不能为空".into());
            }
            let paths = crate::kernel::app_paths();
            let path = husk_host::subagents::save_manifest(
                &mgr.workspace_root,
                &paths,
                &name,
                payload
                    .as_ref()
                    .and_then(|p| p.get("source"))
                    .and_then(|v| v.as_str()),
                global,
                desc,
                model,
                thinking,
                readonly,
                prompt,
            )
            .map_err(|e| e.to_string())?;
            Ok(serde_json::json!({ "success": true, "path": path.to_string_lossy() }))
        }
        // Default preferences — the settings popup's backing store. These
        // are the values NEW sessions spawn with; reading/writing them never
        // touches a live session (no gate write, no UiCommand, no
        // SystemMessage in the chat stream).
        "get_default_prefs" => {
            let (permission_mode, thinking_level, agent_mode, compact_at) = mgr.default_prefs();
            let (approval_timeout_secs, question_timeout_secs) = mgr.timeout_prefs();
            let (memory_enabled, memory_distill) = mgr.memory_prefs();
            let (active_provider, active_model) = mgr.default_model();
            let subagent = mgr.subagent_model();
            let lim = husk_host::sandbox_prefs::current();
            Ok(serde_json::json!({
                "permission_mode": permission_mode,
                "thinking_level": thinking_level,
                "agent_mode": agent_mode,
                "default_workspace_mode": mgr.default_workspace_mode(),
                "compact_at": compact_at,
                "approval_timeout_secs": approval_timeout_secs,
                "question_timeout_secs": question_timeout_secs,
                "active_provider": active_provider,
                "active_model": active_model,
                "subagent_provider": subagent.as_ref().map(|(p, _)| p),
                "subagent_model": subagent.as_ref().map(|(_, m)| m),
                "subagent_thinking_level": mgr.subagent_thinking_level.clone(),
                "memory_enabled": memory_enabled,
                "memory_distill": memory_distill,
                "semantic_recall": mgr.semantic_recall_pref(),
                "blueprint_enabled": mgr.blueprint_pref(),
                "desktop_notifications": husk_host::prefs::load_default_preferences()
                    .desktop_notifications,
                "notification_sound": husk_host::prefs::load_default_preferences()
                    .notification_sound,
                "sandbox_enabled": lim.enabled(),
                "sandbox_network": lim.network_label(),
                "sandbox_max_memory_mb": lim.max_memory_mb,
                "sandbox_max_processes": lim.max_processes,
                "sandbox_allowed_domains": lim.allowed_domains,
                "sandbox_denied_domains": lim.denied_domains,
            }))
        }
        "set_default_prefs" => {
            let p = payload.ok_or("set_default_prefs needs payload")?;
            let permission_mode = p
                .get("permission_mode")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            let thinking_level = p
                .get("thinking_level")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            let agent_mode = p
                .get("agent_mode")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            let compact_at = p
                .get("compact_at")
                .and_then(|v| v.as_f64())
                .map(|f| f as f32);
            // Waiting bounds — seconds, `0` = never. Absent leaves the stored
            // value alone, so the pane's single-row patch stays a patch.
            let approval_timeout_secs = p.get("approval_timeout_secs").and_then(|v| v.as_u64());
            let question_timeout_secs = p.get("question_timeout_secs").and_then(|v| v.as_u64());
            // Boot-only preference — stored so the NEXT launch opens in the
            // chosen mode; the running workspace is untouched.
            if let Some(v) = p.get("default_workspace_mode").and_then(|v| v.as_str()) {
                mgr.set_default_workspace_mode(v.to_string());
            }
            // Sandbox overrides live in the process-wide slot — apply them
            // BEFORE mgr.set_default_prefs so its persist captures the
            // effective values. Any sandbox key in the payload rewrites all
            // three fields from the merged view (UI sends the whole row).
            let touched_sandbox = p.get("sandbox_enabled").is_some()
                || p.get("sandbox_network").is_some()
                || p.get("sandbox_max_memory_mb").is_some()
                || p.get("sandbox_max_processes").is_some()
                || p.get("sandbox_allowed_domains").is_some()
                || p.get("sandbox_denied_domains").is_some();
            if touched_sandbox {
                let mut lim = husk_host::sandbox_prefs::current();
                if let Some(v) = p.get("sandbox_enabled").and_then(|v| v.as_bool()) {
                    lim.enabled = Some(v);
                }
                if let Some(v) = p.get("sandbox_network").and_then(|v| v.as_str()) {
                    lim.network = husk_host::sandbox_prefs::network_from_label(v);
                }
                if p.get("sandbox_max_memory_mb").is_some() {
                    lim.max_memory_mb = p.get("sandbox_max_memory_mb").and_then(|v| v.as_u64());
                }
                if let Some(v) = p.get("sandbox_allowed_domains").and_then(|v| v.as_array()) {
                    lim.allowed_domains = v
                        .iter()
                        .filter_map(|s| s.as_str().map(String::from))
                        .collect();
                }
                if let Some(v) = p.get("sandbox_denied_domains").and_then(|v| v.as_array()) {
                    lim.denied_domains = v
                        .iter()
                        .filter_map(|s| s.as_str().map(String::from))
                        .collect();
                }
                if p.get("sandbox_max_processes").is_some() {
                    lim.max_processes = p
                        .get("sandbox_max_processes")
                        .and_then(|v| v.as_u64())
                        .map(|v| v as u32);
                }
                husk_host::sandbox_prefs::set(lim);
            }
            mgr.set_default_prefs(
                permission_mode,
                thinking_level,
                agent_mode,
                compact_at,
                approval_timeout_secs,
                question_timeout_secs,
            );
            // Default model — `active_provider`+`active_model` arrive as a
            // pair or not at all ("" on either clears the override). Own
            // setter so the save lands in one `default_preferences` write.
            if p.get("active_provider").is_some() || p.get("active_model").is_some() {
                let ap = p
                    .get("active_provider")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
                    .map(String::from);
                let am = p
                    .get("active_model")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
                    .map(String::from);
                mgr.set_default_model(ap, am);
            }
            // Subagent default model — same pair rule as the default model;
            // the manager pushes it into every live session's child route.
            if p.get("subagent_provider").is_some() || p.get("subagent_model").is_some() {
                let field = |k: &str| p.get(k).and_then(|v| v.as_str()).unwrap_or("").to_string();
                let pair = (field("subagent_provider"), field("subagent_model"));
                mgr.set_subagent_model(Some(pair));
            }
            // Global subagent thinking level — independent of the model pair:
            // a child may keep the parent's model and still think less.
            if p.get("subagent_thinking_level").is_some() {
                let level = p
                    .get("subagent_thinking_level")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                mgr.set_subagent_thinking_level((!level.is_empty()).then_some(level));
            }
            // Memory switches ride the same payload — separate setter so the
            // save lands in one `default_preferences` write.
            let mem_en = p.get("memory_enabled").and_then(|v| v.as_bool());
            let mem_di = p.get("memory_distill").and_then(|v| v.as_bool());
            if mem_en.is_some() || mem_di.is_some() {
                mgr.set_memory_prefs(mem_en, mem_di);
                // Hot-apply to every live actor — stored prefs alone only
                // reach the NEXT spawn; actors swap their store/distiller
                // on the command.
                mgr.broadcast_memory_prefs();
            }
            // Semantic recall is one process-wide switch, not per actor, so it
            // needs no broadcast: the next recall anywhere reads it.
            if let Some(v) = p.get("semantic_recall").and_then(|v| v.as_bool()) {
                mgr.set_semantic_recall(v);
            }
            if let Some(v) = p.get("blueprint_enabled").and_then(|v| v.as_bool()) {
                mgr.set_blueprint_enabled(v);
            }
            // Notification switch — the shell's own preference, so it is read
            // back and rewritten in place instead of routed through the
            // manager, which has no stake in it.
            if let Some(v) = p.get("desktop_notifications").and_then(|v| v.as_bool()) {
                let mut prefs = husk_host::prefs::load_default_preferences();
                prefs.desktop_notifications = v;
                let _ = husk_host::prefs::save_default_preferences(&prefs);
            }
            if let Some(v) = p.get("notification_sound").and_then(|v| v.as_bool()) {
                let mut prefs = husk_host::prefs::load_default_preferences();
                prefs.notification_sound = v;
                let _ = husk_host::prefs::save_default_preferences(&prefs);
            }
            Ok(serde_json::json!({ "success": true }))
        }
        // Memory pane — the three write paths (remember tool, /remember,
        // distill) all land on this store; the pane is its read/delete side.
        "memory_overview" => {
            let (enabled, distill) = mgr.memory_prefs();
            let mut out = serde_json::json!({
                "enabled": enabled,
                "distill": distill,
                "semantic": mgr.semantic_recall_pref(),
                // On but not ready while the model is still loading.
                "semantic_ready": agent_context::memory::semantic::is_ready(),
                // Whether this build carries the encoder at all — a build
                // without it must not draw a switch that can do nothing.
                "semantic_available": agent_context::memory::semantic::available(),
                // The model's name for the row, and whether its weights are
                // already on disk — turning the switch back on must not offer
                // a download the machine does not need.
                "semantic_model": agent_context::memory::semantic::model_name(),
                "semantic_cached": agent_context::memory::semantic::model_cached(),
                "persona": [],
                "facts": [],
                "episodes": 0,
            });
            if let Some(s) = open_memory(&mgr) {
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
            } else {
                // Honest failure — an empty array would masquerade as
                // "nothing remembered" when the store simply couldn't open.
                out["error"] = serde_json::json!("memory.db 打不开（锁定或数据目录不可达）");
            }
            Ok(out)
        }
        // Semantic recall's fetch state, on its own op: the settings dialog
        // polls it twice a second, and `memory_overview` opens the store.
        "semantic_progress" => Ok(
            serde_json::to_value(agent_context::memory::semantic::progress()).unwrap_or_default(),
        ),
        // Retry after a failure and stop a fetch in progress. Both answer with
        // the state they left, so the pane needs no extra round trip.
        "semantic_retry" => {
            agent_context::memory::semantic::retry();
            Ok(
                serde_json::to_value(agent_context::memory::semantic::progress())
                    .unwrap_or_default(),
            )
        }
        "semantic_cancel" => {
            agent_context::memory::semantic::cancel();
            Ok(
                serde_json::to_value(agent_context::memory::semantic::progress())
                    .unwrap_or_default(),
            )
        }
        // 卸载: the weights are the quarter gigabyte, not the switch.
        "semantic_remove" => Ok(serde_json::json!({
            "removed": agent_context::memory::semantic::remove_model(),
        })),
        "memory_explain" | "memory_review" | "memory_correct" => {
            let data = payload.as_ref().ok_or("missing memory request")?;
            let id = data["id"].as_u64().ok_or("missing memory id")?;
            let store = open_memory(&mgr).ok_or("memory store unavailable")?;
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
        "memory_set" => {
            let p = payload.clone().ok_or("memory_set needs payload")?;
            let key = p
                .get("key")
                .and_then(|v| v.as_str())
                .ok_or("memory_set needs key")?;
            let value = p
                .get("value")
                .and_then(|v| v.as_str())
                .ok_or("memory_set needs value")?;
            let s = open_memory(&mgr).ok_or("memory store unavailable")?;
            // Scope is optional on the wire: an older pane writes global.
            let scope = match p.get("scope").and_then(|v| v.as_str()) {
                Some("workspace") => agent_context::memory::PersonaScope::Workspace,
                _ => agent_context::memory::PersonaScope::Global,
            };
            s.set_persona_scoped(scope, key, value)?;
            Ok(serde_json::json!({ "success": true }))
        }
        "memory_forget" => {
            let p = payload.clone().ok_or("memory_forget needs payload")?;
            let key = p
                .get("key")
                .and_then(|v| v.as_str())
                .ok_or("memory_forget needs key")?;
            let s = open_memory(&mgr).ok_or("memory store unavailable")?;
            // Scope is optional on the wire: a pane that names one deletes that
            // row alone — the same label may be a separate entry in the other
            // scope — while an older pane still means it everywhere.
            let removed = match p.get("scope").and_then(|v| v.as_str()) {
                Some("workspace") => {
                    s.remove_persona_scoped(agent_context::memory::PersonaScope::Workspace, key)?
                }
                Some("global") => {
                    s.remove_persona_scoped(agent_context::memory::PersonaScope::Global, key)?
                }
                _ => s.remove_persona(key)?,
            };
            Ok(serde_json::json!({ "success": true, "removed": removed }))
        }
        "memory_remove_fact" => {
            let p = payload.clone().ok_or("memory_remove_fact needs payload")?;
            let fid = p
                .get("id")
                .and_then(|v| v.as_u64())
                .ok_or("memory_remove_fact needs id")?;
            let s = open_memory(&mgr).ok_or("memory store unavailable")?;
            let removed = s.remove_fact(fid)?;
            Ok(serde_json::json!({ "success": true, "removed": removed }))
        }
        "memory_clear" => {
            let p = payload.clone().ok_or("memory_clear needs payload")?;
            let table = p.get("table").and_then(|v| v.as_str()).unwrap_or("all");
            let s = open_memory(&mgr).ok_or("memory store unavailable")?;
            let removed = s.clear(table)?;
            Ok(serde_json::json!({ "success": true, "removed": removed }))
        }
        // Appearance — the settings window's theme/accent/font choices,
        // persisted next to `default_preferences.json`. Both windows read
        // this at boot; a write from the settings window lands on the next
        // main-window load.
        "get_appearance" => {
            let s = husk_host::prefs::load_appearance_settings();
            Ok(serde_json::to_value(&s).map_err(|e| e.to_string())?)
        }
        "set_appearance" => {
            let p = payload.ok_or("set_appearance needs payload")?;
            let cur = husk_host::prefs::load_appearance_settings();
            let s = merge_appearance_settings(&cur, &p)?;
            husk_host::prefs::save_appearance_settings(&s).map_err(|e| e.to_string())?;
            husk_host::prefs::set_reply_display(s.reply_display);
            Ok(serde_json::json!({ "success": true }))
        }
        "open_url" => {
            // Open an external link in the system browser — used by the
            // settings About pane (repo / issues / releases). http(s) only.
            let url = payload
                .and_then(|p| p.get("url").and_then(|v| v.as_str()).map(|s| s.to_string()))
                .ok_or("open_url needs a url")?;
            if !(url.starts_with("https://") || url.starts_with("http://")) {
                return Err("open_url only accepts http(s) urls".into());
            }
            #[cfg(target_os = "macos")]
            let _ = std::process::Command::new("open").arg(&url).spawn();
            #[cfg(target_os = "linux")]
            let _ = std::process::Command::new("xdg-open").arg(&url).spawn();
            #[cfg(target_os = "windows")]
            let _ = std::process::Command::new("cmd")
                .args(["/C", "start", "", &url])
                .spawn();
            Ok(serde_json::json!({ "success": true }))
        }
        "open_config" => {
            let paths = crate::kernel::app_paths();
            let path = agent_llm::AppConfig::default_path(&paths.config_dir);
            {
                #[cfg(target_os = "macos")]
                let _ = std::process::Command::new("open").arg(&path).spawn();
                #[cfg(target_os = "linux")]
                let _ = std::process::Command::new("xdg-open").arg(&path).spawn();
                #[cfg(target_os = "windows")]
                let _ = std::process::Command::new("cmd")
                    .args(["/C", "start", "", &path.to_string_lossy()])
                    .spawn();
                Ok(serde_json::json!({ "path": path.to_string_lossy() }))
            }
        }
        "get_app_config" => {
            let path = agent_llm::AppConfig::default_path(&crate::kernel::app_paths().config_dir);
            // NORMALIZED view — `AppConfig::load` folds naked provider
            // maps + camelCase aliases into the canonical shape. A file that
            // fails to parse is reported as `load_error` and the editor stays
            // read-only — it must not look empty, or the next save would
            // replace the user's file with a blank document.
            let cfg_dir = crate::kernel::app_paths().config_dir;
            let (cfg, load_error) = match agent_llm::AppConfig::load(&cfg_dir, None) {
                Ok(c) => (c, None),
                Err(e) => (agent_llm::AppConfig::default(), Some(e.to_string())),
            };
            let mut config_val =
                serde_json::to_value(&cfg).unwrap_or_else(|_| serde_json::json!({}));
            mask_config_keys(&mut config_val);
            Ok(serde_json::json!({
                "path": path.to_string_lossy().to_string(),
                "config": config_val,
                "load_error": load_error,
                "permission_mode": mgr.permission_mode,
                "thinking_level": mgr.active_thinking_level,
            }))
        }
        // User-level dev config — `~/.config/husk/settings.toml`. The
        // file sits beside `config.toml` so a broken renderer flag can
        // be reverted by hand even while the GUI is dead.
        "get_dev_config" => {
            let dev = crate::dev_config::DevConfig::load(&crate::kernel::app_paths().config_dir)
                .map_err(|e| format!("load dev config: {e}"))?;
            Ok(serde_json::to_value(&dev).map_err(|e| e.to_string())?)
        }
        "save_dev_config" => {
            let Some(val) = payload else {
                return Err("save_dev_config requires payload".into());
            };
            let dev: crate::dev_config::DevConfig =
                serde_json::from_value(val).map_err(|e| format!("dev config: {e}"))?;
            // Validate enum-ish fields so a typo'd renderer can't silently
            // fall back to the default.
            if let Some(r) = dev.renderer.as_deref() {
                if !matches!(r, "x11" | "wayland") {
                    return Err(format!(
                        "dev.renderer must be \"x11\" or \"wayland\", got {r:?}"
                    ));
                }
            }
            crate::dev_config::DevConfig::save(&crate::kernel::app_paths().config_dir, &dev)
                .map_err(|e| format!("save dev config: {e}"))?;
            Ok(serde_json::json!({ "success": true }))
        }
        "save_app_config" => {
            let cfg_dir = crate::kernel::app_paths().config_dir;
            let path = agent_llm::AppConfig::default_path(&cfg_dir);
            let Some(val) = payload else {
                return Err("save_app_config requires payload".into());
            };
            // Masked keys come back as the mask; restore the stored key first
            // so an untouched provider keeps its secret. Read the file as it is
            // on disk now, not a cached copy.
            let mut val = val;
            let stored = agent_llm::AppConfig::load(&cfg_dir, Some(&path)).unwrap_or_default();
            unmask_config_keys(&mut val, &stored);
            // Normalize BEFORE writing; `save_to` refuses to replace a file
            // that no longer parses and keeps a `.bak` of the previous one.
            let cfg = normalize_config_payload(&val)?;
            agent_llm::AppConfig::save_to(&path, &cfg).map_err(|e| e.to_string())?;
            // Hand the edit to the running session — an actor keeps the provider
            // instance and model parameters it was spawned with, so without this
            // the change only surfaced after a restart.
            let _ = mgr.reload_model_config();
            Ok(serde_json::json!({ "success": true }))
        }
        "get_sandbox_info" => {
            let (backend, loud) = agent_sandbox::detect_backend();
            Ok(serde_json::json!({
                "backend": backend.id(),
                "tier": format!("{:?}", backend.tier()),
                "is_fallback": loud,
            }))
        }
        // `@` mention picker — workspace-relative file list (gitignore-aware,
        // capped) for the composer autocomplete. Returns paths only; the
        // kernel inlines content when the prompt is submitted.
        "list_files" => {
            let q = payload
                .as_ref()
                .and_then(|p| p.get("query"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_lowercase();
            let files = workspace_file_index(&mgr.workspace_root, &q, 400);
            Ok(serde_json::json!(files))
        }
        // `/` + `$` picker — the kernel's `scan_all_skills` (workspace +
        // user-level dirs, Claude-Code/pi-compatible SKILL.md manifests).
        "list_skills" => Ok(serde_json::json!(scan_skills(&mgr.workspace_root))),
        // `/` picker's plugin half — declared `capabilities.commands` from
        // enabled plugins, qualified names included for collisions.
        "plugin_commands" => Ok(serde_json::json!(mgr.plugin_commands())),
        // Read one picked file for the attachment chips. Picked paths may
        // live outside the workspace — the sandbox's rw mounts are the
        // workspace + a per-run tmp dir, so an outside path is invisible
        // to `read`/`bash`. `stage_attachment` copies it into
        // `.husk/attachments/` (inside the rw mount, durable for replay)
        // and the staged path is what reaches the model.
        "read_attachment" => {
            let p = payload
                .as_ref()
                .and_then(|p| p.get("path"))
                .and_then(|v| v.as_str())
                .ok_or("read_attachment needs path")?;
            let source = std::path::PathBuf::from(p);
            let name = source
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| p.to_string());
            let path = stage_attachment(&source, &mgr.workspace_root);
            describe_attachment(&path, name)
        }
        // Clipboard paste — a pasted image/file has no path to hand over
        // (the webview only ever gives us the bytes), so the frontend sends
        // them base64-encoded and we stage them exactly like a picked file.
        // Same chip JSON back, so paste and `+` feed one Attachment list.
        "attach_bytes" => stage_clipboard_payload(payload.as_ref(), &mgr.workspace_root),
        _ => Err(format!("unknown session op: {op}")),
    }
}

/// Flat workspace file index for the `@` picker — wraps
/// `WorkspaceScanner::build_file_index` (shared with the iced shell) and
/// applies the optional lowercase substring query + cap on top.
/// Directories are skipped — the picker completes files, not folders.
fn workspace_file_index(root: &std::path::Path, query: &str, cap: usize) -> Vec<serde_json::Value> {
    let index = agent_context::WorkspaceScanner::build_file_index(root, 0).unwrap_or_default();
    index
        .into_iter()
        .filter(|p| query.is_empty() || p.to_lowercase().contains(query))
        .take(cap)
        .map(|p| {
            serde_json::json!({
                "path": p,
                "name": p.rsplit('/').next().unwrap_or(&p),
            })
        })
        .collect()
}

/// A discovered skill — `agent_skills::scanner::scan_all_skills` does the
/// real scan (`.agents/skills`, `.agent/skills`, `.skills`, `.claude/skills`,
/// `.pi/skills` in the workspace, plus the user-level dirs under `$HOME`).
/// `path` is workspace-relative, or `~/…` for user-level skills.
fn scan_skills(root: &std::path::Path) -> Vec<serde_json::Value> {
    agent_skills::scanner::scan_all_skills(root)
        .into_iter()
        .map(|s| {
            let path = if let Ok(rel) = s.path.strip_prefix(root) {
                rel.to_string_lossy().replace('\\', "/")
            } else if let Some(home) = dirs::home_dir() {
                s.path
                    .strip_prefix(&home)
                    .map(|rel| format!("~/{}", rel.to_string_lossy().replace('\\', "/")))
                    .unwrap_or_else(|_| s.path.to_string_lossy().into_owned())
            } else {
                s.path.to_string_lossy().into_owned()
            };
            serde_json::json!({
                "name": s.name,
                "description": s.description,
                "path": path,
                "global": s.global,
                // Only the two pi roots the app writes are editable; installed
                // packs and other discovered roots are read-only here.
                "writable": skill_is_writable(root, &s.path),
            })
        })
        .collect()
}

/// Stage a user-picked attachment into `<workspace>/.husk/attachments/` —
/// the sandbox's rw mounts are the workspace + a per-run tmp dir, so a
/// path outside the workspace is invisible to `read`/`bash`. The staged
/// copy lands inside the mount AND survives restart (session replay and
/// later turns can still resolve it). In-workspace files pass through
/// unchanged. The dir carries its own `.gitignore` so uploads never
/// pollute `git status`.
fn stage_attachment(
    source: &std::path::Path,
    workspace_root: &std::path::Path,
) -> std::path::PathBuf {
    if source.starts_with(workspace_root) {
        return source.to_path_buf();
    }
    let Ok(bytes) = std::fs::read(source) else {
        return source.to_path_buf();
    };
    let name = source
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "file".into());
    stage_bytes(&bytes, &name, workspace_root)
}

/// Stage raw bytes (a picked file's contents, or a clipboard paste) under
/// `<workspace>/.husk/attachments/` and return the staged path.
///
/// Content-hash name — re-pasting the same image is idempotent, and two
/// different files sharing a filename never collide.
fn stage_bytes(bytes: &[u8], name: &str, workspace_root: &std::path::Path) -> std::path::PathBuf {
    let dir = workspace_root.join(".husk").join("attachments");
    let gitignore = workspace_root.join(".husk").join(".gitignore");
    if std::fs::create_dir_all(&dir).is_ok() && !gitignore.exists() {
        let _ = std::fs::write(&gitignore, "*\n");
    }
    let hash = xxhash_rust::xxh3::xxh3_64(bytes);
    let as_path = std::path::Path::new(name);
    let stem = as_path
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "file".into());
    let ext = as_path
        .extension()
        .map(|e| format!(".{}", e.to_string_lossy()))
        .unwrap_or_default();
    let staged = dir.join(format!("{stem}-{hash:016x}{ext}"));
    if !staged.exists() && std::fs::write(&staged, bytes).is_err() {
        // Unwritable workspace — hand back nothing rather than a path that
        // does not exist (`describe_attachment` then reports the failure).
        return staged;
    }
    staged
}

/// Stage a PNG read from the *system* clipboard (see `paste_clipboard`) and
/// describe it as a chip — the Rust-side twin of the `attach_bytes` op, so a
/// Ctrl+V image and a pasted blob land in the same list.
pub(crate) fn stage_clipboard_image(
    png: &[u8],
    workspace_root: &std::path::Path,
) -> Result<serde_json::Value, String> {
    let path = stage_bytes(png, "clipboard.png", workspace_root);
    describe_attachment(&path, "clipboard.png".into())
}

/// RGBA8 → PNG. Needed because the clipboard hands over raw pixels while every
/// provider (and `ImageRef`) speaks a real image format.
pub(crate) fn encode_png(rgba: &[u8], width: u32, height: u32) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut out, width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder
            .write_header()
            .map_err(|e| format!("png encode: {e}"))?;
        writer
            .write_image_data(rgba)
            .map_err(|e| format!("png encode: {e}"))?;
    }
    Ok(out)
}

/// The chip payload for one staged file — the single shape both
/// `read_attachment` (picked path) and `attach_bytes` (clipboard paste)
/// return, so the frontend keeps one `Attachment` list.
/// `attach_bytes` body — split out of the command match so the wire contract
/// (`name` / `mime` / base64 `data`) stays unit-testable without Tauri state.
fn stage_clipboard_payload(
    payload: Option<&serde_json::Value>,
    workspace_root: &std::path::Path,
) -> Result<serde_json::Value, String> {
    let p = payload.ok_or("attach_bytes needs a payload")?;
    let mut name = p
        .get("name")
        .and_then(|v| v.as_str())
        .unwrap_or("clipboard")
        .to_string();
    // A nameless clipboard blob (WebKit hands over `image/png` with an empty
    // name in some paste paths) must still land with an extension — the image
    // detection downstream is extension-based, and a bare `clipboard` file
    // would be treated as opaque binary instead of an image.
    if std::path::Path::new(&name).extension().is_none() {
        if let Some(ext) = p.get("mime").and_then(|v| v.as_str()).and_then(mime_ext) {
            name = format!("{name}.{ext}");
        }
    }
    let data = p
        .get("data")
        .and_then(|v| v.as_str())
        .ok_or("attach_bytes needs data")?;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(data)
        .map_err(|e| format!("attach_bytes: bad base64: {e}"))?;
    if bytes.is_empty() {
        return Err("attach_bytes: empty payload".into());
    }
    const MAX_PASTE_BYTES: usize = 24 * 1024 * 1024;
    if bytes.len() > MAX_PASTE_BYTES {
        return Err(format!(
            "粘贴内容过大（{} MB，上限 {} MB）",
            bytes.len() / (1024 * 1024),
            MAX_PASTE_BYTES / (1024 * 1024)
        ));
    }
    let path = stage_bytes(&bytes, &name, workspace_root);
    describe_attachment(&path, name)
}

/// Base64 bytes → an `rfd` save dialog → `std::fs::write`. The webview's own
/// `<a download>` never reaches the filesystem (Tauri wires no handler); `data` is
/// the envelope `attach_bytes` takes.
/// Run a blocking `rfd` dialog on the MAIN thread and wait on a channel for
/// the answer. AppKit panels are main-thread-only, and — per the header of
/// `agent_session_inner` — must never run while the kernel mutex is held.
/// Dispatch failure or a closed app both read as "cancelled" (None).
fn dialog_on_main<T: Send + 'static>(
    app: &tauri::AppHandle,
    f: impl FnOnce() -> T + Send + 'static,
) -> Option<T> {
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    app.run_on_main_thread(move || {
        let _ = tx.send(f());
    })
    .ok()?;
    rx.recv().ok()
}

/// Deliver a desktop (OS) notification. The frontend owns WHEN — it alone
/// knows whether the window is in front of the user; this only delivers.
///
/// `attention` asks the window manager to draw attention to the window as
/// well, and is sent only for a hidden one (close-to-tray, minimized), which
/// has no visible surface at all.
fn notify_desktop(
    app: &tauri::AppHandle,
    payload: Option<serde_json::Value>,
) -> Result<serde_json::Value, String> {
    let p = payload.unwrap_or(serde_json::Value::Null);
    let title = p
        .get("title")
        .and_then(|v| v.as_str())
        .ok_or("notify needs a title")?
        .to_string();
    let body = p.get("body").and_then(|v| v.as_str()).map(String::from);
    // Where a click on the toast leads — echoed back verbatim on
    // `NOTIFICATION_CLICK_EVENT`; the frontend owns the navigation.
    let target = p.get("target").filter(|t| t.is_object()).cloned();
    show_notification(app, title, body, target)?;
    if p.get("attention")
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
    {
        if let Some(win) = app.get_webview_window("main") {
            let _ = win.request_user_attention(Some(tauri::UserAttentionType::Informational));
        }
    }
    Ok(serde_json::json!({ "success": true }))
}

/// Emitted when the user clicks a desktop notification; the payload is the
/// `target` the frontend attached when it asked for the toast.
const NOTIFICATION_CLICK_EVENT: &str = "husk://notification-click";
// A notification can launch macOS before the webview has a listener. Keep
// clicks in order until the frontend acknowledges successful navigation.
#[derive(Clone, serde::Serialize)]
struct NotificationClick {
    id: u64,
    target: serde_json::Value,
}
static NEXT_NOTIFICATION_CLICK: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
static NOTIFICATION_CLICKS: std::sync::Mutex<std::collections::VecDeque<NotificationClick>> =
    std::sync::Mutex::new(std::collections::VecDeque::new());

#[cfg(target_os = "macos")]
fn show_notification(
    _app: &tauri::AppHandle,
    title: String,
    body: Option<String>,
    target: Option<serde_json::Value>,
) -> Result<(), String> {
    super::macos_notifications::show(title, body, target)
}

/// Linux/Windows: notify-rust on a plain thread, which
/// then waits for the user. A click on the toast body (or its「打开会话」
/// button) raises the window and hands `target` back to the frontend; the
/// wait ends when the toast is clicked, dismissed or expires.
///
/// Not `tauri-plugin-notification`: its desktop `show()` is fire-and-forget
/// with no click callback, and on Linux it runs notify-rust inside a tokio
/// task — with zbus's `tokio` feature on (ksni/ashpd turn it on) the D-Bus
/// call is a `block_on` on zbus's own runtime, a nested-runtime panic.
#[cfg(not(target_os = "macos"))]
fn show_notification(
    app: &tauri::AppHandle,
    title: String,
    body: Option<String>,
    target: Option<serde_json::Value>,
) -> Result<(), String> {
    let app = app.clone();
    std::thread::Builder::new()
        .name("desktop-notify".into())
        .spawn(move || {
            let mut n = notify_rust::Notification::new();
            n.summary(&title);
            if let Some(body) = &body {
                n.body(body);
            }
            brand_notification(&app, &mut n);
            if target.is_some() {
                // A body click is the platform's default activation; the
                // button is for shells that only offer explicit actions.
                n.action("default", "打开会话");
            }
            let handle = match n.show() {
                Ok(h) => h,
                Err(e) => {
                    eprintln!("[notify] desktop notification failed: {e}");
                    return;
                }
            };
            let Some(target) = target else { return };
            // `wait_for_response`, not `wait_for_action`: the latter reports a
            // Windows body click as `__closed`.
            let waited = handle.wait_for_response(|r: &notify_rust::NotificationResponse| {
                let clicked = match r {
                    notify_rust::NotificationResponse::Default => true,
                    notify_rust::NotificationResponse::Action(a) => a == "default",
                    _ => false,
                };
                if clicked {
                    open_from_notification(&app, target);
                }
            });
            if let Err(e) = waited {
                eprintln!("[notify] waiting for a notification click failed: {e}");
            }
        })
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// Linux: the shell picks the toast's icon by name — the binary's.
#[cfg(target_os = "linux")]
fn brand_notification(_app: &tauri::AppHandle, n: &mut notify_rust::Notification) {
    n.auto_icon();
}

/// Windows: a toast is attributed to an AppUserModelID. The installer
/// registers the bundle identifier as ours; a `target/{debug,release}` run
/// has no registration and keeps notify-rust's default (PowerShell's), which
/// still shows — and still reports clicks to this process.
#[cfg(target_os = "windows")]
fn brand_notification(app: &tauri::AppHandle, n: &mut notify_rust::Notification) {
    let installed = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|d| d.to_path_buf()))
        .is_some_and(|dir| !(dir.ends_with("target/debug") || dir.ends_with("target/release")));
    if installed {
        n.app_id(&app.config().identifier);
    }
}

/// Bring the main window back (close-to-tray hid it, or it is minimized) and
/// tell the frontend which conversation the clicked toast was about.
pub(crate) fn open_from_notification(app: &tauri::AppHandle, target: serde_json::Value) {
    use tauri::Emitter as _;
    let app2 = app.clone();
    let _ = app.run_on_main_thread(move || {
        if let Some(win) = app2.get_webview_window("main") {
            let _ = win.unminimize();
            let _ = win.show();
            let _ = win.set_focus();
        }
        NOTIFICATION_CLICKS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push_back(NotificationClick {
                id: NEXT_NOTIFICATION_CLICK.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
                target: target.clone(),
            });
        let _ = app2.emit(NOTIFICATION_CLICK_EVENT, target);
    });
}

fn workspace_changes_scope(
    root: &std::path::Path,
) -> Result<(std::path::PathBuf, Option<std::path::PathBuf>), String> {
    use agent_context::git::GitError;
    let workspace = root
        .canonicalize()
        .map_err(|error| format!("workspace_changes_failed: {error}"))?;
    let metadata = std::fs::metadata(&workspace)
        .map_err(|error| format!("workspace_changes_failed: {error}"))?;
    if !metadata.is_dir() {
        return Err("workspace_changes_failed: workspace must be a directory".into());
    }
    let prefix = match agent_context::git::worktree_root(&workspace) {
        Ok(worktree) => {
            let worktree = worktree
                .canonicalize()
                .map_err(|error| format!("workspace_changes_failed: {error}"))?;
            let relative = workspace
                .strip_prefix(&worktree)
                .map_err(|_| "workspace_changes_failed: workspace is outside its worktree")?;
            (!relative.as_os_str().is_empty()).then(|| relative.to_path_buf())
        }
        Err(GitError::NotARepo(_)) => None,
        Err(error) => return Err(format!("workspace_changes_failed: {error}")),
    };
    Ok((workspace, prefix))
}

/// Keep absence distinct from a failed scan; this does not change Git IO safety.
fn workspace_changes_response(
    result: Result<Vec<agent_context::git::FileDiff>, agent_context::git::GitError>,
    prefix: Option<&std::path::Path>,
) -> Result<serde_json::Value, String> {
    use agent_context::git::GitError;

    match result {
        Ok(files) => Ok(serde_json::json!({
            "repo": true,
            "files": files
                .into_iter()
                .filter_map(|f| {
                    let path = match prefix {
                        Some(base) => std::path::Path::new(&f.path)
                            .strip_prefix(base)
                            .ok()?
                            .to_string_lossy()
                            .into_owned(),
                        None => f.path,
                    };
                    Some(serde_json::json!({
                        "path": path,
                        "kind": f.kind.as_str(),
                        "adds": f.adds,
                        "dels": f.dels,
                        "diff": f.diff,
                        "binary": f.binary,
                        "truncated": f.truncated,
                    }))
                })
                .collect::<Vec<_>>(),
        })),
        Err(GitError::NotARepo(_)) => Ok(serde_json::json!({ "repo": false, "files": [] })),
        Err(error) => Err(format!("workspace_changes_failed: {error}")),
    }
}

/// Workspace-relative path → absolute, canonicalized and contained —
/// the artifact actions (`open_path` / `reveal_path` / `save_artifact`)
/// accept `path` strings the model wrote as tool args, so absolute paths,
/// `..` escapes and symlink escapes are all refused up front.
fn resolve_workspace_path(root: &std::path::Path, rel: &str) -> Result<std::path::PathBuf, String> {
    let rel = rel.trim();
    if rel.is_empty() {
        return Err("empty path".into());
    }
    let p = std::path::Path::new(rel);
    if p.is_absolute()
        || p.components().any(|c| {
            matches!(
                c,
                std::path::Component::ParentDir
                    | std::path::Component::RootDir
                    | std::path::Component::Prefix(_)
            )
        })
    {
        return Err("path escapes workspace".into());
    }
    let root = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    let canon = root
        .join(p)
        .canonicalize()
        .map_err(|e| format!("{rel}: {e}"))?;
    if !canon.starts_with(&root) {
        return Err("path escapes workspace".into());
    }
    Ok(canon)
}

/// A session title as a file name: path separators and control characters
/// out, length capped, never empty.
fn export_file_stem(title: &str) -> String {
    let stem: String = title
        .chars()
        .map(|c| {
            if c.is_control() || "/\\:*?\"<>|".contains(c) {
                '_'
            } else {
                c
            }
        })
        .take(60)
        .collect();
    let stem = stem.trim().trim_matches('.').to_string();
    if stem.is_empty() {
        "会话记录".into()
    } else {
        stem
    }
}

fn save_download(
    app: &tauri::AppHandle,
    payload: Option<serde_json::Value>,
) -> Result<serde_json::Value, String> {
    let p = payload.ok_or("save_download needs a payload")?;
    let name = p
        .get("name")
        .and_then(|v| v.as_str())
        .filter(|n| !n.trim().is_empty())
        .unwrap_or("download");
    let data = p
        .get("data")
        .and_then(|v| v.as_str())
        .ok_or("save_download needs payload.data")?;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(data)
        .map_err(|e| format!("save_download: bad base64: {e}"))?;
    if bytes.is_empty() {
        return Err("save_download: empty payload".into());
    }
    // The extension comes from the caller; the dialog decides the real path.
    // AppKit panels are main-thread-only → hop over via the channel helper.
    let name = name.to_string();
    let Some(target) = dialog_on_main(app, move || {
        rfd::FileDialog::new()
            .set_title("保存文件")
            .set_file_name(&name)
            .save_file()
    })
    .flatten() else {
        // Cancelled — not an error, nothing written.
        return Ok(serde_json::json!({ "saved": false }));
    };
    std::fs::write(&target, &bytes).map_err(|e| e.to_string())?;
    Ok(serde_json::json!({
        "saved": true,
        "path": target.to_string_lossy(),
        "bytes": bytes.len(),
    }))
}

/// Extension for a clipboard MIME type — only used when the pasted name
/// carries none, so the staged file is still classifiable (image vs text vs
/// binary) and vision providers accept it.
fn mime_ext(mime: &str) -> Option<&'static str> {
    match mime {
        "image/png" => Some("png"),
        "image/jpeg" | "image/jpg" => Some("jpg"),
        "image/gif" => Some("gif"),
        "image/webp" => Some("webp"),
        "image/bmp" => Some("bmp"),
        "image/svg+xml" => Some("svg"),
        "text/plain" => Some("txt"),
        "application/json" => Some("json"),
        _ => None,
    }
}

fn describe_attachment(path: &std::path::Path, name: String) -> Result<serde_json::Value, String> {
    let staged = path.to_string_lossy().to_string();
    if let Some(img) = agent_llm::types::ImageRef::for_path(path.to_path_buf()) {
        return Ok(serde_json::json!({
            "path": staged, "name": name, "kind": "image",
            "data_url": img.data_url(),
        }));
    }
    const MAX_BYTES: usize = 32 * 1024;
    match std::fs::read(path) {
        Ok(bytes) if bytes.contains(&0) => Ok(serde_json::json!({
            "path": staged, "name": name, "kind": "binary",
        })),
        Ok(bytes) => {
            let truncated = bytes.len() > MAX_BYTES;
            let capped = if truncated {
                &bytes[..MAX_BYTES]
            } else {
                &bytes[..]
            };
            Ok(serde_json::json!({
                "path": staged,
                "name": name,
                "kind": "text",
                "content": String::from_utf8_lossy(capped),
                "truncated": truncated,
            }))
        }
        Err(e) => Err(format!("read {}: {e}", path.display())),
    }
}

/// The two skill roots the app writes to (`create_skill`), so anything else
/// the scanner finds is read-only here.
fn skill_is_writable(workspace_root: &std::path::Path, path: &std::path::Path) -> bool {
    let Ok(dir) = path.strip_prefix(path.parent().and_then(|p| p.parent()).unwrap_or(path)) else {
        return false;
    };
    let _ = dir;
    let name_dir = match path.parent() {
        Some(d) => d,
        None => return false,
    };
    let ws = workspace_root.join(".pi/skills");
    let gl = dirs::home_dir().map(|h| h.join(".pi/agent/skills"));
    [Some(ws), gl]
        .into_iter()
        .flatten()
        .any(|base| name_dir.parent() == Some(base.as_path()))
}

/// Everything after the `---` front-matter block, for the edit dialogs.
fn strip_front_matter(text: &str) -> String {
    let trimmed = text.strip_prefix("---").unwrap_or(text);
    match trimmed.find("\n---") {
        Some(i) => trimmed[i + 4..].trim_start().to_string(),
        None => text.trim_start().to_string(),
    }
}

/// Turn a `save_app_config` payload into a config document.
///
/// Accepts the canonical `{providers:{…}}` shape or a naked provider map.
/// A payload that does not deserialize is an error — it must never fall
/// through to an empty document, because the caller writes whatever comes
/// back to disk.
fn normalize_config_payload(val: &serde_json::Value) -> Result<agent_llm::AppConfig, String> {
    let mut cfg = match serde_json::from_value::<agent_llm::AppConfig>(val.clone()) {
        Ok(c) if !c.providers.is_empty() => return validate_config_payload(c),
        Ok(c) => c,
        Err(e) => return Err(format!("config payload: {e}")),
    };
    if let Some(obj) = val.as_object() {
        for (k, v) in obj {
            if matches!(
                k.as_str(),
                "active_provider"
                    | "activeProvider"
                    | "active_model"
                    | "activeModel"
                    | "fallback_chain"
                    | "fallbackChain"
                    | "orch"
                    | "providers"
            ) {
                continue;
            }
            let p = serde_json::from_value::<agent_llm::ProviderConfig>(v.clone())
                .map_err(|e| format!("provider `{k}`: {e}"))?;
            cfg.providers.insert(k.clone(), p);
        }
    }
    if cfg.providers.is_empty() {
        return Err("config has no providers — refusing to write".into());
    }
    validate_config_payload(cfg)
}

fn validate_config_payload(cfg: agent_llm::AppConfig) -> Result<agent_llm::AppConfig, String> {
    if let Some(orch) = &cfg.orch {
        orch.validate(&cfg)?;
    }
    Ok(cfg)
}

/// Read the configured value for the settings reveal action. Env/keyring
/// references must stay references when the editor is saved.
fn configured_provider_api_key<'a>(
    config: &'a agent_llm::AppConfig,
    provider: &str,
) -> Result<&'a str, String> {
    config
        .providers
        .get(provider)
        .map(|p| p.api_key.as_str())
        .ok_or_else(|| "提供商不存在".to_string())
}

/// Placeholder in the masked config view. Submitting it means "keep the stored key".
const KEY_MASK: &str = "\u{2022}\u{2022}\u{2022}\u{2022}";

/// Mask every plaintext `api_key` in an outgoing config view. `env:` and
/// `keyring:` handles are not secrets and pass through so the user can see
/// where the key comes from; anything else is replaced by [`KEY_MASK`].
fn mask_config_keys(config: &mut serde_json::Value) {
    let Some(providers) = config.get_mut("providers").and_then(|p| p.as_object_mut()) else {
        return;
    };
    for provider in providers.values_mut() {
        if let Some(key) = provider.get_mut("api_key") {
            let is_handle = key
                .as_str()
                .map(|k| k.is_empty() || k.starts_with("env:") || k.starts_with("keyring:"))
                .unwrap_or(true);
            if !is_handle {
                *key = serde_json::Value::String(KEY_MASK.into());
            }
        }
    }
}

/// Undo [`mask_config_keys`] on an incoming payload: a provider whose key is
/// the mask keeps the key already stored for that provider id — or, for a
/// renamed provider, under the id named by its one-shot `renamed_from`
/// marker. The marker is stripped here, so it never reaches the file.
fn unmask_config_keys(payload: &mut serde_json::Value, stored: &agent_llm::AppConfig) {
    let Some(providers) = payload.get_mut("providers").and_then(|p| p.as_object_mut()) else {
        return;
    };
    for (id, provider) in providers.iter_mut() {
        let source = provider
            .as_object_mut()
            .and_then(|o| o.remove("renamed_from"))
            .and_then(|v| v.as_str().map(str::to_string))
            .unwrap_or_else(|| id.clone());
        let is_mask = provider
            .get("api_key")
            .and_then(|k| k.as_str())
            .map(|k| k == KEY_MASK)
            .unwrap_or(false);
        if is_mask {
            let kept = stored
                .providers
                .get(&source)
                .map(|p| p.api_key.clone())
                .unwrap_or_default();
            provider["api_key"] = serde_json::Value::String(kept);
        }
    }
}

/// Slug check for user-created ids (skill names, plugin ids, subagent
/// names) — lowercase alnum + `-`/`_` only, so names stay path-safe.
fn valid_slug(s: &str) -> bool {
    !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
}

/// Recursive walk for `recent_artifacts` — `(rel path, file name, mtime
/// secs)` per file, depth-capped so a stray deep tree can't stall the UI.
fn collect_recent_files(
    root: &std::path::Path,
    dir: &std::path::Path,
    depth: usize,
    out: &mut Vec<(String, String, u64)>,
) {
    if depth == 0 {
        return;
    }
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in rd.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        // Hidden entries (`.dashi-ppt-project`) and officecli's own crash
        // dumps are workspace bookkeeping, not produced files.
        if name.starts_with('.') || name.starts_with("hs_err") {
            continue;
        }
        let path = entry.path();
        match entry.file_type() {
            Ok(ft) if ft.is_dir() => {
                collect_recent_files(root, &path, depth - 1, out);
            }
            Ok(ft) if ft.is_file() => {
                let Ok(rel) = path.strip_prefix(root) else {
                    continue;
                };
                let mtime = path
                    .metadata()
                    .ok()
                    .and_then(|m| m.modified().ok())
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|d| d.as_secs())
                    .unwrap_or(0);
                out.push((rel.to_string_lossy().replace('\\', "/"), name, mtime));
            }
            _ => {}
        }
    }
}

/// Manifest for a user-added MCP server. A local stdio child gets a declared
/// `permissions` block (`{}` = no filesystem grant, no network), so it spawns
/// through the process sandbox: without it the child could read `~/.ssh`,
/// the GitHub CLI token and write the home directory. HTTP servers run remotely,
/// so the sandbox does not apply to them and they carry no block.
fn new_mcp_manifest(id: &str, name: &str, entry: serde_json::Value) -> serde_json::Value {
    let mut m = serde_json::json!({
        "id": id,
        "name": name,
        "kind": "mcp",
        "entry": entry,
    });
    if entry.get("url").is_none() {
        m["permissions"] = serde_json::json!({});
    }
    m
}

/// Existing workspace paths may be aliases (symlinks or platform spelling).
/// A missing path fails closed rather than becoming the current directory.
pub(super) fn workspace_paths_match(root: &str, expected: &std::path::Path) -> bool {
    if root.is_empty() {
        return false;
    }
    let requested = std::path::Path::new(root);
    if requested == expected {
        return true;
    }
    match (requested.canonicalize(), expected.canonicalize()) {
        (Ok(requested), Ok(expected)) => requested == expected,
        _ => false,
    }
}

fn merge_appearance_settings(
    current: &husk_host::prefs::AppearanceSettings,
    patch: &serde_json::Value,
) -> Result<husk_host::prefs::AppearanceSettings, String> {
    let value = serde_json::to_value(current).unwrap_or_else(|_| serde_json::json!({}));
    let mut fields = match value {
        serde_json::Value::Object(fields) => fields,
        _ => serde_json::Map::new(),
    };
    if let Some(patch) = patch.as_object() {
        for (key, value) in patch {
            if let Some(current) = fields.get_mut(key) {
                *current = value.clone();
            }
        }
    }
    serde_json::from_value(serde_json::Value::Object(fields)).map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    #[test]
    fn appearance_patch_saves_strip_order_and_hidden_modules() {
        let current = husk_host::prefs::AppearanceSettings {
            theme_mode: "dark".into(),
            currency: "cny".into(),
            ..Default::default()
        };
        let patch = serde_json::json!({
            "status_strip": {
                "items": ["context", "tokens", "git", "retired-module"],
                "hidden": ["git"]
            }
        });
        let merged = super::merge_appearance_settings(&current, &patch).unwrap();
        assert_eq!(merged.theme_mode, "dark");
        assert_eq!(merged.currency, "cny");
        let encoded = serde_json::to_value(&merged).unwrap();
        assert_eq!(encoded["status_strip"], patch["status_strip"]);
        let reloaded: husk_host::prefs::AppearanceSettings =
            serde_json::from_value(encoded).unwrap();
        assert_eq!(reloaded.status_strip, merged.status_strip);
    }

    #[test]
    fn appearance_patch_preserves_layout_and_rejects_invalid_strip_values() {
        let layout = husk_host::prefs::StatusStripSettings {
            items: vec!["tokens".into(), "git".into()],
            hidden: vec!["git".into()],
        };
        let current = husk_host::prefs::AppearanceSettings {
            status_strip: Some(layout.clone()),
            ..Default::default()
        };
        let merged =
            super::merge_appearance_settings(&current, &serde_json::json!({"theme_mode": "dark"}))
                .unwrap();
        assert_eq!(merged.theme_mode, "dark");
        assert_eq!(merged.status_strip, Some(layout));
        assert!(super::merge_appearance_settings(
            &current,
            &serde_json::json!({"status_strip": {"items": 5}}),
        )
        .is_err());
    }

    #[test]
    fn workspace_changes_scope_rejects_missing_or_non_directory_roots() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("missing");
        assert!(workspace_changes_scope(&missing)
            .unwrap_err()
            .starts_with("workspace_changes_failed:"));
        let file = dir.path().join("file");
        std::fs::write(&file, "not a directory").unwrap();
        assert!(workspace_changes_scope(&file)
            .unwrap_err()
            .contains("workspace must be a directory"));

        let repo = dir.path().join("repo");
        std::fs::create_dir_all(repo.join("nested")).unwrap();
        assert!(std::process::Command::new("git")
            .args(["init", "-q"])
            .arg(&repo)
            .status()
            .unwrap()
            .success());
        let (_, prefix) = workspace_changes_scope(&repo.join("nested")).unwrap();
        assert_eq!(prefix.as_deref(), Some(std::path::Path::new("nested")));
    }

    #[test]
    fn workspace_changes_only_not_a_repo_is_a_successful_non_repo() {
        use agent_context::git::GitError;

        let plain =
            workspace_changes_response(Err(GitError::NotARepo("/plain-folder".into())), None)
                .unwrap();
        assert_eq!(plain, serde_json::json!({"repo": false, "files": []}));
        for message in ["status scan failed", "index read: permission denied"] {
            let error = workspace_changes_response(Err(GitError::Op(message.into())), None)
                .expect_err("Git scan/read failures must reject the IPC");
            assert_eq!(
                error,
                format!("workspace_changes_failed: git operation failed: {message}")
            );
        }
        assert_eq!(
            workspace_changes_response(Ok(vec![]), None).unwrap(),
            serde_json::json!({"repo": true, "files": []}),
        );
    }

    #[test]
    fn workspace_changes_success_keeps_legacy_rows_and_workspace_scope() {
        use agent_context::git::{ChangeKind, FileDiff};

        let row = |path: &str| FileDiff {
            path: path.into(),
            kind: ChangeKind::Update,
            adds: 2,
            dels: 1,
            diff: "@@ -1 +1,2 @@\n-old\n+new\n+extra".into(),
            binary: false,
            truncated: false,
        };
        let response = workspace_changes_response(
            Ok(vec![row("crate/src/a.rs"), row("sibling/b.rs")]),
            Some(std::path::Path::new("crate")),
        )
        .unwrap();
        assert_eq!(response["repo"], true);
        assert_eq!(response["files"].as_array().unwrap().len(), 1);
        assert_eq!(
            response["files"][0],
            serde_json::json!({
                "path": "src/a.rs", "kind": "update", "adds": 2, "dels": 1,
                "diff": "@@ -1 +1,2 @@\n-old\n+new\n+extra",
                "binary": false, "truncated": false,
            })
        );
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
    /// The store picks the rows (see `agent-store`'s `tool_results` test); this
    /// layer only names the fields the webview reads.
    #[test]
    fn change_feed_rows_carry_the_fields_the_webview_reads() {
        let rows = change_feed_rows(vec![(
            "fuzzy_patch".into(),
            "{\"path\":\"a.ts\"}".into(),
            "patched a.ts".into(),
        )]);
        assert_eq!(rows[0]["tool"], "fuzzy_patch");
        assert_eq!(rows[0]["args"], "{\"path\":\"a.ts\"}");
        assert_eq!(rows[0]["content"], "patched a.ts");
    }
    /// The subagent sidebar reads failures and a position too: a failed call is
    /// still a child's, and `index` is how it finds the row in its page.
    #[test]
    fn tool_rows_feed_carries_the_fields_the_webview_reads() {
        let rows = tool_rows_feed(vec![agent_store::ToolRow {
            tool: "delegate".into(),
            args: "{\"agent\":\"explore\"}".into(),
            content: "timed out".into(),
            is_error: true,
            index: 42,
        }]);
        assert_eq!(rows[0]["tool"], "delegate");
        assert_eq!(rows[0]["args"], "{\"agent\":\"explore\"}");
        assert_eq!(rows[0]["content"], "timed out");
        assert_eq!(rows[0]["is_error"], true);
        assert_eq!(rows[0]["index"], 42);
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

    #[test]
    fn config_payload_orch_preserves_masked_keys_and_validates_all_targets() {
        let mut value = serde_json::json!({
            "active_provider":"p","active_model":"manual",
            "providers":{"p":{"kind":"openai_completions","base_url":"https://example.invalid","api_key":"fixture","models":["manual","shared"]}},
            "orch":{"strategy":"balanced","dynamic":true,"shared_context":true,"shared_workspace":true,"cache_aware":true,"compression":"relevant","max_iterations":40,
            "auto_validate":true,"recovery":true,"delegation":false,"termination":"on_completion","roles":{}}
        });
        for name in [
            "browse",
            "reasoning",
            "execution",
            "dispatch",
            "perspective",
        ] {
            value["orch"]["roles"][name] = serde_json::json!({"target":{"provider":"p","model":"shared"},"context_window":64000,"max_output_tokens":2048,"tools":"read_only","timeout_seconds":90,"retries":1});
        }
        let original = normalize_config_payload(&value).unwrap();
        mask_config_keys(&mut value);
        assert_eq!(value["providers"]["p"]["api_key"], KEY_MASK);
        value["orch"]["roles"]["execution"]["tools"] = serde_json::json!("session");
        unmask_config_keys(&mut value, &original);
        let loaded = normalize_config_payload(&value).unwrap();
        assert_eq!(loaded.providers["p"].api_key, "fixture");
        assert_eq!(loaded.active_model.as_deref(), Some("manual"));
        let orch = loaded.orch.unwrap();
        assert_eq!(orch.roles.len(), 4);
        let clean = serde_json::to_value(&orch).unwrap();
        assert_eq!(clean.as_object().unwrap().len(), 1);
        assert!(clean["roles"].get("perspective").is_none());
        assert_eq!(clean["roles"]["execution"]["tools"], "session");
        assert_eq!(clean["roles"]["execution"].as_object().unwrap().len(), 2);
        let mut missing = value.clone();
        missing["orch"]["roles"]
            .as_object_mut()
            .unwrap()
            .remove("browse");
        assert!(normalize_config_payload(&missing)
            .unwrap_err()
            .contains("Browse"));
        value["orch"]["roles"]["execution"]["target"]["provider"] = serde_json::json!("gone");
        assert!(normalize_config_payload(&value)
            .unwrap_err()
            .contains("gone"));
    }

    /// A field of the wrong type must surface as an error before a save.
    #[test]
    fn config_payload_type_error_is_reported_not_swallowed() {
        let bad = serde_json::json!({
            "providers": { "a": { "kind": "openai_completions", "base_url": "https://x",
                                  "models": [{ "id": "m", "context_window": 1.5 }] } }
        });
        let err = normalize_config_payload(&bad).expect_err("must not silently default");
        assert!(err.contains("config payload"), "{err}");
    }

    /// The general config view must not carry plaintext keys to the webview.
    /// Handles (`env:` / `keyring:`) are not secrets and stay visible.
    #[test]
    fn config_view_masks_plaintext_keys_only() {
        let mut view = serde_json::json!({
            "providers": {
                "plain": { "api_key": "sk-plaintext-LEAK-ME" },
                "envd": { "api_key": "env:OPENAI_API_KEY" },
                "kr": { "api_key": "keyring:husk/kr" },
                "none": { "api_key": "" }
            }
        });
        mask_config_keys(&mut view);
        let p = &view["providers"];
        assert_eq!(p["plain"]["api_key"], KEY_MASK);
        assert_eq!(p["envd"]["api_key"], "env:OPENAI_API_KEY");
        assert_eq!(p["kr"]["api_key"], "keyring:husk/kr");
        assert_eq!(p["none"]["api_key"], "");
        assert!(!view.to_string().contains("LEAK-ME"));
    }

    /// Saving the view back must not destroy the stored key: the mask means
    /// "unchanged", while a freshly typed key replaces it.
    #[test]
    fn mask_round_trip_keeps_stored_key() {
        let stored: agent_llm::AppConfig = serde_json::from_value(serde_json::json!({
            "providers": {
                "plain": { "kind": "openai_completions", "base_url": "https://x", "api_key": "sk-stored-123" },
                "other": { "kind": "openai_completions", "base_url": "https://y", "api_key": "sk-other-999" }
            }
        }))
        .unwrap();
        let mut payload = serde_json::json!({
            "providers": {
                "plain": { "api_key": KEY_MASK },
                "other": { "api_key": "sk-typed-new" }
            }
        });
        unmask_config_keys(&mut payload, &stored);
        assert_eq!(payload["providers"]["plain"]["api_key"], "sk-stored-123");
        assert_eq!(payload["providers"]["other"]["api_key"], "sk-typed-new");
    }

    /// A renamed provider still sends the mask; its key is stored under the
    /// OLD id, which the one-shot `renamed_from` marker names. The marker
    /// itself must not survive into the payload that gets written.
    #[test]
    fn renamed_provider_keeps_its_stored_key() {
        let stored: agent_llm::AppConfig = serde_json::from_value(serde_json::json!({
            "providers": {
                "deepseek": { "kind": "openai_completions", "base_url": "https://x", "api_key": "sk-renamed-original" }
            }
        }))
        .unwrap();
        let mut payload = serde_json::json!({
            "providers": {
                "DeepSeek": { "api_key": KEY_MASK, "renamed_from": "deepseek" }
            }
        });
        unmask_config_keys(&mut payload, &stored);
        let p = &payload["providers"]["DeepSeek"];
        assert_eq!(p["api_key"], "sk-renamed-original");
        assert!(p.get("renamed_from").is_none());
    }

    #[test]
    fn provider_api_key_reveal_reads_only_the_selected_configured_value() {
        let config: agent_llm::AppConfig = serde_json::from_value(serde_json::json!({
            "providers": {
                "plain": { "kind": "openai_completions", "base_url": "https://example.invalid", "api_key": "test-reveal-value" },
                "envd": { "kind": "openai_completions", "base_url": "https://example.invalid", "api_key": "env:HUSK_TEST_API_KEY" },
                "kr": { "kind": "openai_completions", "base_url": "https://example.invalid", "api_key": "keyring:husk/test" },
                "empty": { "kind": "openai_completions", "base_url": "https://example.invalid", "api_key": "" }
            }
        }))
        .unwrap();
        for (provider, expected) in [
            ("plain", "test-reveal-value"),
            ("envd", "env:HUSK_TEST_API_KEY"),
            ("kr", "keyring:husk/test"),
            ("empty", ""),
        ] {
            assert_eq!(
                configured_provider_api_key(&config, provider).unwrap(),
                expected
            );
        }
        assert!(configured_provider_api_key(&config, "missing").is_err());
        let mut view = serde_json::to_value(&config).unwrap();
        mask_config_keys(&mut view);
        assert_eq!(view["providers"]["plain"]["api_key"], KEY_MASK);
    }

    #[test]
    fn config_payload_naked_provider_map_is_accepted() {
        let naked = serde_json::json!({
            "deepseek": { "kind": "openai_completions", "base_url": "https://x" }
        });
        let cfg = normalize_config_payload(&naked).expect("naked map");
        assert!(cfg.providers.contains_key("deepseek"));
    }

    #[test]
    fn config_payload_without_providers_is_refused() {
        let empty = serde_json::json!({ "active_provider": "x" });
        assert!(normalize_config_payload(&empty).is_err());
    }

    #[test]
    fn stdio_mcp_added_from_ui_is_sandboxed() {
        let m = new_mcp_manifest(
            "fs",
            "fs",
            serde_json::json!({ "command": "npx", "args": ["-y", "server"] }),
        );
        assert_eq!(m["permissions"], serde_json::json!({}));
    }

    /// A remote HTTP server is not spawned locally, so the sandbox has nothing to
    /// wrap and the manifest must not claim one.
    #[test]
    fn http_mcp_carries_no_sandbox_block() {
        let m = new_mcp_manifest(
            "remote",
            "remote",
            serde_json::json!({ "url": "https://mcp.example.com/mcp" }),
        );
        assert!(m.get("permissions").is_none(), "{m}");
    }

    use super::*;

    /// Minimal 1x1 PNG — enough for `ImageRef` (which is extension-based).
    const PNG: &[u8] = &[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0, 0, 0, 0];

    #[test]
    fn staged_bytes_are_idempotent_and_content_addressed() {
        let ws = tempfile::tempdir().unwrap();
        let a = stage_bytes(PNG, "clipboard.png", ws.path());
        let b = stage_bytes(PNG, "clipboard.png", ws.path());
        assert_eq!(a, b, "same bytes + name must reuse one staged file");
        assert!(a.exists());
        assert!(a.starts_with(ws.path().join(".husk/attachments")));

        let other = stage_bytes(b"different", "clipboard.png", ws.path());
        assert_ne!(a, other, "different content must not collide");
        // Uploads never pollute `git status`.
        assert!(ws.path().join(".husk/.gitignore").exists());
    }

    #[test]
    fn describe_classifies_image_text_and_binary() {
        let ws = tempfile::tempdir().unwrap();

        let img = stage_bytes(PNG, "clipboard.png", ws.path());
        let chip = describe_attachment(&img, "clipboard.png".into()).unwrap();
        assert_eq!(chip["kind"], "image");
        assert!(chip["data_url"]
            .as_str()
            .unwrap()
            .starts_with("data:image/png;base64,"));

        let txt = stage_bytes(b"hello\n", "note.md", ws.path());
        let chip = describe_attachment(&txt, "note.md".into()).unwrap();
        assert_eq!(chip["kind"], "text");
        assert_eq!(chip["content"], "hello\n");

        let bin = stage_bytes(b"a\0b", "blob.bin", ws.path());
        let chip = describe_attachment(&bin, "blob.bin".into()).unwrap();
        assert_eq!(chip["kind"], "binary");
    }

    #[test]
    fn nameless_pastes_get_an_extension_from_their_mime() {
        assert_eq!(mime_ext("image/png"), Some("png"));
        assert_eq!(mime_ext("image/jpeg"), Some("jpg"));
        assert_eq!(mime_ext("application/pdf"), None);
    }

    /// Locks the frontend contract: op `attach_bytes` with
    /// `{ name, mime, data }`, and a chip shaped exactly like the picked-file
    /// path so both flows feed one `Attachment` list.
    #[test]
    fn clipboard_payload_round_trips_to_an_image_chip() {
        let ws = tempfile::tempdir().unwrap();
        let payload = serde_json::json!({
            "name": "clipboard",
            "mime": "image/png",
            "data": base64::engine::general_purpose::STANDARD.encode(PNG),
        });
        let chip = stage_clipboard_payload(Some(&payload), ws.path()).unwrap();
        assert_eq!(chip["kind"], "image");
        assert_eq!(chip["name"], "clipboard.png");
        // Staged name is `clipboard-<content-hash>.png`.
        let staged = chip["path"].as_str().unwrap();
        assert!(
            staged.ends_with(".png"),
            "extension from `mime` must reach the file: {staged}"
        );
        assert!(staged.contains("clipboard"), "stem survives: {staged}");
        assert!(chip["data_url"]
            .as_str()
            .unwrap()
            .starts_with("data:image/png;base64,"));
    }

    /// The system-clipboard path hands over raw RGBA; this is the only place
    /// the pixels become an image a provider will accept.
    #[test]
    fn clipboard_pixels_encode_to_a_real_png() {
        let rgba = vec![255u8, 0, 0, 255, 0, 255, 0, 255]; // 2x1: red, green
        let png = encode_png(&rgba, 2, 1).unwrap();
        assert_eq!(&png[..8], &[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]);

        let mut reader = png::Decoder::new(std::io::Cursor::new(&png))
            .read_info()
            .unwrap();
        let mut buf = vec![0; reader.output_buffer_size().unwrap()];
        let info = reader.next_frame(&mut buf).unwrap();
        assert_eq!((info.width, info.height), (2, 1));
        assert_eq!(
            &buf[..4],
            &[255, 0, 0, 255],
            "pixels survive the round trip"
        );

        // …and it lands as an image chip, not opaque binary.
        let ws = tempfile::tempdir().unwrap();
        let chip = stage_clipboard_image(&png, ws.path()).unwrap();
        assert_eq!(chip["kind"], "image");
        assert!(chip["data_url"]
            .as_str()
            .unwrap()
            .starts_with("data:image/png;base64,"));
    }

    #[test]
    fn clipboard_payload_rejects_missing_and_corrupt_input() {
        let ws = tempfile::tempdir().unwrap();
        assert!(stage_clipboard_payload(None, ws.path()).is_err());
        let no_data = serde_json::json!({ "name": "x.png" });
        assert!(stage_clipboard_payload(Some(&no_data), ws.path()).is_err());
        let bad_b64 = serde_json::json!({ "name": "x.png", "data": "not base64!!" });
        assert!(stage_clipboard_payload(Some(&bad_b64), ws.path()).is_err());
        let empty = serde_json::json!({ "name": "x.png", "data": "" });
        assert!(stage_clipboard_payload(Some(&empty), ws.path()).is_err());
    }
}

/// Reconnect the selected server and return its newly published router status.
#[tauri::command]
pub async fn mcp_probe(
    state: State<'_, KernelState>,
    id: String,
    source: String,
) -> Result<serde_json::Value, String> {
    let runtime = state
        .0
        .lock()
        .map_err(|e| e.to_string())?
        .plugin_reload_parts()
        .ok_or("请先打开工作区")?;
    tauri::async_runtime::spawn_blocking(move || runtime.reconnect(&id, &source))
        .await
        .map_err(|e| e.to_string())?
}
