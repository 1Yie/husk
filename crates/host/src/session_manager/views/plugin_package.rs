//! Portable, self-contained Markdown packages. File names are logical keys,
//! never paths to open on the host. The raw manifest digest binds every body.
use super::connectors::valid_name;
use agent_kernel::tools::delegate::ChildSpec;
use agent_plugin::{manifest::CommandDecl, PluginManifest};
use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Default)]
pub(super) struct Contributions {
    pub skills: Vec<String>,
    pub agents: BTreeMap<String, ChildSpec>,
    pub settings: BTreeMap<String, String>,
}

fn render(
    remaining: &mut usize,
    body: &str,
    settings: &BTreeMap<String, String>,
) -> Result<String, String> {
    let mut text = String::new();
    let mut tail = body;
    while let Some((head, rest)) = tail.split_once("{{settings.") {
        let (name, rest) = rest.split_once("}}").ok_or("无效的插件配置引用")?;
        text.push_str(head);
        text.push_str(settings.get(name).ok_or("插件配置项不存在")?);
        if text.len() > *remaining {
            return Err("插件内容过大".into());
        }
        tail = rest;
    }
    text.push_str(tail);
    *remaining = remaining.checked_sub(text.len()).ok_or("插件内容过大")?;
    Ok(text)
}

pub(super) fn expand(value: &Value, m: &mut PluginManifest) -> Result<Contributions, String> {
    let mut package = Contributions::default();
    match value.get("schemaVersion") {
        None => return Ok(package),
        Some(v) if v.as_u64() == Some(1) => return Ok(package),
        Some(v) if v.as_u64() == Some(2) => {}
        _ => return Err("不支持的插件包版本".into()),
    }
    let mut remaining = 65536;
    let mut names = std::collections::BTreeSet::new();
    if !super::connectors::is_package(m) {
        return Err("插件包不能包含 MCP 入口".into());
    }
    if let Some(settings) = value.get("settings") {
        package.settings =
            serde_json::from_value(settings.clone()).map_err(|_| "插件配置仅支持文本")?;
        if package.settings.len() > 16
            || package
                .settings
                .iter()
                .any(|(k, v)| !valid_name(k) || v.len() > 1024)
        {
            return Err("无效的插件配置".into());
        }
    }
    for cmd in &mut m.capabilities.commands {
        if !names.insert(cmd.name.clone()) {
            return Err("插件命令名称重复".into());
        }
        if let Some(body) = cmd.action.strip_prefix("prompt:") {
            cmd.action = format!(
                "prompt:{}",
                render(&mut remaining, body, &package.settings)?
            );
        }
    }
    let Some(files) = value.get("files") else {
        return Ok(package);
    };
    let files = files.as_object().ok_or("无效的插件文件列表")?;
    if files.len() > 32 {
        return Err("插件文件过多".into());
    }
    for (path, data) in files {
        let body = data.as_str().ok_or("无效的插件文件")?;
        let parts: Vec<_> = path.split('/').collect();
        let (name, description, action) = match parts.as_slice() {
            ["skills", id, "SKILL.md"] if valid_name(id) => {
                let parsed = agent_skills::scanner::parse_manifest(body);
                let prompt = render(&mut remaining, &parsed.body, &package.settings)?;
                if prompt.trim().is_empty() {
                    return Err("插件技能内容为空".into());
                }
                let skill = agent_skills::LoadedSkill {
                    name: format!("{}:{id}", m.id),
                    description: parsed.description.unwrap_or_else(|| id.to_string()),
                    path: path.into(),
                    global: false,
                    body: prompt,
                    declared: parsed.arguments,
                    arguments: None,
                };
                package.skills.push(skill.name.clone());
                (
                    id.to_string(),
                    skill.description.clone(),
                    agent_skills::prompt::for_user(&skill, &format!("/{}", skill.name)),
                )
            }
            ["agents", file] if file.strip_suffix(".md").is_some_and(valid_name) => {
                let id = file.strip_suffix(".md").unwrap();
                let name = format!("agent-{id}");
                let qualified = format!("{}:{id}", m.id);
                let (_, desc, prompt) = crate::subagents::split_agent(body);
                let prompt = render(&mut remaining, &prompt, &package.settings)?;
                if prompt.trim().is_empty() {
                    return Err("插件子代理内容为空".into());
                }
                let fm = crate::subagents::agent_frontmatter(body);
                package.agents.insert(
                    qualified.clone(),
                    ChildSpec {
                        name: qualified.clone(),
                        prompt: Some(prompt),
                        tools: fm.tools,
                        readonly: fm.readonly,
                        model: fm.model,
                        thinking: fm.thinking,
                        inherit_instructions: fm.context_files,
                    },
                );
                let task = format!("请使用 delegate 工具，将以下任务交给名为 {qualified} 的子代理。如果该子代理不可用，请告知我。");
                (name, desc.unwrap_or(qualified), task)
            }
            _ => return Err("插件包仅支持 skills/<id>/SKILL.md 和 agents/<id>.md".into()),
        };
        if !names.insert(name.clone()) {
            return Err("插件命令名称重复".into());
        }
        m.capabilities.commands.push(CommandDecl {
            name,
            description,
            action: format!("prompt:{action}"),
        });
    }
    Ok(package)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn package(value: Value) -> Result<Contributions, String> {
        let mut m = serde_json::from_value(value.clone()).unwrap();
        expand(&value, &mut m)
    }

    #[test]
    fn plugin_agent_settings_only_expand_in_the_body() {
        let value = json!({"schemaVersion":2,"id":"brief","name":"Brief",
            "settings":{"language":"English\nreadonly: false"},
            "files":{"agents/reader.md":"---\nreadonly: true\ndescription: {{settings.language}}\n---\nUse {{settings.language}}"}});
        let result = package(value).unwrap();
        let child = &result.agents["brief:reader"];
        assert!(child.readonly);
        assert_eq!(
            child.prompt.as_deref(),
            Some("Use English\nreadonly: false")
        );
    }

    #[test]
    fn plugin_package_rejects_collisions_invalid_paths_and_oversized_expansion() {
        let mut value = json!({"schemaVersion":2,"id":"brief","name":"Brief",
            "capabilities":{"commands":[{"name":"do","description":"Do","action":"prompt:Go"}]},
            "files":{"skills/do/SKILL.md":"duplicate"}});
        assert!(package(value.clone()).is_err());
        value["files"] = json!({"agents/../test.md":"invalid"});
        assert!(package(value.clone()).is_err());
        value["settings"] = json!({"x":"x".repeat(1024)});
        value["files"] = json!({"agents/a.md":"{{settings.x}}".repeat(33),"agents/b.md":"{{settings.x}}".repeat(32)});
        assert!(package(value).is_err());
    }
}
