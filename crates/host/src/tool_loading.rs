//! Turn-local schema discovery. The engine's mode registry, approval policy
//! and role still decide whether a call can actually run.
use crate::tool_text::{entry, TEXT};
use agent_kernel::tools::{
    registry::{ToolClass, ToolError, ToolResult, ToolSpec},
    ToolCtx, ToolRegistry,
};
use serde_json::json;
use std::{
    collections::BTreeSet,
    sync::{Arc, Mutex},
};

#[derive(Default)]
pub(crate) struct Loaded(Mutex<BTreeSet<String>>);

pub(crate) fn install(ctx: &mut ToolCtx) {
    let state = Arc::new(Loaded::default());
    ctx.ext.insert(state.clone());
    ctx.ext
        .insert(Arc::new(husk_coding::policy::SchemaVisibility(Box::new(
            move |ctx, name| {
                !deferred(name)
                    || state.0.lock().unwrap().contains(name)
                    || !ctx
                        .active_registry
                        .read()
                        .unwrap()
                        .as_ref()
                        .is_some_and(|reg| reg.spec("tool_search").is_some())
            },
        ))));
}

pub(crate) fn reset(ctx: &ToolCtx) {
    if let Some(state) = ctx.ext.get::<Loaded>() {
        state.0.lock().unwrap().clear();
    }
}

// Only tools with mode-scoped availability may opt in. Never reveal a device,
// plugin, memory or role-gated capability through this search index.
fn deferred(name: &str) -> bool {
    TEXT.tools
        .get(name)
        .is_some_and(|t| t.deferred && t.condition.is_none())
        && !name.starts_with("browser_")
        && !matches!(
            name,
            "computer"
                | "ui_snapshot"
                | "screenshot"
                | "remember"
                | "memory_search"
                | "tool_search"
                | "codemode"
                | "ask_parent"
                | "submit_plan"
                | "goal_complete"
                | "goal_blocked"
                | "delegate"
                | "answer_child"
                | "wait_child"
        )
        && !TEXT.aliases.values().any(|target| target == name)
}

#[test]
fn only_mode_scoped_tools_can_be_deferred() {
    for (name, text) in &TEXT.tools {
        assert!(
            !text.deferred || deferred(name),
            "unsupported deferred tool: {name}"
        );
    }
}

pub(crate) fn register(registry: &mut ToolRegistry) {
    let names: Vec<_> = TEXT
        .tools
        .keys()
        .map(String::as_str)
        .filter(|name| deferred(name) && registry.spec(name).is_some())
        .collect();
    if names.is_empty() {
        return;
    }
    let description = format!(
        "{} Available: {}.",
        entry("tool_search").description,
        names.join(", ")
    );
    let mut spec = ToolSpec {
        name: "tool_search",
        schema: json!({
            "description": description,
            "parameters": {"type":"object","additionalProperties":false,
                "properties":{"name":{"type":"string","enum":names},"query":{"type":"string"}}}
        }),
        readonly: true,
        class: ToolClass::SessionMutation,
        network: false,
        staged: false,
        review: None,
        cancel_aware: false,
        exec: Arc::new(move |args, ctx| {
            let selected = args.get("name").and_then(|v| v.as_str());
            let query = args
                .get("query")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_lowercase();
            let matches: Vec<_> = names
                .iter()
                .copied()
                .filter(|name| {
                    if let Some(exact) = selected {
                        return *name == exact;
                    }
                    let text = entry(name);
                    let haystack = format!(
                        "{} {} {} {}",
                        name, text.name_zh, text.description, text.keywords
                    )
                    .to_lowercase();
                    query.split_whitespace().all(|word| haystack.contains(word))
                })
                .collect();
            let load = selected.is_some() || !query.is_empty();
            Box::pin(async move {
                let state = ctx
                    .ext
                    .get::<Loaded>()
                    .ok_or_else(|| ToolError::Failed("Search unavailable".into()))?;

                if load {
                    state
                        .0
                        .lock()
                        .unwrap()
                        .extend(matches.iter().map(|s| s.to_string()));
                }
                Ok(ToolResult::text(
                    json!({"matches":matches, "loaded":load && !matches.is_empty()}).to_string(),
                ))
            })
        }),
    };
    husk_coding::tool_catalog::apply_parameters(&mut spec.schema, &entry("tool_search").parameters);
    registry.register(spec);
}
