//! `skill` — the agent-facing adapter over the skill backend.
//!
//! The catalog combines installed manifests with embedded Husk procedures.
//! Desktop turns and explicit /browser requests receive bundled instructions directly. Other procedures load on demand.
//!
//! Read-only and auto-approved: it reads instruction files, never the workspace.
//! Loading a skill grants nothing — the text lands as instructions, and every
//! action it asks for still goes through the normal tool policy.

mod catalog;

pub use catalog::{
    browser_instructions, builtin_source, builtin_tool, catalog_line, computer_instructions,
    Catalog,
};

use std::sync::Arc;

use crate::policy::exclusion;
use agent_capabilities::WorkspaceCtx;
use futures::FutureExt;

use agent_kernel::tools::registry::{ExecFn, ToolCtx, ToolError, ToolResult, ToolSpec};
use agent_skills::SkillMetadata;

/// The mode registry can be wider than the tools sent to the current role.
/// Only remember the backing tools for embedded procedures, never the schema.
#[derive(Default)]
pub struct RoutedSkills(std::sync::RwLock<Option<Vec<&'static str>>>);

impl RoutedSkills {
    pub fn select(&self, visible: impl Fn(&str) -> bool) {
        *self.0.write().unwrap() = Some(catalog::builtin_tools().filter(|t| visible(t)).collect());
    }

    pub fn clear(&self) {
        *self.0.write().unwrap() = None;
    }

    /// A route can exclude a procedure. The mode and live device grants still apply.
    pub fn allows(&self, tool: &str) -> bool {
        self.0
            .read()
            .unwrap()
            .as_ref()
            .is_none_or(|tools| tools.contains(&tool))
    }
}

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
struct SkillArgs {
    name: Option<String>,
    #[serde(default)]
    args: Option<serde_json::Value>,
    #[serde(default)]
    list: Option<bool>,
    #[serde(default)]
    query: Option<String>,
    #[serde(default)]
    offset: Option<usize>,
}

fn invoke(
    parsed: SkillArgs,
    ctx: &ToolCtx,
    skills: Vec<SkillMetadata>,
) -> Result<ToolResult, ToolError> {
    let routed = ctx.ext.get::<RoutedSkills>();
    let registry = ctx.active_registry.read().unwrap().clone();
    let skills = skills.into_iter().filter(|s| {
        builtin_tool(s).is_none_or(|tool| {
            routed.as_ref().is_none_or(|r| r.allows(tool))
                && registry.as_ref().is_none_or(|r| r.spec(tool).is_some())
                && exclusion(ctx, tool).is_none()
        })
    });
    // Search the complete catalog before paging. No skill body is needed.
    if parsed.list.unwrap_or(false) {
        let query = parsed.query.unwrap_or_default().trim().to_lowercase();
        let offset = parsed.offset.unwrap_or_default();
        let matches: Vec<_> = skills
            .filter(|s| {
                query.is_empty()
                    || s.name.to_lowercase().contains(&query)
                    || s.description.to_lowercase().contains(&query)
            })
            .collect();
        let entries: Vec<_> = matches
            .iter()
            .skip(offset)
            .take(16)
            .map(catalog_line)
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
    let args = parsed.args.as_ref();
    let mut skill = catalog::load_from(skills, name, args.and_then(serde_json::Value::as_str))
        .map_err(ToolError::Failed)?;
    if let Some(value) = args.filter(|v| !v.is_string()) {
        skill.arguments = Some(
            agent_skills::loader::parse_named_args(value, &skill.declared)
                .map_err(ToolError::Failed)?,
        );
    }
    // The shared renderer uses the path as a provenance label.
    if skill.path.as_os_str().is_empty() {
        skill.path = "Husk built-in".into();
    }
    Ok(ToolResult::text(agent_skills::prompt::for_model(&skill)))
}

pub fn spec() -> ToolSpec {
    let exec: ExecFn = Arc::new(|args, ctx| {
        async move {
            let parsed = serde_json::from_value(args)
                .map_err(|e| ToolError::Args(format!("skill args: {e}")))?;
            invoke(parsed, &ctx, Catalog::new(ctx.root()?).list())
        }
        .boxed()
    });

    ToolSpec {
        name: "skill",
        schema: crate::tool_catalog::schema::<SkillArgs>("skill"),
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

    #[test]
    fn builtins_follow_the_same_live_scope_for_discovery_and_load() {
        use crate::policy::{BrowserAvailable, DesktopAvailable, DeviceScope};
        use std::sync::atomic::{AtomicBool, Ordering};

        // Keep real global installs from shadowing the two embedded skills.
        let run = |ctx: &ToolCtx, args| {
            invoke(
                serde_json::from_value(args).unwrap(),
                ctx,
                catalog::merge(vec![]),
            )
        };
        let check = |ctx: &ToolCtx, computer: bool, browser: bool| {
            let page = run(ctx, json!({"list": true})).unwrap().content;
            for (name, visible) in [("computer-control", computer), ("browser-control", browser)] {
                assert_eq!(page.contains(name), visible, "{page}");
                let result = run(ctx, json!({"name": name, "args": "selected window"}));
                if visible {
                    assert!(page.contains("(built-in)"));
                    let text = result.unwrap().content;
                    assert!(text.contains("(source: Husk built-in)"));
                    assert!(text.contains("Skill arguments: selected window"));
                    assert!(!text.contains("SKILL.md"));
                } else {
                    assert!(matches!(result, Err(ToolError::Failed(_))));
                }
            }
        };
        let mut ctx = ToolCtx::new();
        check(&ctx, false, false);
        let grant = Arc::new(AtomicBool::new(true));
        let live = grant.clone();
        ctx.ext.insert(Arc::new(DesktopAvailable(Box::new(move || {
            live.load(Ordering::Acquire)
        }))));
        check(&ctx, true, false);
        ctx.ext
            .insert(Arc::new(BrowserAvailable(Box::new(|| true))));
        check(&ctx, true, true);
        let routed = Arc::new(RoutedSkills::default());
        ctx.ext.insert(routed.clone());
        routed.select(|_| false);
        check(&ctx, false, false);
        routed.select(|tool| tool == "browser_snapshot");
        check(&ctx, false, true);
        routed.clear();
        check(&ctx, true, true);
        // Plan mode can hold a device grant while omitting its tools.
        let mut restricted = agent_kernel::tools::registry::ToolRegistry::new();
        restricted.register(spec());
        *ctx.active_registry.write().unwrap() = Some(Arc::new(restricted));
        check(&ctx, false, false);
        *ctx.active_registry.write().unwrap() = None;
        ctx.depth = 1;
        check(&ctx, false, false);
        ctx.depth = 0;
        grant.store(false, Ordering::Release);
        check(&ctx, false, true);
        ctx.ext
            .insert(Arc::new(DeviceScope(Box::new(|tool| tool == "computer"))));
        check(&ctx, false, false);
        grant.store(true, Ordering::Release);
        check(&ctx, true, false);
    }

    #[test]
    fn installed_skills_shadow_builtins_without_becoming_device_skills() {
        let (dir, _) = temp_root_with_skill();
        let mut local = agent_skills::scanner::scan_skills(dir.path())
            .pop()
            .unwrap();
        local.name = "Computer-Control".into();
        let mut global = local.clone();
        global.global = true;
        global.name = "computer-control".into();
        for (entries, expected_global) in
            [(vec![global.clone()], true), (vec![global, local], false)]
        {
            let merged = catalog::merge(entries);
            assert_eq!(merged.len(), 2);
            let winner = &merged[0];
            assert_eq!(winner.global, expected_global);
            assert!(builtin_tool(winner).is_none());
            assert!(builtin_source(winner).is_none());
            assert_eq!(builtin_tool(&merged[1]), Some("browser_snapshot"));
            assert!(builtin_source(&merged[1]).unwrap().starts_with("---"));
            let result = invoke(
                serde_json::from_value(json!({"name": winner.name})).unwrap(),
                &ToolCtx::new(),
                merged,
            )
            .unwrap();
            assert!(result.content.contains("Do the thing."));
        }
    }

    #[test]
    fn catalog_rescans_after_a_manifest_is_deleted() {
        let (dir, name) = temp_root_with_skill();
        let catalog = Catalog::new(dir.path());
        let manifest = catalog.load(&name, None).unwrap().path;
        std::fs::remove_file(manifest).unwrap();
        assert!(!catalog.list().iter().any(|s| s.name == name));
        assert!(catalog.load(&name, None).is_err());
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

        let manager = Catalog::new(dir.path());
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
    async fn unknown_name_requires_discovery_and_missing_name_is_an_arg_error() {
        let (dir, name) = temp_root_with_skill();
        let typo = format!("{}zz", &name[..name.len() - 2]);
        let err = (spec().exec)(json!({"name": typo}), ctx(dir.path()))
            .await
            .expect_err("unknown skill");
        let msg = format!("{err}");
        assert!(msg.contains("list=true"), "{msg}");
        assert!(!msg.contains(&name), "{msg}");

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
