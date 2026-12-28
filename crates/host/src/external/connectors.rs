//! ACP receives only the stdio entries matched against launcher grants.
//! Do not load discovery, workspace trust, commands, hooks or desktop grants.
use super::{TurnCheckpoint, NOT_SAVED};
use agent_kernel::{
    plugins::{PluginHandle, PluginRouter},
    tools::ToolResult,
};
use agent_paths::AppPaths;
use agent_plugin::{McpClient, McpPlugin, Plugin, PluginManifest};
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    path::Path,
    sync::{Arc, RwLock},
    time::Duration,
};

struct EditorPlugins {
    checkpoint: Arc<TurnCheckpoint>,
    plugins: Vec<McpPlugin>,
}

pub(super) async fn editor_plugins(
    checkpoint: &Arc<TurnCheckpoint>,
    root: &Path,
    paths: &AppPaths,
    entries: Vec<(String, Value)>,
) -> Result<PluginHandle, String> {
    let mut plugins = Vec::new();
    let mut denied = crate::sandbox_prefs::protected_paths(paths);
    denied.push(paths.data_dir.clone());
    for (id, entry) in entries {
        // A launcher grant is an exact command and argument list. Even an
        // internal caller cannot request HTTP, an environment or extra mounts.
        let Some(command) = entry["command"].as_str() else {
            return Err("Missing MCP command".into());
        };
        if !Path::new(command).is_absolute()
            || !entry["args"]
                .as_array()
                .is_some_and(|v| v.iter().all(Value::is_string))
            || entry.as_object().is_none_or(|o| o.len() != 2)
        {
            return Err("Invalid MCP stdio grant".into());
        }
        let mut manifest: PluginManifest = serde_json::from_value(json!({
            "name":id,"id":id,"kind":"mcp","entry":entry,"permissions":{}
        }))
        .map_err(|_| "Invalid MCP manifest")?;
        manifest.dir = root.to_owned();
        manifest.validate()?;
        let client = tokio::time::timeout(
            Duration::from_secs(8),
            McpClient::start(&manifest, paths.app_name(), &denied),
        )
        .await
        .map_err(|_| "MCP startup timed out")?
        .map_err(|_| "Sandboxed MCP startup failed")?;
        plugins.push(McpPlugin { manifest, client });
    }
    let router: Arc<dyn PluginRouter> = Arc::new(EditorPlugins {
        checkpoint: checkpoint.clone(),
        plugins,
    });
    Ok(Arc::new(RwLock::new(Some(router))))
}

impl EditorPlugins {
    // A collision after normalization is never a choice between two grants.
    // Recheck the live listing on dispatch in case the server refreshed it.
    fn tools(&self) -> BTreeMap<String, Option<(&McpPlugin, String, Value)>> {
        let mut tools = BTreeMap::new();
        for plugin in self.plugins.iter().filter(|p| p.connected()) {
            for mut tool in plugin.export_tools() {
                let Some(name) = tool["function"]["name"]
                    .as_str()
                    .filter(|n| !n.is_empty())
                    .map(str::to_owned)
                else {
                    continue;
                };
                let key = agent_plugin::wire_tool_name(plugin.id(), &name);
                if key.len() > 64 {
                    continue;
                }
                tool["function"]["name"] = json!(key);
                tools
                    .entry(key)
                    .and_modify(|slot| *slot = None)
                    .or_insert(Some((plugin, name, tool)));
            }
        }
        tools
    }
}

#[async_trait::async_trait]
impl PluginRouter for EditorPlugins {
    fn exported_tools(&self) -> Vec<Value> {
        self.tools()
            .into_values()
            .flatten()
            .map(|(_, _, schema)| schema)
            .collect()
    }
    async fn dispatch_tool_call(
        &self,
        name: &str,
        args: Value,
    ) -> Option<Result<ToolResult, String>> {
        let (plugin, tool, _) = self.tools().remove(name)??;
        if !self.checkpoint.reserve_call(name, &args).await {
            return Some(Err(NOT_SAVED.into()));
        }
        Some(
            match tokio::time::timeout(Duration::from_secs(60), plugin.call_tool(&tool, args)).await
            {
                Ok(Ok(mut text)) => {
                    text.truncate(text.floor_char_boundary(40 * 1024));
                    Ok(ToolResult::text(text))
                }
                Ok(Err(_)) => Err("MCP tool call failed".into()),
                Err(_) => Err("MCP tool timed out".into()),
            },
        )
    }
}
