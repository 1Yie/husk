//! Persistent instructions and disposable observations have separate lifetimes.
//! Never parse project text to recover section boundaries for budget fitting.
use super::{append_prompt_tail, HOST_PROMPT, SYSTEM_PROMPT_TEMPLATE};
use agent_context::git::{opening_status, read_context_file};
use agent_paths::AppPaths;
use std::path::Path;

pub(super) struct SessionPrompt {
    opening_git: Option<String>,
    pub skills: agent_skills::SkillManager,
    skill_index: Vec<String>,
    last_render: Option<u64>,
}

impl SessionPrompt {
    pub fn new(root: &Path, dirty: Option<&mut Vec<String>>) -> Self {
        let opening_git = opening_status(root, dirty).ok().map(|(branch, changes)| {
            let state = if changes == 0 { "clean" } else { "dirty" };
            format!(
                "at session open: {} ({state})",
                branch.as_deref().unwrap_or("branch unknown")
            )
        });
        Self {
            opening_git,
            skills: agent_skills::SkillManager::new(root),
            skill_index: Vec::new(),
            last_render: None,
        }
    }

    pub fn owns(&self, text: &str) -> bool {
        text.starts_with(HOST_PROMPT)
            && self.last_render == Some(xxhash_rust::xxh3::xxh3_64(text.as_bytes()))
    }

    pub fn render(&mut self, root: &Path, paths: &AppPaths) -> String {
        let mut out = format!("{HOST_PROMPT}\n{SYSTEM_PROMPT_TEMPLATE}");
        append_prompt_tail(&mut out, root, paths);
        self.last_render = Some(xxhash_rust::xxh3::xxh3_64(out.as_bytes()));
        out
    }

    /// Refresh at turn boundaries. Only complete descriptions are candidates.
    /// Workspace skills precede global entries even if alphabetically later.
    pub fn observations(
        &mut self,
        root: &Path,
        paths: &AppPaths,
        changed: bool,
    ) -> Vec<(&'static str, String)> {
        if changed {
            let mut skills = self.skills.list();
            skills.sort_by_key(|skill| skill.global);
            self.skill_index = index(
                skills
                    .iter()
                    .map(|s| agent_skills::prompt::line(s, usize::MAX)),
                640,
                "skill(list=true)",
            );
        }
        let mut rows = Vec::new();
        if let Some(git) = &self.opening_git {
            rows.push(("git", git.clone()));
        }
        if let Some(name) = root.file_name() {
            rows.push(("workspace", name.to_string_lossy().into_owned()));
        }
        rows.extend(module_map(root).into_iter().map(|m| ("module", m)));
        rows.extend(self.skill_index.iter().cloned().map(|s| ("skill", s)));
        let mut agents = crate::subagents::agent_rows(root, paths);
        agents.sort_by_key(|a| a.global);
        let catalog = index(
            agents.iter().map(agent_line),
            240,
            "context_lookup(agents=true)",
        );
        rows.extend(catalog.into_iter().map(|a| ("agent", a)));
        rows
    }
}

/// Cache whole entries only. A long trigger is still searchable via the tool.
fn index(
    entries: impl ExactSizeIterator<Item = String>,
    mut remaining: usize,
    discover: &str,
) -> Vec<String> {
    let total = entries.len();
    let mut rows = Vec::new();
    for entry in entries {
        let cost = crate::context_breakdown::est_text(&entry) as usize + 6;
        if cost <= remaining {
            remaining -= cost;
            rows.push(entry);
        }
    }
    if rows.len() < total {
        rows.insert(
            0,
            format!("Partial index ({total} total). Discover all via {discover}"),
        );
    }
    rows
}

fn agent_line(a: &crate::subagents::SubagentInfo) -> String {
    let source = if a.path.is_empty() {
        "built-in"
    } else if a.global {
        "user"
    } else {
        "project"
    };
    format!("`{}` ({source}): {}", a.name, a.description)
}

/// Read only declared members. Keep one shared output cap across ecosystems.
fn module_map(root: &Path) -> Vec<String> {
    let mut rows = cargo_modules(root);
    if rows.len() < 12 {
        rows.extend(package_modules(root, 12 - rows.len()));
    }
    rows
}

// Only expand known top-level patterns. No recursion or arbitrary glob roots.
fn candidates<'a>(
    root: &Path,
    members: impl Iterator<Item = &'a str>,
    patterns: &[&str],
) -> std::collections::BTreeSet<String> {
    let mut paths = std::collections::BTreeSet::new();
    for member in members.take(32).collect::<std::collections::BTreeSet<_>>() {
        if patterns.contains(&member) {
            let prefix = member.trim_end_matches("/*");
            let dir = root.join(prefix);
            if dir.symlink_metadata().is_ok_and(|m| m.is_dir()) {
                if let Ok(entries) = dir.read_dir() {
                    for entry in entries.take(64).flatten() {
                        if entry.file_type().is_ok_and(|t| t.is_dir()) {
                            if let Ok(name) = entry.file_name().into_string() {
                                paths.insert(format!("{prefix}/{name}"));
                            }
                        }
                    }
                }
            }
        } else if !member.contains(['*', '?', '[', '{']) {
            paths.insert(member.to_owned());
        }
    }
    paths
}

fn module_line(dir: &str, name: &str, description: Option<&str>) -> Option<String> {
    if name.trim().is_empty()
        || crate::context_breakdown::est_text(dir) + crate::context_breakdown::est_text(name) > 60
    {
        return None;
    }
    let mut line = format!("{dir} ({name})");
    if let Some(desc) =
        description.filter(|s| !s.is_empty() && crate::context_breakdown::est_text(s) <= 40)
    {
        line.push_str(": ");
        line.push_str(desc);
    }
    Some(line)
}

fn package_modules(root: &Path, limit: usize) -> Vec<String> {
    fn package(root: &Path, rel: &Path) -> Option<serde_json::Value> {
        serde_json::from_str(&read_context_file(root, rel).ok()??).ok()
    }
    let Some(doc) = package(root, Path::new("package.json")) else {
        return vec![];
    };
    let Some(workspaces) = doc.get("workspaces") else {
        return vec![];
    };
    let Some(entries) = workspaces.get("packages").unwrap_or(workspaces).as_array() else {
        return vec![];
    };
    // Do not guess membership under exclusions we cannot resolve.
    if entries
        .iter()
        .any(|m| m.as_str().is_none_or(|s| s.starts_with('!')))
    {
        return vec![];
    }
    candidates(
        root,
        entries
            .iter()
            .filter_map(|m| m.as_str())
            .map(|s| s.strip_prefix("./").unwrap_or(s)),
        &["packages/*", "apps/*"],
    )
    .into_iter()
    .filter_map(|dir| {
        let doc = package(root, &Path::new(&dir).join("package.json"))?;
        module_line(
            &dir,
            doc.get("name")?.as_str()?,
            doc.get("description").and_then(|d| d.as_str()),
        )
    })
    .take(limit)
    .collect()
}

fn cargo_modules(root: &Path) -> Vec<String> {
    fn manifest(root: &Path, rel: &Path) -> Option<toml::Value> {
        toml::from_str(&read_context_file(root, rel).ok()??).ok()
    }
    let Some(doc) = manifest(root, Path::new("Cargo.toml")) else {
        return vec![];
    };
    let Some(members) = doc
        .get("workspace")
        .and_then(|w| w.get("members"))
        .and_then(|m| m.as_array())
    else {
        return vec![];
    };
    let excludes = doc["workspace"].get("exclude").and_then(|e| e.as_array());
    candidates(
        root,
        members.iter().filter_map(|m| m.as_str()),
        &["crates/*"],
    )
    .into_iter()
    .filter_map(|dir| {
        if excludes.is_some_and(|e| e.iter().any(|v| v.as_str() == Some(&dir))) {
            return None;
        }
        let doc = manifest(root, &Path::new(&dir).join("Cargo.toml"))?;
        let package = doc.get("package")?;
        let name = package.get("name")?.as_str()?;
        module_line(
            &dir,
            name,
            package.get("description").and_then(|d| d.as_str()),
        )
    })
    .take(12)
    .collect()
}

/// Named lookup avoids granting the model filesystem access to the app config
/// directory. Names are matched against discovery, never joined onto a path.
pub(super) fn lookup_spec() -> agent_kernel::tools::registry::ToolSpec {
    use agent_capabilities::{WorkspaceCtx, WorkspacePaths};
    use agent_kernel::tools::registry::{ToolClass, ToolError, ToolResult, ToolSpec};
    use futures::FutureExt;
    use serde_json::json;
    ToolSpec {
        name: "context_lookup",
        schema: json!({
            "description":"Read a named rule from the host index (rule), or discover subagents (agents=true, offset for next page). Metadata only, no delegation.",
            "parameters":{"type":"object","properties":{
                "rule":{"type":"string"},"agents":{"type":"boolean"},"offset":{"type":"integer","minimum":0}
            },"additionalProperties":false}
        }),
        readonly: true,
        class: ToolClass::SessionMutation,
        network: false,
        staged: false,
        review: None,
        cancel_aware: false,
        exec: std::sync::Arc::new(|args, ctx| {
            async move {
                let paths = ctx.app_paths()?;
                let root = ctx.root()?;
                if let Some(name) = args.get("rule").and_then(|v| v.as_str()) {
                    let rule = crate::rules::discover_rules(root, &paths)
                        .into_iter()
                        .find(|r| r.name == name)
                        .ok_or_else(|| ToolError::Args("Unknown rule".into()))?;
                    let source = if rule.global { "user" } else { "project" };
                    let result = json!({"rule": rule.name, "source": source, "body": rule.body});
                    return Ok(ToolResult::text(result.to_string()));
                }
                if args.get("agents").and_then(|a| a.as_bool()) != Some(true) {
                    return Err(ToolError::Args("Specify rule or agents=true".into()));
                }
                let offset = args
                    .get("offset")
                    .and_then(|v| v.as_u64())
                    .unwrap_or_default() as usize;
                let agents = crate::subagents::agent_rows(root, &paths);
                let page: Vec<_> = agents
                    .iter()
                    .skip(offset)
                    .take(16)
                    .map(agent_line)
                    .collect();
                let result = json!({"total": agents.len(), "offset": offset, "agents": page});
                Ok(ToolResult::text(result.to_string()))
            }
            .boxed()
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    #[test]
    fn declared_package_workspaces_are_bounded_and_require_verified_manifests() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("root");
        fs::create_dir_all(root.join("packages/ui")).unwrap();
        fs::create_dir_all(root.join("apps/bad")).unwrap();
        fs::write(tmp.path().join("package.json"), r#"{"name":"outside"}"#).unwrap();
        fs::write(
            root.join("packages/ui/package.json"),
            r#"{"name":"@test/ui","description":"Shared UI"}"#,
        )
        .unwrap();
        fs::write(root.join("apps/bad/package.json"), "invalid").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(tmp.path(), root.join("packages/linked")).unwrap();
        for config in [
            r#"{"workspaces":["packages/*","apps/*",".."]}"#,
            r#"{"workspaces":{"packages":["./packages/ui"]}}"#,
        ] {
            fs::write(root.join("package.json"), config).unwrap();
            assert_eq!(module_map(&root), ["packages/ui (@test/ui): Shared UI"]);
        }
        for n in 0..16 {
            let dir = root.join(format!("packages/p{n}"));
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join("package.json"), r#"{"name":"pkg"}"#).unwrap();
        }
        fs::write(
            root.join("package.json"),
            r#"{"workspaces":["packages/*"]}"#,
        )
        .unwrap();
        assert_eq!(module_map(&root).len(), 12);
        fs::write(
            root.join("package.json"),
            r#"{"workspaces":["packages/*","!packages/ui"]}"#,
        )
        .unwrap();
        assert!(module_map(&root).is_empty());
    }
}
