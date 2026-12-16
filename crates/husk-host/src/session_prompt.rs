//! Assemble host-owned prompts from source fields. Only the template is parsed:
//! placeholders and HTML comments in workspace data are always literal.
use super::{append_prompt_tail, chrono_lite_date, HOST_PROMPT, SYSTEM_PROMPT_TEMPLATE};
use agent_context::{git_snapshot, WorkspaceScanner};
use std::path::Path;

pub(super) struct SessionPrompt {
    tree: String,
    git: String,
    pub skills: agent_skills::SkillManager,
    last_render: Option<u64>,
}

impl SessionPrompt {
    pub fn new(root: &Path) -> Self {
        Self {
            tree: WorkspaceScanner::build_skeleton(root)
                .map(|t| t.to_prompt_block())
                .unwrap_or_else(|e| format!("(workspace scan failed: {e})\n")),
            git: git_snapshot(root)
                .map(|s| s.to_prompt_block())
                .unwrap_or_else(|_| "(not a git repository)\n".to_owned()),
            skills: agent_skills::SkillManager::new(root),
            last_render: None,
        }
    }

    // A hook may replace the system row. Don't discard its changes on refresh.
    pub fn owns(&self, text: &str) -> bool {
        text.starts_with(HOST_PROMPT)
            && self.last_render == Some(xxhash_rust::xxh3::xxh3_64(text.as_bytes()))
    }

    pub fn render(&mut self, root: &Path, paths: &agent_paths::AppPaths, enabled: bool) -> String {
        let mut out = String::from(HOST_PROMPT);
        out.push('\n');
        let mut pieces = SYSTEM_PROMPT_TEMPLATE.split("{{");
        out.push_str(pieces.next().unwrap());
        for piece in pieces {
            let (field, rest) = piece
                .split_once("}}")
                .expect("unclosed host template field");
            match field {
                "DATE" => out.push_str(&chrono_lite_date()),
                "WORKSPACE_ROOT" => out.push_str(&root.to_string_lossy()),
                "WORKSPACE_TREE" => out.push_str(&self.tree),
                "GIT_STATUS" => out.push_str(&self.git),
                "SKILLS_BLOCK" => out.push_str(self.skills.catalog()),
                "SUBAGENTS_BLOCK" => out.push_str(&crate::subagents::catalog(root, paths)),
                "BLUEPRINT_BLOCK" => {
                    out.push_str(&agent_coding::blueprint::prompt_block(root, enabled))
                }
                "MEMORY_BLOCK" => out.push_str("(request-only memory)"),
                _ => panic!("unknown host template field: {field}"),
            }
            out.push_str(rest);
        }
        append_prompt_tail(&mut out, root, paths);
        self.last_render = Some(xxhash_rust::xxh3::xxh3_64(out.as_bytes()));
        out
    }
}
