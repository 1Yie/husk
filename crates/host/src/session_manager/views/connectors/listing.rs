use super::*;
use crate::plugins::{display_args, MASK};

pub(super) fn stdio_entry(value: &Value) -> Value {
    let args = serde_json::from_value::<Vec<String>>(value["args"].clone()).unwrap_or_default();
    json!({"command":value["command"],"args":display_args(&args)})
}

/// Always render from discovery + the same grants used in the router. Never
/// send environment values or HTTP credentials back to the webview.
fn entry(m: &PluginManifest, valid: bool) -> Value {
    let Some(e) = m.entry.as_ref() else {
        return Value::Null;
    };
    if !valid {
        return json!({});
    }
    if let Some(file) = e.as_str() {
        return json!(file);
    }
    if e.get("command").is_some() {
        return stdio_entry(e);
    }
    let mut result = json!({"url": e["url"]});
    if let Some(headers) = e["headers"].as_object() {
        result["headers"] = Value::Object(
            headers
                .keys()
                .map(|key| (key.clone(), json!(MASK)))
                .collect(),
        );
    }
    if e.get("oauth").is_some() {
        result["oauth"] = json!(true);
    }
    result
}

impl WorkspaceCore {
    /// Only active tools and prompt shortcuts for this caller. No credentials or prompt bodies.
    pub fn plugin_mentions(&self, key: &str, instance: u64) -> Vec<Value> {
        self.connectors
            .matching_if(Some(key), instance, |item| is_package(&item.manifest))
            .iter()
            .filter_map(|item| {
                let mut commands = Vec::new();
                let mut descriptions = serde_json::Map::new();
                for command in item.commands().filter(|c| c.action.starts_with("prompt:")) {
                    let qualified = command.qualified();
                    descriptions.insert(qualified.clone(), Value::String(command.description));
                    commands.push(qualified);
                }
                let tools = item.has_package_tools();
                if !tools && commands.is_empty() {
                    return None;
                }
                Some(json!({
                    "id": item.manifest.id, "name": item.manifest.name, "tools": tools,
                    "commands": commands, "descriptions": descriptions,
                }))
            })
            .collect()
    }

    pub fn missing_automation_plugin(&self, text: &str) -> Option<String> {
        missing_reference(text, || {
            self.connectors.matching_if(None, 0, |l| {
                is_package(&l.manifest) && matches!(l.scope, Scope::Workspace)
            })
        })
    }

    pub fn plugin_commands(&self, key: &str, instance: u64) -> Vec<Value> {
        self.connectors
            .matching(Some(key), instance)
            .iter()
            .flat_map(|item| {
                item.commands().map(move |c| json!({
                "name": c.name, "qualified": c.qualified(), "pluginId": c.plugin_id,
                "pluginName": item.manifest.name, "description": c.description, "action": c.action,
            }))
            })
            .collect()
    }

    pub fn plugin_overview(&self, key: Option<&str>, instance: u64) -> Result<Vec<Value>, String> {
        let c = &self.connectors;
        let mut r = c.registry.lock().unwrap();
        let found = c.discover();
        let mut saved = c.saved()?;
        let mut dirty = false;
        let mut live = c.live.write().unwrap();
        live.retain(|s, l| {
            if !found
                .get(s)
                .is_some_and(|v| v.error.is_none() && v.revision == l.revision)
            {
                l.revoke();
                return false;
            }
            !*l.revoked.borrow()
        });
        saved.retain(|s, v| {
            let same = found
                .get(s)
                .is_some_and(|item| item.error.is_none() && item.revision == *v);
            dirty |= !same;
            same
        });
        if dirty {
            c.save(&saved)?;
            r.epoch += 1;
        }
        Ok(render_rows(
            found, &c.paths, key, instance, &live, &saved, &r,
        ))
    }

    /// Browse profile installs without creating a session or resuming any grants.
    pub fn global_plugins(paths: &agent_paths::AppPaths) -> Vec<Value> {
        let registry = Connectors::new(paths.config_dir.clone(), paths.clone());
        let found = registry.discover_if(|dir| crate::plugins::private_manifest(dir, paths));
        render_rows(
            found,
            paths,
            None,
            0,
            &Default::default(),
            &Default::default(),
            &Default::default(),
        )
    }

    /// Compact diagnostic API retains its original count and stale-row shape.
    pub fn connectors(&self) -> Result<Value, String> {
        let c = &self.connectors;
        let r = c.registry.lock().unwrap();
        let mut found = c.discover();
        let live = c.live.read().unwrap();
        let mut rows = Vec::new();
        for (source, l) in live.iter() {
            let same = found
                .remove(source)
                .is_some_and(|v| v.error.is_none() && v.revision == l.revision);
            if !same {
                l.revoke();
            }
            let enabled = l.scope.permits(None, 0) && l.available();
            rows.push(json!({"source":source,"id":l.manifest.id,"revision":l.revision,
              "enabled":true,"command":l.manifest.entry.as_ref().and_then(|e|e.get("command")),
              "connected":enabled,"tools":l.plugin.as_ref().filter(|_|enabled).map_or(0,|p|p.tool_names().len()),
              "changed":!same,"supported":same}));
        }
        for (source, v) in found {
            let m = v.manifest;
            let valid = v.error.is_none();
            let command = m
                .entry
                .as_ref()
                .filter(|_| valid)
                .and_then(|e| e.get("command"));
            rows.push(json!({"source":source,"id":m.id,"revision":v.revision,"enabled":false,"connected":false,"supported":valid,"command":command}));
        }
        Ok(json!({"epoch":r.epoch,"items":rows}))
    }
}

fn render_rows(
    found: BTreeMap<String, identity::Candidate>,
    paths: &agent_paths::AppPaths,
    key: Option<&str>,
    instance: u64,
    live: &BTreeMap<String, Arc<Live>>,
    saved: &BTreeMap<String, String>,
    registry: &Registry,
) -> Vec<Value> {
    let epoch = registry.epoch;
    let errors = &registry.errors;
    let mut rows = Vec::new();
    for (source, candidate) in found {
        let m = candidate.manifest;
        let grant = live.get(&source);
        let eligible = grant.filter(|l| l.scope.permits(key, instance));
        let on = eligible.is_some_and(|l| l.available());
        let error = candidate.error.as_ref().or_else(|| errors.get(&source));
        let plugin = eligible.and_then(|l| l.plugin.as_ref());
        let tools = plugin.map(|p| p.tool_names()).unwrap_or_else(|| {
            m.capabilities
                .tools
                .iter()
                .map(|t| t.name.clone())
                .collect()
        });
        let commands=m.capabilities.commands.iter().map(|cmd|json!({"name":cmd.name,"qualified":format!("{}:{}",m.id,cmd.name),"description":cmd.description,"action":cmd.action})).collect::<Vec<_>>();
        let hooks = m
            .capabilities
            .hooks
            .iter()
            .map(|hook| {
                let run = hook.run.as_ref().filter(|_| candidate.error.is_none());
                json!({"event":hook.event,"command":run.map(|r| &r.command),
                    "args":run.map(|r| display_args(&r.args)).unwrap_or_default()})
            })
            .collect::<Vec<_>>();
        let scope = grant
            .map(|l| l.scope.name())
            .or_else(|| saved.contains_key(&source).then_some("workspace"));
        let kind = if matches!(m.kind, Some(agent_plugin::PluginKind::Wasm)) {
            Some("wasm")
        } else {
            m.entry.as_ref().map(|_| "mcp")
        };
        let package = is_package(&m);
        rows.push(json!({
                "pluginSkills":candidate.package.skills,"pluginAgents":candidate.package.agents.keys().collect::<Vec<_>>(),"pluginSettings":candidate.package.settings,
                "package":package, "hasSession":instance>0, "workspaceAvailable":key.is_some(),
                "providers":m.capabilities.context_providers.iter().map(|p| &p.id).collect::<Vec<_>>(),
               "id":m.id,"name":m.name,"version":m.version,"dir":source,"kind":kind,
               "revision":candidate.revision,"epoch":epoch,"entry":entry(&m,candidate.error.is_none()),"editEntry":candidate.edit_entry,
               "tools":tools,"hooks":hooks,"commandList":commands,"commands":commands.len(),
               "contexts":m.capabilities.context_providers.len(),
               "sandboxed":m.sandboxed,"repoLocal":!crate::plugins::private_manifest(&m.dir, paths),"supported":candidate.error.is_none(),
               "enabled":on,"trusted":eligible.is_some(),"connected":on&&plugin.is_some(),"scope":scope,
               "oneShotInFlight":eligible.is_some_and(|l| l.used.load(Ordering::Acquire)),
               "inUseElsewhere":grant.is_some()&&eligible.is_none(),"error":error,
               "serverVersion":plugin.map(|p|p.server_info().1),
            }));
    }
    rows
}
