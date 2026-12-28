//! Single product-level source for model-facing built-in descriptions.
//! Do not accept a workspace override here. The asset ships with the host.
use agent_kernel::tools::registry::ToolSpec;
pub(crate) use husk_coding::tool_catalog::{entry, get, PROMPTS, TEXT};

pub(crate) fn guide(out: &mut String, name: &str) {
    if let Some(line) = &entry(name).guidance {
        out.push_str(line);
        out.push('\n');
    }
}

pub(crate) fn builtin(mut spec: ToolSpec) -> ToolSpec {
    entry(spec.name).apply(&mut spec.schema);
    spec
}

pub(crate) fn editor(mut spec: ToolSpec) -> ToolSpec {
    let text = entry(spec.name);
    husk_coding::tool_catalog::apply_parameters(&mut spec.schema, &text.parameters);
    spec.schema["description"] = text
        .editor
        .as_ref()
        .unwrap_or(&text.description)
        .as_str()
        .into();
    spec
}

// The kernel adds the optional script after registry selection.
pub(crate) fn script(tool: &mut serde_json::Value) {
    if tool["function"]["name"] == agent_kernel::code_mode::SCRIPT_TOOL_NAME {
        entry("codemode").apply(&mut tool["function"]);
    }
}
