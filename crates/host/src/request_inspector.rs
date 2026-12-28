//! Last live model input only. Never copy chat content, call arguments, paths,
//! plugin names or third-party schemas into diagnostics.
use crate::{context_breakdown::est_text, tool_text};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

pub(crate) fn inspect(tools: Option<&Value>) -> Value {
    let mut sent = BTreeMap::new();
    let mut searchable = BTreeSet::new();
    let mut external = 0;
    let mut external_tokens = 0;
    for item in tools.and_then(Value::as_array).into_iter().flatten() {
        let f = &item["function"];
        let name = f["name"].as_str().unwrap_or_default();
        if tool_text::get(name).is_none() {
            external += 1;
            external_tokens += est_text(&item.to_string());
            continue;
        }
        if name == "tool_search" {
            if let Some(names) = f["parameters"]["properties"]["name"]["enum"].as_array() {
                searchable.extend(
                    names
                        .iter()
                        .filter_map(Value::as_str)
                        .filter(|id| tool_text::get(id).is_some_and(|t| t.deferred)),
                );
            }
        }
        sent.insert(
            name,
            json!({
                "description": f["description"],
                "parameters": f["parameters"],
                "tokens": est_text(&item.to_string())
            }),
        );
    }
    let mut deferred = Vec::new();
    let mut omitted = BTreeMap::new();
    for name in tool_text::TEXT
        .tools
        .keys()
        .map(String::as_str)
        .chain(tool_text::TEXT.aliases.keys().map(String::as_str))
    {
        if sent.contains_key(name) {
            continue;
        }
        if searchable.contains(name) {
            deferred.push(name);
            continue;
        }
        // Absent names have no unique rejection reason on the wire. Show the
        // applicable eligibility condition instead of inventing a denial.
        let condition = tool_text::entry(name)
            .condition
            .as_deref()
            .unwrap_or("scope");
        omitted.insert(name, condition);
    }
    json!({"sent":sent,"deferred":deferred,"omitted":omitted,"external":external,"external_tokens":external_tokens})
}

pub(crate) type Reasons = BTreeMap<String, &'static str>;

pub(crate) fn explain(view: &mut Value, reasons: &Reasons) {
    let mut excluded = BTreeMap::new();
    for (name, reason) in reasons {
        if view["omitted"].get(name).is_some() {
            excluded.insert(name, *reason);
        }
    }
    view["excluded"] = json!(excluded);
}

pub(crate) fn session_reasons(
    (mode, cli): (crate::mode::AgentMode, bool),
    requested: bool,
    enabled: bool,
) -> Reasons {
    let mut reasons = Reasons::new();
    for name in tool_text::TEXT
        .tools
        .keys()
        .chain(tool_text::TEXT.aliases.keys())
    {
        let reason = if name == "ask_parent" {
            continue;
        } else if !tool_text::entry(name).available(mode.as_str()) {
            "mode"
        } else if name.starts_with("office_") && !cli {
            "no_cli"
        } else if name == "codemode" && !requested {
            "disabled"
        } else if name == "codemode" && !enabled {
            "runtime"
        } else {
            continue;
        };
        reasons.insert(name.clone(), reason);
    }
    reasons
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reports_real_schemas_and_excludes_external_payloads() {
        let (reg, _) = crate::session::base_registries();
        let mut schema = reg.filtered(|s| s.name != "serena").request_schema();
        schema
            .as_array_mut()
            .unwrap()
            .push(json!({"function":{"name":"hidden__plugin", "description":"private-value"}}));
        let view = inspect(Some(&schema));
        assert_eq!(
            view["sent"]["bash"]["parameters"]["properties"]["command"]["type"],
            "string"
        );
        assert_eq!(view["deferred"], json!(["serena"]));
        assert_eq!(view["omitted"]["submit_plan"], "plan");
        assert_eq!(view["external"], 1);
        assert!(view["external_tokens"].as_u64().unwrap() > 0);
        let mut view = view;
        explain(
            &mut view,
            &session_reasons((crate::mode::AgentMode::Build, false), false, false),
        );
        assert_eq!(view["excluded"]["submit_plan"], "mode");
        assert_eq!(view["excluded"]["codemode"], "disabled");
        assert!(view["excluded"].get("serena").is_none());
        assert!(view["excluded"].get("bash").is_none());
        assert_eq!(
            session_reasons((crate::mode::AgentMode::Office, false), true, false)["office_get"],
            "no_cli"
        );
        assert!(!view.to_string().contains("private-value"));
        assert!(!view.to_string().contains("hidden__plugin"));
    }
}
