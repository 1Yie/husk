//! Workspace metadata, linked roots, Git, and artifact access.
use super::{check_workspace, Mutex, Reply, SessionManager};
use std::path::PathBuf;

pub(in crate::service::shell) fn workspace_query<T>(
    state: &Mutex<SessionManager>,
    read: impl FnOnce(&std::path::Path, bool) -> T,
) -> Result<T, String> {
    let (root, store) = {
        let mgr = state.lock().map_err(|e| e.to_string())?;
        (mgr.workspace_root.clone(), mgr.active_store())
    };
    let result = read(&root, store.is_some());
    let mgr = state.lock().map_err(|e| e.to_string())?;
    match (store, mgr.active_store()) {
        (Some(a), Some(b)) if std::sync::Arc::ptr_eq(&a, &b) => Ok(result),
        (None, None) if mgr.workspace_root == root => Ok(result),
        _ => Err("工作区已切换，请重新查询".into()),
    }
}

pub(in crate::service::shell) fn configure_links(
    state: &Mutex<SessionManager>,
    p: &str,
    links: &serde_json::Value,
) -> Result<(), String> {
    let mgr = state.lock().map_err(|e| e.to_string())?;
    #[derive(serde::Deserialize)]
    struct Draft {
        name: Option<String>,
        before: Vec<husk_host::links::LinkEntry>,
        after: Vec<husk_host::links::LinkEntry>,
    }
    let draft: Draft = serde_json::from_value(links.clone()).map_err(|e| e.to_string())?;
    mgr.links_hub(p)
        .configure(&draft.before, &draft.after, draft.name.as_deref())?;
    Ok(())
}

pub(super) fn setup(state: &Mutex<SessionManager>, path: Option<String>) -> Reply {
    let root = path.ok_or("缺少工作区")?;
    if !std::path::Path::new(&root).is_dir() {
        return Err("主目录不可用".into());
    }
    let hub = state.lock().map_err(|e| e.to_string())?.links_hub(&root);
    let (name, links) = hub.setup()?;
    Ok(serde_json::json!({"path":hub.root(),"name":name,"links":links}))
}

pub(super) fn info(
    state: &Mutex<SessionManager>,
    selected: i64,
    paths: &agent_paths::AppPaths,
) -> Reply {
    let (active, root, active_id, store) = {
        let mgr = state.lock().map_err(|e| e.to_string())?;
        (
            mgr.workspace_active,
            mgr.workspace_root.clone(),
            selected,
            mgr.active_store(),
        )
    };
    let name = if active {
        husk_host::prefs::project_name(
            &root,
            store.as_ref().and_then(|s| s.load_prefs().project_name),
        )
    } else {
        String::new()
    };
    // 「最近打开」is the fallback for an EMPTY sidebar 项目 list — compute
    // off-lock so scanning recents/stores never stalls the kernel mutex.
    let recents = if husk_host::prefs::load_recent_workspaces()
        .iter()
        .all(|w| husk_host::office::is_office_root(&w.path))
    {
        husk_host::prefs::known_workspaces()
    } else {
        Vec::new()
    };
    let is_office = active && husk_host::office::is_office_root(&root);
    Ok(serde_json::json!({
        "root": if active { root.to_string_lossy().to_string() } else { String::new() },
        "active": active_id,
        "name": name,
        "is_office": is_office,
        "office_root": husk_host::office::office_root()
            .map(|p| p.canonicalize().unwrap_or(p).to_string_lossy().to_string())
            .unwrap_or_default(),
        "recents": recents.iter().map(|w| {
            serde_json::json!({ "path": w.path.to_string_lossy(), "name": w.name, "last_opened": w.last_opened })
        }).collect::<Vec<_>>(),
        "storage_warning": husk_store::session_storage_warning(),
        "runtime": {
            "profile": husk_ipc::managed::name(),
            "data_dir": paths.data_dir,
            "version": super::super::BUILD,
            "pid": std::process::id(),
            "transport": if cfg!(windows) { "Named pipe" } else { "Unix socket" },
        },
    }))
}

// The project tree reads every recent project's session index — half a
// second on a long-lived install. Only the snapshot is taken under the
// kernel lock; the event forwarder needs that lock for every state change,
// and holding it through the disk reads delayed every running session's
// events (an approval looked ignored until the backlog drained).
pub(super) fn projects(state: &Mutex<SessionManager>, selected: i64) -> Reply {
    let seed = state
        .lock()
        .map_err(|e| e.to_string())?
        .sidebar_seed_for(selected);
    serde_json::to_value(seed.snapshot().build()).map_err(|e| e.to_string())
}

// Workspace grants are independent of the foreground project and its sessions.
pub(super) fn links(
    state: &Mutex<SessionManager>,
    op: &str,
    path: Option<String>,
    id: Option<i64>,
    payload: Option<serde_json::Value>,
) -> Reply {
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
        match op {
            "link_root" => hub.grant_directory(dir, access)?,
            "unlink_root" => hub.revoke(dir)?,
            "set_link_access" => hub.set_access(dir, access)?,
            _ => unreachable!(),
        }
    }
    Ok(serde_json::json!(hub.listing()?))
}

// 「改动」— the changes panel's workspace-level source: every uncommitted
// file of the active worktree against HEAD (staged, unstaged and
// untracked alike) with its line counts and unified diff. The walk reads
// HEAD blobs and renders a patch per file, so only the root is taken
// under the kernel lock, like `projects` above — the event forwarder
// needs that lock for every state change and must not wait on it.
pub(super) fn changes(state: &Mutex<SessionManager>, path: Option<String>) -> Reply {
    let root = {
        let mgr = state.lock().map_err(|e| e.to_string())?;
        if !mgr.workspace_active {
            return Err("workspace_changes_failed: no active workspace".into());
        }
        if let Some(requested) = path.as_deref() {
            check_workspace(&mgr, requested)?;
        }
        mgr.workspace_root.clone()
    };
    let (workspace, prefix) = workspace_changes_scope(&root)?;
    workspace_changes_response(
        husk_context::git::worktree_changes(&workspace),
        prefix.as_deref(),
    )
}

pub(super) fn list_files(
    state: &Mutex<SessionManager>,
    payload: Option<serde_json::Value>,
) -> Reply {
    workspace_query(state, |root, _| {
        let query = payload
            .as_ref()
            .and_then(|p| p.get("query"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_lowercase();
        serde_json::json!(workspace_file_index(root, &query, 400))
    })
}

pub(super) fn git_info_response(
    root: &std::path::Path,
    active: bool,
) -> Result<serde_json::Value, String> {
    match active.then(|| husk_context::git::git_info(root)) {
        Some(Ok((branch, dirty))) => {
            Ok(serde_json::json!({"repo": true, "branch": branch, "dirty": dirty}))
        }
        None | Some(Err(husk_context::git::GitError::NotARepo(_))) => {
            Ok(serde_json::json!({"repo": false, "branch": null, "dirty": 0}))
        }
        Some(Err(e)) => Err(e.to_string()),
    }
}

/// Flat workspace file index for the `@` picker — wraps
/// `WorkspaceScanner::build_file_index` (shared with the iced shell) and
/// applies the optional lowercase substring query + cap on top.
/// Directories are skipped — the picker completes files, not folders.
fn workspace_file_index(root: &std::path::Path, query: &str, cap: usize) -> Vec<serde_json::Value> {
    let index = husk_context::WorkspaceScanner::build_file_index(root, 0).unwrap_or_default();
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

fn workspace_changes_scope(
    root: &std::path::Path,
) -> Result<(std::path::PathBuf, Option<std::path::PathBuf>), String> {
    use husk_context::git::GitError;
    let workspace = root
        .canonicalize()
        .map_err(|error| format!("workspace_changes_failed: {error}"))?;
    let metadata = std::fs::metadata(&workspace)
        .map_err(|error| format!("workspace_changes_failed: {error}"))?;
    if !metadata.is_dir() {
        return Err("workspace_changes_failed: workspace must be a directory".into());
    }
    let prefix = match husk_context::git::worktree_root(&workspace) {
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
    result: Result<Vec<husk_context::git::FileDiff>, husk_context::git::GitError>,
    prefix: Option<&std::path::Path>,
) -> Result<serde_json::Value, String> {
    use husk_context::git::GitError;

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

fn artifact_roots(
    state: &Mutex<SessionManager>,
    selected: i64,
) -> Result<(PathBuf, Vec<PathBuf>), String> {
    let m = state.lock().map_err(|e| e.to_string())?;
    let linked: Vec<std::path::PathBuf> = m
        .handle_at(&m.workspace_root.to_string_lossy(), selected)
        .map(|h| {
            h.linked_roots
                .snapshot()
                .iter()
                .map(|r| r.path.clone())
                .collect()
        })
        .unwrap_or_default();
    Ok((m.workspace_root.clone(), linked))
}

pub(super) fn artifact_source(
    state: &Mutex<SessionManager>,
    selected: i64,
    payload: Option<serde_json::Value>,
) -> Reply {
    let rel = payload
        .as_ref()
        .and_then(|p| p.get("path"))
        .and_then(|v| v.as_str())
        .ok_or("artifact_source needs payload.path")?;
    let (root, linked) = artifact_roots(state, selected)?;
    let target = resolve_session_path(&root, &linked, rel)?;
    Ok(serde_json::json!(target))
}

// Filter out files renamed or deleted after the tool call, using the same
// containment checks as artifact_source.
pub(super) fn stat_paths(
    state: &Mutex<SessionManager>,
    selected: i64,
    payload: Option<serde_json::Value>,
) -> Reply {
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
    let (root, linked) = artifact_roots(state, selected)?;
    let mut out = serde_json::Map::new();
    for rel in rels {
        let exists = resolve_session_path(&root, &linked, &rel)
            .map(|p| p.is_file())
            .unwrap_or(false);
        out.insert(rel, serde_json::Value::Bool(exists));
    }
    Ok(serde_json::Value::Object(out))
}

/// Workspace-relative path OR absolute path inside a granted linked root →
/// canonicalized and contained. `..` escapes and ungranted paths are refused.
fn resolve_session_path(
    root: &std::path::Path,
    linked: &[std::path::PathBuf],
    raw: &str,
) -> Result<std::path::PathBuf, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("empty path".into());
    }
    let p = std::path::Path::new(trimmed);
    if p.components()
        .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return Err("path escapes workspace".into());
    }
    if p.is_absolute() {
        let canon = p.canonicalize().map_err(|e| format!("{trimmed}: {e}"))?;
        let ws = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
        if canon.starts_with(&ws) {
            return Ok(canon);
        }
        for base in linked {
            let base = base.canonicalize().unwrap_or_else(|_| base.clone());
            if canon.starts_with(&base) {
                return Ok(canon);
            }
        }
        return Err("path escapes workspace".into());
    }
    resolve_workspace_path(root, trimmed)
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

//「工作」empty state — the most recent files produced under the office
// workspace (deliverables + downloaded assets), newest first. Walks the
// office root directly; no kernel lock needed. Hidden entries
// (.dashi-ppt-project) and officecli crash logs are noise, not deliverables.
pub(super) fn recent_artifacts() -> Reply {
    let mut found: Vec<(String, String, u64)> = Vec::new();
    if let Some(root) = husk_host::office::office_root() {
        let mut budget = MAX_RECENT_SCAN_ENTRIES;
        collect_recent_files(&root, &root, 3, &mut budget, &mut found);
    }
    found.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| a.0.cmp(&b.0)));
    found.truncate(100);
    Ok(serde_json::Value::Array(
        found
            .into_iter()
            .map(|(path, name, mtime)| {
                serde_json::json!({ "path": path, "name": name, "mtime": mtime })
            })
            .collect(),
    ))
}

const MAX_RECENT_SCAN_ENTRIES: usize = 5_000;

/// Recursive walk for `recent_artifacts` — `(rel path, file name, mtime
/// secs)` per file, depth- and entry-capped so a stray large directory can't
/// stall the UI.
fn collect_recent_files(
    root: &std::path::Path,
    dir: &std::path::Path,
    depth: usize,
    budget: &mut usize,
    out: &mut Vec<(String, String, u64)>,
) {
    if depth == 0 || *budget == 0 {
        return;
    }
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in rd.flatten() {
        if *budget == 0 {
            break;
        }
        *budget -= 1;
        let name = entry.file_name().to_string_lossy().into_owned();
        // Hidden entries, Office temp lock files (`~$...`), and crash dumps
        // are workspace bookkeeping, not produced deliverables.
        if name.starts_with('.') || name.starts_with("~$") || name.starts_with("hs_err") {
            continue;
        }
        let path = entry.path();
        match entry.file_type() {
            Ok(ft) if ft.is_dir() => {
                collect_recent_files(root, &path, depth - 1, budget, out);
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

#[cfg(test)]
mod tests {
    use super::*;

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
    fn git_info_distinguishes_a_plain_folder_from_a_failed_scan() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("missing");
        assert_eq!(
            super::git_info_response(dir.path(), true).unwrap()["repo"],
            false
        );
        assert_eq!(
            super::git_info_response(&missing, false).unwrap()["dirty"],
            0
        );
        assert!(super::git_info_response(&missing, true).is_err());
    }

    #[test]
    fn workspace_changes_only_not_a_repo_is_a_successful_non_repo() {
        use husk_context::git::GitError;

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
        use husk_context::git::{ChangeKind, FileDiff};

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
    fn resolve_session_path_allows_workspace_and_linked_roots_only() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = tmp.path().join("ws");
        let linked = tmp.path().join("linked");
        let outside = tmp.path().join("outside");
        for d in [&ws, &linked, &outside] {
            std::fs::create_dir_all(d).unwrap();
        }
        std::fs::write(ws.join("a.docx"), "a").unwrap();
        std::fs::write(linked.join("b.pptx"), "b").unwrap();
        std::fs::write(outside.join("c.xlsx"), "c").unwrap();

        assert!(resolve_session_path(&ws, &[linked.clone()], "a.docx").is_ok());
        assert!(resolve_session_path(
            &ws,
            &[linked.clone()],
            linked.join("b.pptx").to_str().unwrap()
        )
        .is_ok());
        assert!(resolve_session_path(
            &ws,
            &[linked.clone()],
            outside.join("c.xlsx").to_str().unwrap()
        )
        .is_err());
        assert!(resolve_session_path(&ws, &[linked], "../outside/c.xlsx").is_err());
    }

    #[test]
    fn collect_recent_files_skips_office_locks_and_respects_budget() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        std::fs::write(root.join("report.docx"), "ok").unwrap();
        std::fs::write(root.join("~$report.docx"), "lock").unwrap();
        std::fs::write(root.join(".hidden"), "h").unwrap();
        std::fs::write(root.join("hs_err_pid1.log"), "crash").unwrap();

        let mut found = Vec::new();
        let mut budget = MAX_RECENT_SCAN_ENTRIES;
        collect_recent_files(root, root, 3, &mut budget, &mut found);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].1, "report.docx");

        // Tight budget caps total entries scanned.
        let dir = tempfile::tempdir().unwrap();
        for i in 0..20 {
            std::fs::write(dir.path().join(format!("f{i}.docx")), "x").unwrap();
        }
        let mut capped = Vec::new();
        let mut small_budget = 5;
        collect_recent_files(dir.path(), dir.path(), 3, &mut small_budget, &mut capped);
        assert!(capped.len() <= 5, "got {}", capped.len());
    }
}
