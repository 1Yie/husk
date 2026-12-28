//! Built-in product metadata. The catalog can describe a field but cannot
//! construct executable tools, change argument types or grant permissions.
use serde::Deserialize;
use serde_json::Value;
use std::{collections::BTreeMap, sync::LazyLock};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Catalog {
    pub devices: String,
    pub activity: Activity,
    pub historical: BTreeMap<String, String>,
    pub retired: BTreeMap<String, String>,
    pub conditions: BTreeMap<String, String>,
    pub aliases: BTreeMap<String, String>,
    pub tools: BTreeMap<String, Entry>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Activity {
    pub skill_query: String,
    pub skill_generic: String,
    pub retired: BTreeMap<String, LegacyAction>,
    pub todo: BTreeMap<String, ActionWords>,
    pub icons: BTreeMap<String, String>,
    pub verbs: BTreeMap<String, String>,
    pub directions: BTreeMap<String, String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ActionWords {
    pub running: String,
    pub done: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LegacyAction {
    pub icon: String,
    pub running: String,
    pub done: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    pub name_zh: String,
    pub title: Option<String>,
    pub icon: String,
    pub running: String,
    pub done: String,
    pub modes: Vec<String>,
    pub condition: Option<String>,
    pub description: String,
    pub guidance: Option<String>,
    pub child: Option<String>,
    pub editor: Option<String>,
    pub routed: Option<String>,
    pub without_screenshot: Option<String>,
    #[serde(default)]
    pub guide_modes: Vec<String>,
    #[serde(default)]
    pub requires: Vec<String>,
    #[serde(default)]
    pub parameters: BTreeMap<String, String>,
    #[serde(default)]
    pub deferred: bool,
    #[serde(default)]
    pub keywords: String,
}

pub static TEXT: LazyLock<Catalog> = LazyLock::new(|| {
    toml::from_str(include_str!("../../host/assets/tools.toml"))
        .expect("invalid bundled tools.toml")
});

pub fn get(name: &str) -> Option<&'static Entry> {
    TEXT.tools
        .get(TEXT.aliases.get(name).map_or(name, String::as_str))
}

pub fn entry(name: &str) -> &'static Entry {
    get(name).unwrap_or_else(|| panic!("missing built-in tool text for {name}"))
}

impl Entry {
    pub fn available(&self, mode: &str) -> bool {
        self.modes.iter().any(|m| m == mode)
    }

    pub fn apply(&self, schema: &mut Value) {
        schema["description"] = self.description.as_str().into();
        apply_parameters(schema, &self.parameters);
    }
}

// Only allow pointers ending at a schema, never at a property map or keyword.
fn schema_path(path: &str) -> bool {
    let mut parts = path.split('/').skip(1).peekable();
    while let Some(part) = parts.next() {
        match part {
            "properties" | "$defs" | "definitions" | "patternProperties" => {
                if parts.next().is_none() {
                    return false;
                }
            }
            "oneOf" | "anyOf" | "allOf" | "prefixItems" => {
                if !parts.next().is_some_and(|i| i.parse::<usize>().is_ok()) {
                    return false;
                }
            }
            "items" | "additionalProperties" | "not" | "if" | "then" | "else" => (),
            _ => return false,
        }
    }
    true
}

// request_parameters can differ from the parser's accepted legacy shape.
// A restricted adapter (e.g. ACP) may have removed fields. Never restore them.
pub fn apply_parameters(schema: &mut Value, descriptions: &BTreeMap<String, String>) {
    for key in ["parameters", "request_parameters"] {
        let Some(params) = schema.get_mut(key) else {
            continue;
        };
        for (path, line) in descriptions {
            let field = if path.is_empty() || path.starts_with('/') {
                assert!(schema_path(path), "invalid schema path: {path}");
                params.pointer_mut(path)
            } else {
                params.get_mut("properties").and_then(|p| p.get_mut(path))
            };
            if let Some(Value::Object(field)) = field {
                field.insert("description".into(), line.as_str().into());
            }
        }
    }
}

pub fn schema<T: schemars::JsonSchema>(name: &str) -> Value {
    let text = entry(name);
    let mut value = agent_kernel::tools::registry::schema_for::<T>(&text.description);
    apply_parameters(&mut value, &text.parameters);
    value
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RuntimePrompts {
    pub build: String,
    pub plan: String,
    pub goal: String,
    pub office: String,
    pub office_unavailable: String,
    pub child: String,
    pub plain: String,
    pub visual: String,
    pub automatic: String,
    pub reply_build: String,
    pub reply_plan: String,
    pub reply_goal: String,
    pub reply_office: String,
    pub sample_build: String,
    pub sample_plan: String,
    pub sample_goal: String,
    pub sample_office: String,
    pub sample_warning: String,
    pub plan_nudge: String,
    pub goal_nudge: String,
    pub repeat: String,
    pub escape: String,
    pub failed: String,
    pub changed: String,
    pub bash_repeat: String,
    pub unchanged: String,
    pub routing: String,
    pub batch: String,
    pub read: String,
    pub search: String,
    pub list: String,
}

pub static PROMPTS: LazyLock<RuntimePrompts> = LazyLock::new(|| {
    toml::from_str(include_str!("../../host/assets/runtime-prompts.toml"))
        .expect("invalid bundled runtime-prompts.toml")
});

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schema_pointers_target_nodes_only() {
        for key in [
            "/properties",
            "/$defs",
            "/properties/object/properties",
            "/oneOf",
            "/oneOf/0/type",
            "/default",
        ] {
            assert!(!schema_path(key), "{key}");
        }
        for key in [
            "",
            "/properties/a~1b",
            "/$defs/x~0y/oneOf/0/items/properties/description",
        ] {
            assert!(schema_path(key), "{key}");
        }
    }

    #[test]
    fn runtime_templates_keep_required_slots() {
        let p = &*PROMPTS;
        for (template, slot) in [
            (&p.routing, "{batch}"),
            (&p.routing, "{tools}"),
            (&p.changed, "{old}"),
            (&p.changed, "{hash}"),
            (&p.unchanged, "{file}"),
            (&p.sample_build, "{Compare}"),
            (&p.sample_plan, "{Options}"),
            (&p.sample_goal, "{Targets}"),
            (&p.sample_office, "{Trend}"),
            (&p.sample_office, "{Share}"),
        ] {
            assert_eq!(template.matches(slot).count(), 1, "{slot}");
        }
    }
}
