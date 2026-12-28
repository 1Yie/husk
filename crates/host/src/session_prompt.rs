//! Persistent instructions and disposable observations have separate lifetimes.
//! Never parse project text to recover section boundaries for budget fitting.
use super::{append_prompt_tail, HOST_PROMPT, SYSTEM_PROMPT_TEMPLATE};
use agent_paths::AppPaths;
use husk_context::git::{opening_status, read_context_file};
use std::path::Path;

pub(super) struct SessionPrompt {
    opening_git: Option<String>,
    last_render: Option<u64>,
    custom_tail: Option<(usize, u64)>,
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
            last_render: None,
            custom_tail: None,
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

    // Only replace a suffix that we appended ourselves. An edited hook
    // prompt may contain literal examples of every legacy section marker.
    pub fn remember_tail(&mut self, text: &str, start: usize) {
        self.custom_tail = Some((
            text.len() - start,
            xxhash_rust::xxh3::xxh3_64(&text.as_bytes()[start..]),
        ));
    }

    fn detach_tail(&mut self, text: &mut String) -> bool {
        let Some((len, hash)) = self.custom_tail.take() else {
            return false;
        };
        let Some(start) = text.len().checked_sub(len) else {
            return false;
        };
        if !text.is_char_boundary(start)
            || xxhash_rust::xxh3::xxh3_64(&text.as_bytes()[start..]) != hash
        {
            return false;
        }
        text.truncate(start);
        true
    }

    pub fn refresh(
        &mut self,
        content: &mut String,
        root: &Path,
        paths: &AppPaths,
    ) -> Vec<(&'static str, String)> {
        if self.owns(content) {
            *content = self.render(root, paths);
            return self.observations(root, paths);
        }
        let refresh_tail = self.detach_tail(content);
        // Custom and hook-managed prompts opt in to individual marked regions.
        let mut rows = Vec::new();
        if content.contains("<!-- skills -->") {
            let (builtins, installed) = skill_rows(root);
            rows = builtins;
            let catalog = agent_skills::prompt::catalog_lines(
                &installed,
                agent_skills::prompt::CATALOG_LIMIT,
                agent_skills::prompt::DESC_CHARS,
            );
            *content = super::replace_block(content, "skills", &catalog);
        }
        let agents = crate::subagents::catalog(root, paths);
        *content = super::replace_block(content, "subagents", &agents);
        if refresh_tail {
            let start = content.len();
            append_prompt_tail(content, root, paths);
            self.remember_tail(content, start);
        }
        rows
    }

    /// Read the same manifests as the tool each turn. A newest-mtime stamp
    /// misses deletions and edits to older manifests.
    fn observations(&self, root: &Path, paths: &AppPaths) -> Vec<(&'static str, String)> {
        let (mut rows, installed) = skill_rows(root);
        if let Some(git) = &self.opening_git {
            rows.push(("git", git.clone()));
        }
        if let Some(name) = root.file_name() {
            rows.push(("workspace", name.to_string_lossy().into_owned()));
        }
        rows.extend(module_map(root).into_iter().map(|m| ("module", m)));
        let skills = index(
            installed.iter().map(crate::skill::catalog_line),
            640,
            "skill(list=true)",
        );
        rows.extend(skills.into_iter().map(|s| ("skill", s)));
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

/// Keep the required tool with each built-in until the request's actual
/// tool schemas are known. Ordinary manifests also back custom prompt blocks.
fn skill_rows(
    root: &Path,
) -> (
    Vec<(&'static str, String)>,
    Vec<agent_skills::SkillMetadata>,
) {
    let mut installed = crate::skill::Catalog::new(root).list();
    let mut rows = Vec::new();
    installed.retain(|s| {
        if let Some(tool) = crate::skill::builtin_tool(s) {
            rows.push((tool, crate::skill::catalog_line(s)));
            false
        } else {
            true
        }
    });
    (rows, installed)
}

/// Include whole entries only. A long trigger is still searchable via the tool.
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
    // Only match the declared exclusions. Never walk excluded directories
    // or open their manifests, even if they are present in a local checkout.
    let mut excludes = ignore::gitignore::GitignoreBuilder::new(root);
    if let Some(value) = doc["workspace"].get("exclude") {
        let Some(entries) = value.as_array() else {
            return vec![];
        };
        for entry in entries {
            let Some(pattern) = entry.as_str() else {
                return vec![];
            };
            let pattern = pattern.trim_start_matches("./");
            if excludes.add_line(None, &format!("/{pattern}")).is_err() {
                return vec![];
            }
        }
    }
    let Ok(excludes) = excludes.build() else {
        return vec![];
    };
    let included = |dir: &str| {
        !Path::new(dir)
            .ancestors()
            .any(|path| excludes.matched(path, true).is_ignore())
    };
    candidates(
        root,
        members
            .iter()
            .filter_map(|m| m.as_str())
            .take(32)
            .map(|m| m.trim_start_matches("./"))
            .filter(|m| included(m.trim_end_matches("/*"))),
        &["crates/*", "apps/*"],
    )
    .into_iter()
    .filter(|dir| included(dir))
    .filter_map(|dir| {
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
            "description":crate::tool_text::entry("context_lookup").description,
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
    fn cargo_apps_and_crates_skip_excluded_manifests() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        fs::write(
            root.join("Cargo.toml"),
            r#"[workspace]
members = ["./apps/*", "crates/*", "other/explicit"]
exclude = ["./apps/local", "crates/app-*", "other/"]
"#,
        )
        .unwrap();
        for (dir, name) in [
            ("apps/core", "husk-core"),
            ("apps/desktop", "husk-desktop"),
            ("apps/local", "local"),
            ("crates/app-gpui", "ignored"),
            ("crates/host", "husk-host"),
            ("other/explicit", "omitted"),
        ] {
            let dir = root.join(dir);
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join("Cargo.toml"), format!("[package]\nname='{name}'")).unwrap();
        }
        assert_eq!(
            module_map(root),
            [
                "apps/core (husk-core)",
                "apps/desktop (husk-desktop)",
                "crates/host (husk-host)",
            ]
        );
    }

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
