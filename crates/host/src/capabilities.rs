//! A view of the *final* request schema, after mode, policy and routing.
//! Describes what the model can see. Never grants execution permission.
use crate::mode::AgentMode;
use serde_json::Value;

#[derive(Clone, Copy)]
pub(crate) struct Capabilities<'a>(&'a [Value]);

impl<'a> Capabilities<'a> {
    pub fn from_schema(schema: Option<&'a Value>) -> Self {
        Self(
            schema
                .and_then(Value::as_array)
                .map(Vec::as_slice)
                .unwrap_or_default(),
        )
    }

    pub fn names(self) -> impl Iterator<Item = &'a str> {
        self.0
            .iter()
            .filter_map(|entry| entry.get("function")?.get("name")?.as_str())
    }

    pub fn has(self, name: &str) -> bool {
        self.names().any(|n| n == name)
    }

    pub fn shows(self, kind: &str) -> bool {
        match kind {
            "skill" => self.has("skill"),
            "computer" | "browser_snapshot" => self.has("skill") && self.has(kind),
            "agent" => self.has("delegate"),
            _ => true,
        }
    }

    pub fn guidance(self, mode: AgentMode, office_cli: bool, out: &mut String) {
        if self.0.is_empty() {
            out.push_str("\nNo tools available for this request. Use existing evidence only.\n");
            return;
        }
        render_guidance(mode, office_cli, |name| self.has(name), out);
    }
}

/// The kernel requests a compaction estimate before it exposes the schema.
/// Reserve the longest guidance for the mode, never send this projection.
pub(crate) fn guidance_reserve(mode: AgentMode) -> usize {
    let mut text = String::new();
    render_guidance(mode, true, |_| true, &mut text);
    agent_kernel::compaction::estimate_tokens(&[husk_llm::ChatMessage::system(text)])
}

fn render_guidance(
    mode: AgentMode,
    office_cli: bool,
    has: impl Fn(&str) -> bool,
    out: &mut String,
) {
    // A sampler retry can retain an older schema after a live mode change.
    let has = |name: &str| {
        has(name) && crate::tool_text::get(name).is_some_and(|t| t.available(mode.as_str()))
    };
    out.push_str(GUIDANCE_HEADER);
    let devices = mode != AgentMode::Plan && (has("browser_snapshot") || has("computer"));
    if devices {
        out.push_str(&crate::tool_text::TEXT.devices);
        out.push('\n');
    }
    // Ordinary guidance follows the visible schema automatically. Only
    // cross-tool dependencies and mode-specific instructions need a gate.
    for (name, text) in &crate::tool_text::TEXT.tools {
        let Some(line) = &text.guidance else { continue };
        let name = name.as_str();
        let visible = has(name)
            || crate::tool_text::TEXT
                .aliases
                .iter()
                .any(|(alias, target)| target == name && has(alias));
        // Memory instructions are emitted alongside recalled memory.
        if !visible || matches!(name, "memory_search" | "remember") {
            continue;
        }
        if (name.starts_with("office_") || text.requires.iter().any(|s| s == "office_skill"))
            && !office_cli
        {
            continue;
        }
        if (text.guide_modes.is_empty() || text.guide_modes.iter().any(|m| m == mode.as_str()))
            && text.requires.iter().all(|t| has(t))
        {
            out.push_str(line);
            out.push('\n');
        }
    }
}

pub(crate) const GUIDANCE_HEADER: &str = "\n## Available tool guidance\n";
