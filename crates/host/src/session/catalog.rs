//! Host tool definitions and mode tables. Runtime visibility and execution
//! checks still belong to the engine and CodingPolicy.
use super::prompt;
use crate::tool_text::builtin;
use agent_kernel::engine::Engine;
use agent_kernel::tools::{registry::ToolClass, ToolRegistry};
use std::sync::Arc;

/// The host-added tools every full registry carries on top of the kernel's
/// builtins. The child registry draws from the same list and then excludes
/// capabilities that only the parent may hold.
pub(super) fn host_tools() -> Vec<agent_kernel::tools::registry::ToolSpec> {
    vec![
        agent_kernel::tools::batch::spec_with(batch_profile()),
        // The file tools and the shell are described against each other —
        // observe the workspace with the former, run commands with the latter.
        husk_coding::observe::read(agent_tools_fs::fs_read::spec()),
        agent_tools_fs::fs_patch::spec(),
        agent_tools_fs::apply_patch::spec(),
        husk_coding::observe::list(agent_tools_fs::list_dir::spec()),
        husk_coding::observe::grep(agent_tools_fs::grep::spec()),
        agent_tools_shell::test_runner::spec(),
        shell(true),
        agent_tools_shell::services::spec(),
        agent_tools_shell::bg::spec(),
        agent_tools_web::web_fetch::spec(),
        agent_tools_web::web_fetch::spec_alias(),
        crate::desktop::screenshot_spec(),
        crate::control::guarded(agent_tools_computer::computer::spec()),
        husk_coding::skill::spec(),
        prompt::lookup_spec(),
        agent_tools_serena::spec(),
    ]
}

pub(crate) fn shell(services: bool) -> agent_kernel::tools::registry::ToolSpec {
    let mut spec = husk_coding::observe::bash(agent_tools_shell::bash::spec());
    if !services {
        strip_persistent(&mut spec.schema);
    }
    let execute = spec.exec;
    spec.exec = Arc::new(move |args, ctx| {
        if args["persistent"] == true
            && (!services
                || !ctx
                    .active_registry
                    .read()
                    .unwrap()
                    .as_ref()
                    .is_some_and(|reg| reg.spec("service").is_some())
                || ctx
                    .ext
                    .get::<husk_coding::policy::DelegatedScope>()
                    .is_some_and(|scope| !(scope.0)("service")))
        {
            return Box::pin(async {
                Err(agent_kernel::tools::registry::ToolError::Args(
                    "Persistent services are unavailable in this session".into(),
                ))
            });
        }
        execute(args, ctx)
    });
    spec
}

pub(crate) fn strip_persistent(schema: &mut serde_json::Value) {
    for key in ["parameters", "request_parameters"] {
        if let Some(props) = schema
            .get_mut(key)
            .and_then(|p| p.get_mut("properties"))
            .and_then(|p| p.as_object_mut())
        {
            props.remove("persistent");
        }
    }
}

pub(crate) fn batch_query(name: &str, args: &serde_json::Value) -> bool {
    name == "bash"
        && args.as_object().is_some_and(|obj| {
            obj.keys()
                .all(|k| matches!(k.as_str(), "command" | "timeout_secs" | "persistent"))
        })
        && matches!(
            args.get("persistent"),
            None | Some(serde_json::Value::Null | serde_json::Value::Bool(false))
        )
        && args
            .get("command")
            .and_then(|v| v.as_str())
            .is_some_and(agent_tools_shell::risk::batch_readonly)
}

/// `batch_execute` described with Husk's own observation tools, plus the
/// argument signatures a nameless batch item is recognised by.
fn batch_profile() -> agent_kernel::tools::batch::BatchProfile {
    agent_kernel::tools::batch::BatchProfile {
        description: Some(&crate::tool_text::entry("batch_execute").description),
        example_call: Some(r#"{"tool":"smart_read","args":{"path":"src/lib.rs"}}"#),
        infer: vec![
            (&["url"], "web_fetch"),
            (&["pattern", "regex", "max_hits"], "smart_grep"),
        ],
    }
}

/// Tools only the parent holds. `remember` writes the persona every later
/// parent turn reads; a delegated child works on untrusted content and must
/// not write that, so it is registered here and never in the child base.
fn parent_only_tools() -> Vec<agent_kernel::tools::registry::ToolSpec> {
    vec![
        husk_coding::remember::spec(),
        husk_coding::remember::search_spec(),
        crate::control::guarded(agent_tools_computer::ui::spec()),
    ]
}

/// Build the `office` mode tool registry from a base registry (parent or child):
/// drop pure code-repository tools (`serena`, `smart_test_runner`, `service`),
/// attach `office_*` document tools when `officecli` is available, and always
/// attach asset tools (`image_search`, `web_download`, `view_image`).
pub(super) fn office_registry(base: &ToolRegistry, with_office_cli: bool) -> ToolRegistry {
    let mut reg = base.clone();
    if with_office_cli {
        for spec in agent_tools_office::office::specs() {
            reg.register(builtin(spec));
        }
    }
    for spec in agent_tools_web::assets::specs() {
        reg.register(builtin(spec));
    }
    for_mode(&reg, "office")
}

/// The parent's base registry and the base a delegated child draws from
/// (no `delegate`, `remember`, `computer` or human-interaction tools).
pub fn base_registries() -> (ToolRegistry, ToolRegistry) {
    use agent_kernel::tools::{ask, delegate, link, todo};
    let mut full = ToolRegistry::new();
    for spec in [
        todo::spec(),
        delegate::spec(),
        delegate::answer_child_spec(),
        delegate::wait_child_spec(),
        ask::spec(),
        link::workspace_spec(),
    ]
    .into_iter()
    .chain(host_tools())
    {
        if crate::profile::headless() && matches!(spec.name, "computer" | "screenshot") {
            continue;
        }
        full.register(builtin(spec));
    }
    let mut child = full.filtered(|s| {
        !agent_kernel::tools::delegate::PARENT_ONLY_TOOLS.contains(&s.name)
            && s.name != "computer"
            && s.class != ToolClass::HumanInteraction
    });
    child.register(builtin(delegate::ask_parent_spec()));
    for spec in parent_only_tools() {
        if crate::profile::headless() && spec.name == "ui_snapshot" {
            continue;
        }
        full.register(builtin(spec));
    }
    crate::tool_loading::register(&mut full);
    (full, child)
}

pub(super) fn install_modes(
    engine: &mut Engine,
    registry: &ToolRegistry,
    office_cli_available: bool,
) {
    for (mode, tools, plugins) in [
        ("build", for_mode(registry, "build"), true),
        ("plan", plan_registry(registry), false),
        ("goal", goal_registry(registry), true),
        (
            "office",
            office_registry(registry, office_cli_available),
            true,
        ),
    ] {
        engine.add_mode(agent_kernel::engine::ModeEntry {
            id: mode.into(),
            registry: Arc::new(tools),
            allow_plugins: plugins,
        });
    }
}

// Compile the search index after mode filtering so it cannot advertise a
// different mode's tools. A catalog entry never creates an executable handler.
fn for_mode(base: &ToolRegistry, mode: &str) -> ToolRegistry {
    let mut reg = base
        .filtered(|s| s.name != "tool_search" && crate::tool_text::entry(s.name).available(mode));
    if reg.spec("bash").is_some() && reg.spec("service").is_none() {
        reg.register(builtin(shell(false)));
    }
    if mode != "plan" && crate::tool_text::entry("tool_search").available(mode) {
        crate::tool_loading::register(&mut reg);
    }
    reg
}

fn goal_registry(registry: &ToolRegistry) -> ToolRegistry {
    let mut goal = registry.clone();
    goal.register(builtin(husk_coding::goal::spec_complete()));
    goal.register(builtin(husk_coding::goal::spec_blocked()));
    for_mode(&goal, "goal")
}

fn plan_registry(registry: &ToolRegistry) -> ToolRegistry {
    let mut plan = registry
        .readonly_only()
        .filtered(|s| !s.name.starts_with("browser_") && !husk_device::allowed(false, s.name));
    plan.register(builtin(husk_coding::plan::spec_submit()));
    for_mode(&plan, "plan")
}

/// The kernel stores one immutable pair of child registries per parent. Bind
/// each new child to the parent's current mode. A later switch may narrow an
/// existing child's capabilities, never add to them.
#[derive(Clone, Default)]
pub(super) struct ChildModes(
    Arc<std::sync::OnceLock<std::sync::Weak<crate::live_context::LiveContext>>>,
);

impl ChildModes {
    pub fn bind(&self, live: &Arc<crate::live_context::LiveContext>) {
        self.0
            .set(Arc::downgrade(live))
            .expect("bind child modes once");
    }

    fn state(&self) -> Option<(crate::mode::AgentMode, bool)> {
        self.0.get()?.upgrade().map(|live| live.tool_mode())
    }

    pub fn install(&self, ctx: &mut agent_kernel::tools::ToolCtx) {
        let initial = self.state();
        let live = self.clone();
        ctx.ext
            .insert(Arc::new(husk_coding::policy::DelegatedScope(Box::new(
                move |name| {
                    let permits = |(mode, cli): (crate::mode::AgentMode, bool)| {
                        crate::tool_text::get(name).is_none_or(|text| text.available(mode.as_str()))
                            && (!name.starts_with("office_")
                                || (mode == crate::mode::AgentMode::Office && cli))
                    };
                    initial.is_some_and(permits) && live.state().is_some_and(permits)
                },
            ))));
    }
}

/// Batch items can reach an observation handler without a separate model call.
/// Check the same delegated scope at the handler boundary as at discovery.
pub(super) fn add_child_office_tools(reg: &mut ToolRegistry) {
    for mut spec in agent_tools_office::office::specs::<agent_kernel::tools::ToolCtx>()
        .into_iter()
        .chain(agent_tools_web::assets::specs())
    {
        let exec = spec.exec;
        let name = spec.name;
        spec.exec = Arc::new(move |args, ctx| {
            if !ctx
                .ext
                .get::<husk_coding::policy::DelegatedScope>()
                .is_some_and(|scope| (scope.0)(name))
            {
                return Box::pin(async {
                    Err(agent_kernel::tools::registry::ToolError::Failed(
                        "Office capability unavailable".into(),
                    ))
                });
            }
            exec(args, ctx)
        });
        reg.register(builtin(spec));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tool_text::{entry, TEXT};
    use serde_json::Value;
    use std::collections::{BTreeMap, BTreeSet};

    fn check_parameters(name: &str, f: &Value, params: &BTreeMap<String, String>) {
        fn walk(name: &str, v: &Value, path: &str, params: &BTreeMap<String, String>) {
            match v {
                Value::Object(fields) => {
                    if v["description"].is_string() {
                        let top = path
                            .strip_prefix("/properties/")
                            .filter(|key| !key.contains('/'));
                        assert!(
                            params.contains_key(path)
                                || top.is_some_and(|k| params
                                    .contains_key(&k.replace("~1", "/").replace("~0", "~"))),
                            "uncatalogued description: {name} {path}"
                        );
                    }
                    for (k, x) in fields {
                        let k = k.replace('~', "~0").replace('/', "~1");
                        walk(name, x, &format!("{path}/{k}"), params);
                    }
                }
                Value::Array(xs) => {
                    for (i, x) in xs.iter().enumerate() {
                        walk(name, x, &format!("{path}/{i}"), params);
                    }
                }
                _ => {}
            }
        }
        walk(name, &f["parameters"], "", params);
        for (path, line) in params {
            let field = if path.is_empty() || path.starts_with('/') {
                f["parameters"].pointer(path)
            } else {
                f["parameters"]["properties"].get(path)
            };
            assert_eq!(
                field.and_then(|v| v["description"].as_str()),
                Some(line.as_str()),
                "{name}: {path}"
            );
        }
    }

    #[test]
    fn every_builtin_has_central_text_and_every_entry_is_reachable() {
        let (mut full, child) = base_registries();
        crate::browser::specs(|spec| full.register(builtin(spec)));
        let mut seen = BTreeSet::new();
        for (mode, registry) in [
            ("build", for_mode(&full, "build")),
            ("plan", plan_registry(&full)),
            ("goal", goal_registry(&full)),
            ("office", office_registry(&full, true)),
            ("child", child),
        ] {
            let schema = registry.request_schema();
            let functions = schema.as_array().unwrap();
            let names: BTreeSet<_> = functions
                .iter()
                .map(|v| v["function"]["name"].as_str().unwrap())
                .collect();
            for item in functions {
                let f = &item["function"];
                let name = f["name"].as_str().unwrap();
                let text = entry(name);
                assert!(!text.description.trim().is_empty());
                assert!(
                    f["description"]
                        .as_str()
                        .unwrap()
                        .starts_with(&text.description),
                    "{name}"
                );
                if name == "bash" && mode == "office" {
                    assert!(f["parameters"]["properties"].get("persistent").is_none());
                    let mut params = text.parameters.clone();
                    params.remove("persistent");
                    check_parameters(name, f, &params);
                } else {
                    check_parameters(name, f, &text.parameters);
                }
                seen.insert(name.to_owned());
                if mode != "child" {
                    assert!(text.available(mode), "{name} leaked into {mode}");
                }
                if name == "tool_search" {
                    let index = &f["parameters"]["properties"]["name"]["enum"];
                    assert_ne!(mode, "child");
                    assert_ne!(mode, "plan");
                    for candidate in index.as_array().unwrap() {
                        let id = candidate.as_str().unwrap();
                        assert!(names.contains(id) && entry(id).deferred, "{mode}: {id}");
                    }
                }
            }
            if mode != "child" {
                for (name, text) in &TEXT.tools {
                    if matches!(name.as_str(), "codemode" | "ask_parent" | "tool_search") {
                        continue;
                    }
                    assert_eq!(
                        names.contains(name.as_str()),
                        text.available(mode),
                        "{mode}: {name}"
                    );
                }
            }
        }
        let mut script = agent_kernel::code_mode::script_schema();
        crate::tool_text::script(&mut script);
        let text = entry("codemode");
        assert_eq!(script["function"]["description"], text.description);
        check_parameters("codemode", &script["function"], &text.parameters);
        seen.insert("codemode".into());
        assert!(!seen.contains("code_mode"));
        for (name, text) in &TEXT.tools {
            assert!(seen.contains(name), "unused tools.toml entry: {name}");
            assert!(
                TEXT.conditions
                    .contains_key(text.condition.as_deref().unwrap_or("scope")),
                "{name}"
            );
            for mode in text.modes.iter().chain(&text.guide_modes) {
                assert!(
                    matches!(mode.as_str(), "build" | "plan" | "office" | "goal"),
                    "{mode}: {name}"
                );
            }
            for dependency in &text.requires {
                assert!(seen.contains(dependency), "{name}: {dependency}");
            }
        }
        for (alias, name) in TEXT.aliases.iter().chain(&TEXT.historical) {
            assert!(
                TEXT.tools.contains_key(name) && !TEXT.tools.contains_key(alias),
                "{alias} => {name}"
            );
        }
    }

    #[test]
    fn plan_can_wait_for_existing_children_without_answering() {
        let plan = plan_registry(&base_registries().0);
        assert!(plan.spec("delegate").is_none() && plan.spec("answer_child").is_none());
        assert!(!plan.spec("wait_child").unwrap().schema["description"]
            .as_str()
            .unwrap()
            .contains("answer_child"));
    }

    #[tokio::test]
    async fn persistent_requires_service_even_for_stale_calls() {
        let (full, child) = base_registries();
        let office = Arc::new(office_registry(&full, false));

        for reg in [&*office, &child, &full] {
            let ctx = agent_kernel::tools::ToolCtx::new();
            *ctx.active_registry.write().unwrap() = Some(office.clone());
            let error = (reg.spec("bash").unwrap().exec)(
                serde_json::json!({"command":"true","persistent":true}),
                Arc::new(ctx),
            )
            .await;
            assert!(matches!(
                error,
                Err(agent_kernel::tools::registry::ToolError::Args(_))
            ));
        }
    }

    #[tokio::test]
    async fn delegated_shell_checks_mode_even_with_full_registry() {
        let (_, child) = base_registries();
        assert!(child.spec("service").is_some());
        let mut ctx = agent_kernel::tools::ToolCtx::new();
        ctx.ext
            .insert(Arc::new(husk_coding::policy::DelegatedScope(Box::new(
                |name| name != "service",
            ))));
        *ctx.active_registry.write().unwrap() = Some(Arc::new(child.clone()));
        let error = (child.spec("bash").unwrap().exec)(
            serde_json::json!({"command":"true","persistent":true}),
            Arc::new(ctx),
        )
        .await;
        assert!(matches!(
            error,
            Err(agent_kernel::tools::registry::ToolError::Args(_))
        ));
    }

    #[test]
    fn editor_does_not_restore_restricted_fields() {
        let spec = crate::tool_text::editor(shell(false));
        let fields = &spec.schema["parameters"]["properties"];
        assert!(fields.get("persistent").is_none());
        assert_eq!(
            fields["command"]["description"],
            entry("bash").parameters["command"]
        );
        assert_eq!(
            spec.schema["description"],
            entry("bash").editor.as_deref().unwrap()
        );
    }
}
