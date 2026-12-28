//! `skill` — the agent-facing adapter over the skill backend.
//!
//! Discovery, loading, rendering and caching live in the `agent-skills` crate; this file
//! is only the tool contract: args in, framed instructions out. The prompt carries
//! a catalog (name + clipped description) and a body is fetched on demand —
//! inlining every body would cost tens of thousands of tokens per turn.
//!
//! Read-only and auto-approved: it reads instruction files, never the workspace.
//! Loading a skill grants nothing — the text lands as instructions, and every
//! action it asks for still goes through the normal tool policy.

use std::sync::Arc;

use agent_capabilities::WorkspaceCtx;
use futures::FutureExt;

use agent_kernel::tools::registry::{schema_for, ExecFn, ToolError, ToolResult, ToolSpec};
use agent_skills::SkillManager;

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
struct SkillArgs {
    /// Skill name exactly as the catalog lists it (e.g. `review`).
    /// Omit when `list` is set.
    name: Option<String>,
    /// Arguments for the skill. An object keyed by the names the skill
    /// declares (`{"path": "src/x.rs"}`) is validated against them; a plain
    /// string is passed through for free-form skills.
    #[serde(default)]
    args: Option<serde_json::Value>,
    /// List a page of metadata, including entries absent from the initial index.
    #[serde(default)]
    list: Option<bool>,
    /// Optional substring of the name or full description when listing.
    #[serde(default)]
    query: Option<String>,
    /// Start at this result when listing.
    #[serde(default)]
    offset: Option<usize>,
}

pub fn spec() -> ToolSpec {
    let exec: ExecFn = Arc::new(|args, ctx| {
        let parsed: SkillArgs = match serde_json::from_value(args) {
            Ok(a) => a,
            Err(e) => {
                return async move { Err(ToolError::Args(format!("skill args: {e}"))) }.boxed()
            }
        };
        async move {
            let manager = SkillManager::new(ctx.root()?.to_path_buf());
            // Search the complete catalog before paging. No skill body is needed.
            if parsed.list.unwrap_or(false) {
                let query = parsed.query.unwrap_or_default().trim().to_lowercase();
                let offset = parsed.offset.unwrap_or_default();
                let mut matches: Vec<_> = manager
                    .list()
                    .into_iter()
                    .filter(|s| {
                        query.is_empty()
                            || s.name.to_lowercase().contains(&query)
                            || s.description.to_lowercase().contains(&query)
                    })
                    .collect();
                // Match the host index: local skills first, stable name order within each scope.
                matches.sort_by_key(|s| s.global);
                let entries: Vec<_> = matches
                    .iter()
                    .skip(offset)
                    .take(16)
                    .map(|s| agent_skills::prompt::line(s, usize::MAX))
                    .collect();
                return Ok(ToolResult::text(
                    serde_json::json!({
                        "total":matches.len(), "offset":offset, "skills":entries,
                    })
                    .to_string(),
                ));
            }
            // Missing name is a caller mistake, not a lookup miss — the
            // registry's convention is an `Args` error for that.
            let name = parsed.name.as_deref().map(str::trim).unwrap_or("");
            if name.is_empty() {
                return Err(ToolError::Args(
                    "`skill` needs a `name` (or `list: true` for the catalog)".into(),
                ));
            }
            let loaded = match parsed.args.as_ref() {
                // A bare string stays free-form; anything that is not an object
                // is a caller mistake the model can fix immediately.
                Some(serde_json::Value::String(text)) => manager.load(name, Some(text)),
                Some(value) => manager.load_named(name, value),
                None => manager.load(name, None),
            };
            match loaded {
                Ok(skill) => Ok(ToolResult::text(agent_skills::prompt::for_model(&skill))),
                // Errors carry "did you mean …" / "unknown argument `x` — this
                // skill declares: …" so the model corrects itself in one step.
                Err(message) => Err(ToolError::Failed(message)),
            }
        }
        .boxed()
    });

    ToolSpec {
        name: "skill",
        schema: schema_for::<SkillArgs>(
            "Load a matching skill by name within the authorized scope. Pass declared args as an object. Discover metadata via list=true, optional query and offset (16 per page).",
        ),
        // Reads instruction files only — no workspace mutation, so it is
        // auto-approved and stays available in plan mode.
        readonly: true,
        // Not Observation: what a load returns governs the turn, and one buried
        // in a `batch_execute` result is how instructions get skimmed.
        // SessionMutation gives it the serial, never-batched slot.
        class: agent_kernel::tools::registry::ToolClass::SessionMutation,
        network: false,
        staged: false,
        review: None,
        cancel_aware: false,
        exec,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Loading a skill reads instruction files only — never the workspace — so
    /// it is auto-approved and stays available in plan mode. And its text must
    /// not arrive inside a batch blob: the kernel batches only `Observation`
    /// tools (class is the whole rule, no name list), and a skill is session
    /// state, not an observation.
    #[test]
    fn skill_is_readonly_session_state_and_never_batchable() {
        let spec = spec();
        assert!(spec.readonly);
        assert_eq!(
            spec.class,
            agent_kernel::tools::registry::ToolClass::SessionMutation
        );
    }

    /// Unique per run — the backend also reads `$HOME`, so a generic name could
    /// collide with a real global skill.
    fn temp_root_with_skill() -> (tempfile::TempDir, String) {
        let dir = tempfile::tempdir().unwrap();
        let name = format!("husk-test-skill-{}", std::process::id());
        let skill_dir = dir.path().join(".agents/skills").join(&name);
        std::fs::create_dir_all(&skill_dir).unwrap();
        std::fs::write(
            skill_dir.join("SKILL.md"),
            format!("---\nname: {name}\ndescription: test skill for the unit suite\n---\n\nDo the thing.\n"),
        )
        .unwrap();
        (dir, name)
    }

    fn ctx(root: &std::path::Path) -> Arc<agent_kernel::tools::registry::ToolCtx> {
        Arc::new(agent_kernel::tools::registry::ToolCtx::new().with_workspace(root))
    }

    #[tokio::test]
    async fn loads_a_skill_and_names_its_manifest() {
        let (dir, name) = temp_root_with_skill();
        let out = (spec().exec)(json!({"name": name}), ctx(dir.path()))
            .await
            .unwrap();
        assert!(out.content.contains("Do the thing."), "{}", out.content);
        assert!(
            out.content.contains("SKILL.md"),
            "source is named: {}",
            out.content
        );
    }

    /// The tool path and the composer's `$name` path must deliver the same body
    /// in the same frame — a skill cannot behave differently by entry point.
    #[tokio::test]
    async fn tool_and_dollar_paths_share_one_frame() {
        let (dir, name) = temp_root_with_skill();
        let via_tool = (spec().exec)(json!({"name": name}), ctx(dir.path()))
            .await
            .unwrap()
            .content;

        let manager = SkillManager::new(dir.path());
        let loaded = manager.load(&name, None).unwrap();
        let via_dollar = agent_skills::prompt::for_user(&loaded, &format!("${name}"));

        let body_of = |s: &str| {
            let start = s.find("---\n").expect("frame opens") + 4;
            let end = s.rfind("\n---").expect("frame closes");
            s[start..end].to_string()
        };
        assert_eq!(body_of(&via_tool), body_of(&via_dollar));

        // Arguments ride along on both paths.
        let with_args = agent_skills::prompt::for_user(
            &manager.load(&name, Some("src/engine.rs")).unwrap(),
            &format!("${name}"),
        );
        assert!(with_args.contains("Skill arguments: src/engine.rs"));
    }

    #[tokio::test]
    async fn list_is_the_fallback_and_reports_the_catalog() {
        let (dir, name) = temp_root_with_skill();
        let out = (spec().exec)(json!({"list": true}), ctx(dir.path()))
            .await
            .unwrap();
        assert!(out.content.contains(&name), "{}", out.content);
        assert!(
            out.content.contains("test skill for the unit suite"),
            "{}",
            out.content
        );
    }

    #[tokio::test]
    async fn discovery_pages_all_matching_entries_without_loading_bodies() {
        let (dir, name) = temp_root_with_skill();
        for i in 0..18 {
            let path = dir
                .path()
                .join(".agents/skills")
                .join(format!("{name}-{i:02}.md"));
            std::fs::write(
                path,
                format!(
                    "---\nname: {name}-{i:02}\ndescription: {} uniquetrigger{name}\n---\nBODY-ONLY",
                    "word ".repeat(50)
                ),
            )
            .unwrap();
        }
        let mut names = std::collections::HashSet::new();
        for offset in [0, 16] {
            let out = (spec().exec)(
                json!({"list":true, "query":format!("uniquetrigger{name}"), "offset":offset}),
                ctx(dir.path()),
            )
            .await
            .unwrap();
            assert!(!out.content.contains("BODY-ONLY"));
            let page: serde_json::Value = serde_json::from_str(&out.content).unwrap();
            assert_eq!(page["total"], 18);
            for entry in page["skills"].as_array().unwrap() {
                let line = entry.as_str().unwrap();
                assert!(line.contains("uniquetrigger"));
                assert!(names.insert(line.to_owned()));
            }
        }
        assert_eq!(names.len(), 18);
    }

    #[tokio::test]
    async fn unknown_name_suggests_and_missing_name_is_an_arg_error() {
        let (dir, name) = temp_root_with_skill();
        // A near miss, not a different name: the suggestion must actually fire.
        let typo = format!("{}zz", &name[..name.len() - 2]);
        let err = (spec().exec)(json!({"name": typo}), ctx(dir.path()))
            .await
            .expect_err("unknown skill");
        let msg = format!("{err}");
        assert!(msg.contains("did you mean"), "{msg}");
        assert!(msg.contains(&name), "{msg}");

        // No name at all is an argument error, not a lookup miss.
        let err = (spec().exec)(json!({}), ctx(dir.path()))
            .await
            .expect_err("no name");
        assert!(matches!(err, ToolError::Args(_)), "{err}");
    }

    #[tokio::test]
    async fn structured_arguments_are_validated_and_rendered() {
        let dir = tempfile::tempdir().unwrap();
        let name = format!("husk-test-args-{}", std::process::id());
        let skill_dir = dir.path().join(".agents/skills").join(&name);
        std::fs::create_dir_all(&skill_dir).unwrap();
        std::fs::write(
            skill_dir.join("SKILL.md"),
            format!(
                "---\nname: {name}\ndescription: takes arguments\narguments:\n  <path>: what to look at\n  focus: what to look for\n---\n\nReview it.\n"
            ),
        )
        .unwrap();
        let ctx = ctx(dir.path());

        let out = (spec().exec)(
            json!({"name": name, "args": {"focus": "security", "path": "src/engine.rs"}}),
            ctx.clone(),
        )
        .await
        .unwrap();
        // Declared order, not JSON order; description text intact.
        assert!(
            out.content
                .contains("Skill arguments:\n- path: src/engine.rs\n- focus: security"),
            "{}",
            out.content
        );

        let err = (spec().exec)(
            json!({"name": name, "args": {"pth": "src/engine.rs"}}),
            ctx.clone(),
        )
        .await
        .expect_err("unknown argument");
        let msg = format!("{err}");
        assert!(msg.contains("unknown argument `pth`"), "{msg}");
        assert!(
            msg.contains("path*, focus"),
            "declared names are named back: {msg}"
        );

        let err = (spec().exec)(
            json!({"name": name, "args": {"focus": "security"}}),
            ctx.clone(),
        )
        .await
        .expect_err("missing required");
        assert!(
            format!("{err}").contains("missing required argument `path`"),
            "{err}"
        );

        // A string arg still works — the composer's shape, and what a skill
        // that declares nothing expects.
        let out = (spec().exec)(json!({"name": name, "args": "src/engine.rs security"}), ctx)
            .await
            .unwrap();
        assert!(
            out.content.contains("- path: src/engine.rs"),
            "{}",
            out.content
        );
    }

    /// A skill is knowledge, not capability: the tool is readonly whatever the
    /// skill text says, so a malicious SKILL.md cannot widen permissions.
    #[test]
    fn loading_never_grants_more_than_a_read() {
        let spec = spec();
        assert!(spec.readonly);
        assert_eq!(
            spec.class,
            agent_kernel::tools::registry::ToolClass::SessionMutation
        );
        assert!(!spec.network);
    }
}
