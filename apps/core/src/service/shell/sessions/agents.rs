//! Editable instructions, skills, subagents, rules and MCP connectors.
use super::{Mutex, Reply, SessionManager};
use agent_skills::SkillMetadata;
use husk_host::skill::{builtin_source, Catalog};
use std::{path::Path, sync::MutexGuard};

pub(super) fn overview(
    mut mgr: MutexGuard<'_, SessionManager>,
    selected: i64,
    paths: &agent_paths::AppPaths,
) -> Reply {
    let info = mgr.model_for_view(selected);
    let root = mgr.workspace_root.clone();
    drop(mgr);
    Ok(serde_json::json!({
        "instructions": husk_host::session::SYSTEM_PROMPT_TEMPLATE,
        "model": serde_json::to_value(&info).map_err(|e| e.to_string())?,
        "skills": scan_skills(&root),
        "plugins": [],
        // The `delegate` TOOL is the driver, not an agent — it's
        // never listed. Rows = built-in agents + `*.md` manifests.
        // One row per name: an override manifest replaces the
        // built-in row it shadows, matching what `delegate` resolves.
        "subagents": husk_host::subagents::agent_rows(
            &root, paths,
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
                    &root, paths, std::path::Path::new(&a.path),
                ),
            }))
            .collect::<Vec<_>>(),
        // Rule files: standing constraints, one row per name (a
        // workspace rule shadows the global one — `discover_rules`
        // already resolved that).
        "rules": husk_host::rules::discover_rules(
            &root, paths,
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

pub(super) fn set_instructions(mgr: &SessionManager, payload: Option<serde_json::Value>) -> Reply {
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
pub(super) fn create_skill(mgr: &SessionManager, payload: Option<serde_json::Value>) -> Reply {
    let name = requested_name(payload.as_ref());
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

fn find_skill(root: &Path, payload: Option<&serde_json::Value>) -> Result<SkillMetadata, String> {
    let name = requested_name(payload);
    Catalog::new(root)
        .list()
        .into_iter()
        .find(|s| s.name.to_lowercase() == name)
        .ok_or_else(|| format!("找不到技能 {name}"))
}

pub(super) fn read_skill(mgr: &SessionManager, payload: Option<serde_json::Value>) -> Reply {
    let root = &mgr.workspace_root;
    skill_detail(root, &find_skill(root, payload.as_ref())?)
}

fn skill_detail(root: &Path, skill: &SkillMetadata) -> Reply {
    let text = match builtin_source(skill) {
        Some(source) => source.to_owned(),
        None => std::fs::read_to_string(&skill.path).map_err(|e| e.to_string())?,
    };
    Ok(serde_json::json!({
        "name": skill.name,
        "description": skill.description,
        "body": strip_front_matter(&text),
        "scope": if skill.global { "global" } else { "workspace" },
        "writable": skill_is_writable(root, skill),
    }))
}

pub(super) fn delete_skill(mgr: &SessionManager, payload: Option<serde_json::Value>) -> Reply {
    let root = &mgr.workspace_root;
    delete_manifest(root, &find_skill(root, payload.as_ref())?)
}

fn delete_manifest(root: &Path, skill: &SkillMetadata) -> Reply {
    if !skill_is_writable(root, skill) {
        return Err("该技能不属于可写目录，不能删除".into());
    }
    let dir = skill.path.parent().ok_or("技能路径异常")?;
    std::fs::remove_dir_all(dir).map_err(|e| e.to_string())?;
    Ok(serde_json::json!({ "success": true }))
}

/// Match the runtime's lookup and precedence, retaining the picker's name order.
pub(super) fn scan_skills(root: &Path) -> Vec<serde_json::Value> {
    let mut skills = Catalog::new(root).list();
    skills.sort_by(|a, b| a.name.cmp(&b.name));
    skills.iter().map(|s| skill_row(root, s)).collect()
}

fn skill_row(root: &Path, skill: &SkillMetadata) -> serde_json::Value {
    let path = if builtin_source(skill).is_some() {
        String::new()
    } else if let Ok(rel) = skill.path.strip_prefix(root) {
        rel.to_string_lossy().replace('\\', "/")
    } else if let Some(home) = dirs::home_dir() {
        skill
            .path
            .strip_prefix(&home)
            .map(|rel| format!("~/{}", rel.to_string_lossy().replace('\\', "/")))
            .unwrap_or_else(|_| skill.path.to_string_lossy().into_owned())
    } else {
        skill.path.to_string_lossy().into_owned()
    };
    serde_json::json!({
        "name": skill.name,
        "description": skill.description,
        "path": path,
        "global": skill.global,
        "writable": skill_is_writable(root, skill),
    })
}

/// Only the two pi roots used by `create_skill` are editable. A local
/// override is its own file. Embedded sources never have a delete target.
fn skill_is_writable(workspace_root: &Path, skill: &SkillMetadata) -> bool {
    if builtin_source(skill).is_some() {
        return false;
    }
    let Some(base) = skill.path.parent().and_then(Path::parent) else {
        return false;
    };
    base == workspace_root.join(".pi/skills")
        || dirs::home_dir().is_some_and(|h| base == h.join(".pi/agent/skills"))
}

/// Everything after the `---` front-matter block, for the edit dialogs.
fn strip_front_matter(text: &str) -> String {
    let trimmed = text.strip_prefix("---").unwrap_or(text);
    match trimmed.find("\n---") {
        Some(i) => trimmed[i + 4..].trim_start().to_string(),
        None => text.trim_start().to_string(),
    }
}

pub(super) fn create_subagent(
    mgr: &SessionManager,
    payload: Option<serde_json::Value>,
    paths: &agent_paths::AppPaths,
) -> Reply {
    let name = requested_name(payload.as_ref());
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
    let path = husk_host::subagents::save_manifest(
        &mgr.workspace_root,
        paths,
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

pub(super) fn read_subagent(
    mgr: &SessionManager,
    payload: Option<serde_json::Value>,
    paths: &agent_paths::AppPaths,
) -> Reply {
    let name = requested_name(payload.as_ref());
    let Some(source) = payload
        .as_ref()
        .and_then(|p| p.get("source"))
        .and_then(|v| v.as_str())
    else {
        if husk_host::subagents::discover_subagents(&mgr.workspace_root, paths)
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
    let path = husk_host::subagents::selected_agent(&mgr.workspace_root, paths, &name, source)
        .map_err(|e| e.to_string())?;
    let text = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
    let (_, desc, body) = husk_host::subagents::split_agent(&text);
    let fm = husk_host::subagents::agent_frontmatter(&text);
    let workspace_dir = husk_host::subagents::workspace_agent_dir(&mgr.workspace_root, paths);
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

pub(super) fn delete_subagent(
    mgr: &SessionManager,
    payload: Option<serde_json::Value>,
    paths: &agent_paths::AppPaths,
) -> Reply {
    let name = requested_name(payload.as_ref());
    let path = husk_host::subagents::selected_agent(
        &mgr.workspace_root,
        paths,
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
pub(super) fn read_rule(
    mgr: &SessionManager,
    payload: Option<serde_json::Value>,
    paths: &agent_paths::AppPaths,
) -> Reply {
    let name = requested_name(payload.as_ref());
    let rule = husk_host::rules::discover_rules(&mgr.workspace_root, paths)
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

pub(super) fn save_rule(
    mgr: &SessionManager,
    payload: Option<serde_json::Value>,
    paths: &agent_paths::AppPaths,
) -> Reply {
    let name = requested_name(payload.as_ref());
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
        paths,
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

pub(super) fn delete_rule(
    mgr: &SessionManager,
    payload: Option<serde_json::Value>,
    paths: &agent_paths::AppPaths,
) -> Reply {
    let name = requested_name(payload.as_ref());
    if !valid_slug(&name) {
        return Err("规则名只能是小写字母/数字/-/ _".into());
    }
    // An explicit scope deletes that file; without one the workspace
    // copy goes first — the one `read_rule` would have shown.
    let path = match payload
        .as_ref()
        .and_then(|p| p.get("scope"))
        .and_then(|v| v.as_str())
    {
        Some("global") => {
            let file = husk_host::rules::rule_file(&mgr.workspace_root, paths, &name, true);
            file.is_file().then_some(file)
        }
        Some("workspace") => husk_host::rules::find_rule_file(&mgr.workspace_root, paths, &name)
            .filter(|path| {
                *path != husk_host::rules::rule_file(&mgr.workspace_root, paths, &name, true)
            }),
        Some(_) => return Err("无效的规则范围".into()),
        None => husk_host::rules::find_rule_file(&mgr.workspace_root, paths, &name),
    }
    .ok_or_else(|| format!("找不到规则 {name}"))?;
    std::fs::remove_file(&path).map_err(|e| e.to_string())?;
    Ok(serde_json::json!({ "success": true }))
}

pub(super) fn add_mcp(
    mgr: MutexGuard<'_, SessionManager>,
    payload: Option<serde_json::Value>,
    paths: &agent_paths::AppPaths,
) -> Reply {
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
        .map(|v| serde_json::from_value::<std::collections::BTreeMap<String, String>>(v.clone()))
        .transpose()
        .map_err(|_| "请求头格式无效")?
        .unwrap_or_default();
    if !valid_slug(&id) {
        return Err("插件 ID 只能是小写字母/数字/-/ _".into());
    }
    // entry shape picks the transport — `{url}` = streamable HTTP,
    // `{command, args}` = spawned stdio child (mcp.rs §Transport).
    let entry = if http {
        let url = http_endpoint(&url)?.to_string();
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
    let root = mgr.workspace_root.clone();
    drop(mgr);
    let mut manifest = new_mcp_manifest(&id, &name, entry);
    if source.is_none() {
        // Recreating an otherwise identical server must not restore
        // a deleted server's approval in an offline workspace.
        manifest["installation"] =
            serde_json::json!(super::super::identity().map_err(|e| e.to_string())?);
    }
    let path = husk_host::plugins::save_connector(&root, paths, source, manifest)?;
    Ok(serde_json::json!({ "success": true, "path": path.to_string_lossy() }))
}

pub(super) fn remove_mcp(
    state: &Mutex<SessionManager>,
    payload: Option<serde_json::Value>,
    paths: &agent_paths::AppPaths,
) -> Reply {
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
    SessionManager::remove_plugin(
        &root,
        &id,
        payload
            .as_ref()
            .and_then(|p| p.get("source"))
            .and_then(|v| v.as_str())
            .ok_or("缺少配置来源，请刷新列表")?,
        paths,
    )?;
    Ok(serde_json::json!({ "success": true }))
}

fn http_endpoint(raw: &str) -> Result<reqwest::Url, String> {
    reqwest::Url::parse(raw)
        .ok()
        .filter(|u| matches!(u.scheme(), "https" | "http") && u.host().is_some())
        .ok_or_else(|| "需要有效的 HTTP(S) 地址".to_owned())
}

fn requested_name(payload: Option<&serde_json::Value>) -> String {
    payload
        .and_then(|p| p.get("name"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_lowercase()
}

/// Slug check for user-created ids (skill names, plugin ids, subagent
/// names) — lowercase alnum + `-`/`_` only, so names stay path-safe.
fn valid_slug(s: &str) -> bool {
    !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_skill_details_use_embedded_sources_and_are_read_only() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        // A user's real global override must never become this test's delete target.
        for name in ["computer-control", "browser-control"] {
            let skill = SkillMetadata {
                name: name.into(),
                path: Default::default(),
                global: true,
                description: String::new(),
                arguments: vec![],
            };
            let row = skill_row(root, &skill);
            assert_eq!(row["path"], "");
            assert_eq!(row["global"], true);
            assert_eq!(row["writable"], false);
            let detail = skill_detail(root, &skill).unwrap();
            let source = builtin_source(&skill).unwrap();
            let body = agent_skills::scanner::parse_manifest(source).body;
            assert!(!body.is_empty());
            assert_eq!(detail["body"].as_str().unwrap().trim(), body);
            assert_eq!(detail["scope"], "global");
            assert_eq!(detail["writable"], false);
            assert!(delete_manifest(root, &skill).is_err());
        }
    }

    #[test]
    fn workspace_skill_override_is_listed_once_and_can_be_removed() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let name = "computer-control";
        let request = serde_json::json!({"name": name});
        let original = find_skill(root, Some(&request)).unwrap();
        let dir = root.join(".pi/skills").join(name);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("SKILL.md");
        std::fs::write(&file, format!("---\nname: {name}\n---\nCustom steps")).unwrap();
        let rows: Vec<_> = scan_skills(root)
            .into_iter()
            .filter(|s| s["name"] == name)
            .collect();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["path"], ".pi/skills/computer-control/SKILL.md");
        assert_eq!(rows[0]["writable"], true);
        let local = find_skill(root, Some(&request)).unwrap();
        assert_eq!(local.path, file);
        let detail = skill_detail(root, &local).unwrap();
        assert_eq!(detail["body"], "Custom steps");
        assert_eq!(detail["scope"], "workspace");
        delete_manifest(root, &local).unwrap();
        assert!(!dir.exists());
        assert_eq!(
            find_skill(root, Some(&request)).unwrap().path,
            original.path
        );
    }

    #[test]
    fn endpoints_require_http_and_a_host() {
        assert!(super::http_endpoint("https://example.org/path?q=a&b=2").is_ok());
        assert!(super::http_endpoint("http://127.0.0.1:8080").is_ok());
        for bad in ["https://", "https://bad host/", "file:///tmp/test"] {
            assert!(super::http_endpoint(bad).is_err());
        }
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
}
