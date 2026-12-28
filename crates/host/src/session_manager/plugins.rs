//! Manage the selected workspace's plugin manifests and runtime.
use super::*;

impl SessionManager {
    pub fn reload_plugins(&self) -> Vec<serde_json::Value> {
        self.plugins
            .as_ref()
            .map(Self::reload_plugins_detached)
            .unwrap_or_default()
    }

    /// Take this snapshot under the manager lock and reload after releasing it.
    pub fn plugin_reload_parts(&self) -> Option<Arc<WorkspacePlugins>> {
        self.plugins.clone()
    }

    pub fn reload_plugins_detached(parts: &Arc<WorkspacePlugins>) -> Vec<serde_json::Value> {
        parts.refresh(None)
    }

    pub fn trust_plugin_detached(
        parts: &WorkspacePlugins,
        id: &str,
        source: &str,
    ) -> Result<Vec<serde_json::Value>, String> {
        let manifest = parts.selected(id, source)?;
        if !manifest
            .dir
            .starts_with(parts.paths.workspace_dir(&parts.root))
        {
            return Err("仅工作区插件需要授权".into());
        }
        let guard = PLUGIN_SETTINGS.lock().unwrap_or_else(|e| e.into_inner());
        let path = agent_plugin::trust_store_path(&parts.paths);
        let mut store = agent_plugin::TrustStore::load(&path);
        store.trust_content(id, &parts.root, &manifest);
        store.save(&path);
        drop(guard);
        Ok(parts.refresh(None))
    }

    pub fn set_plugin_enabled_detached(
        parts: &WorkspacePlugins,
        id: &str,
        source: &str,
        enabled: bool,
    ) -> Result<Vec<serde_json::Value>, String> {
        let manifest = parts.selected(id, source)?;
        let guard = PLUGIN_SETTINGS.lock().unwrap_or_else(|e| e.into_inner());
        let path = agent_plugin::disabled_store_path(&parts.paths);
        let mut store = agent_plugin::DisabledStore::load(&path);
        store.set_at(id, &manifest.dir, !enabled);
        store.save(&path);
        drop(guard);
        Ok(parts.refresh(None))
    }

    /// The `/` picker's plugin half — enabled plugins' declared slash
    /// commands, flattened for the composer (discovery order, manifest
    /// data — not the live connection, same contract as `status()`).
    pub fn plugin_commands(&self) -> Vec<serde_json::Value> {
        self.plugins
            .as_ref()
            .and_then(|p| p.snapshot())
            .map(|m| {
                m.commands()
                    .into_iter()
                    .map(|c| {
                        serde_json::json!({
                            "name": c.name,
                            "qualified": c.qualified(),
                            "pluginId": c.plugin_id,
                            "description": c.description,
                            "action": c.action,
                        })
                    })
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default()
    }

    pub fn trust_plugin(&self, id: &str, source: &str) -> Result<Vec<serde_json::Value>, String> {
        Self::trust_plugin_detached(self.plugins.as_deref().ok_or("请先打开工作区")?, id, source)
    }

    pub fn set_plugin_enabled(
        &self,
        id: &str,
        source: &str,
        enabled: bool,
    ) -> Result<Vec<serde_json::Value>, String> {
        Self::set_plugin_enabled_detached(
            self.plugins.as_deref().ok_or("请先打开工作区")?,
            id,
            source,
            enabled,
        )
    }

    pub fn remove_plugin(
        workspace_root: &std::path::Path,
        id: &str,
        source: &str,
        paths: &AppPaths,
    ) -> Result<(), String> {
        let (path, _) = crate::plugins::selected_manifest(workspace_root, paths, id, source)?;
        let dir = path.parent().ok_or("插件目录异常")?;
        // Only the manifest belongs to this operation. An author may keep
        // sources, executables and unrelated files alongside it.
        std::fs::remove_file(&path).map_err(|e| e.to_string())?;
        #[cfg(unix)]
        std::fs::File::open(dir)
            .and_then(|f| f.sync_all())
            .map_err(|e| e.to_string())?;
        let _ = std::fs::remove_dir(dir); // empty directories only
        Ok(())
    }

    /// Discovered MCP/plugin manifests for the settings UI — reads
    /// `manifest.json` files under `~/.husk/config/{plugins,mcp}/` and
    /// `<repo>/.husk/{plugins,mcp}/`. Listing only: this never spawns a server.
    pub fn plugin_overview(&self) -> Vec<serde_json::Value> {
        Self::plugin_overview_detached(&self.workspace_root, &self.paths, self.plugins.as_deref())
    }

    pub fn plugin_overview_detached(
        root: &std::path::Path,
        paths: &AppPaths,
        plugins: Option<&WorkspacePlugins>,
    ) -> Vec<serde_json::Value> {
        let mgr = plugins.and_then(WorkspacePlugins::snapshot);
        let live = mgr.as_ref().map(|m| m.status()).unwrap_or_default();
        let disabled = agent_plugin::DisabledStore::load(&agent_plugin::disabled_store_path(paths));
        let mut out = Vec::new();
        for mpath in agent_plugin::discover(root, paths) {
            let Ok(text) = std::fs::read_to_string(&mpath) else {
                continue;
            };
            let Ok(mut m) = serde_json::from_str::<agent_plugin::PluginManifest>(&text) else {
                continue;
            };
            // `dir` is serde-skipped — refill it the way `load_all` does, or
            // `repoLocal`/`dir` below are computed off an empty path.
            m.dir = mpath.parent().map(|p| p.to_path_buf()).unwrap_or_default();
            let id = m.id.clone();
            let st = live
                .iter()
                .find(|row| row["id"] == id && row["dir"].as_str() == m.dir.to_str());
            let field = |k: &str| st.map(|v| v[k].clone()).unwrap_or(serde_json::Value::Null);
            let trusted = mgr
                .as_ref()
                .is_some_and(|manager| manager.trust.is_trusted_content(&id, root, &m));
            let enabled = !disabled.disabled_at(&id, &m.dir);
            let repo_local = m.dir.starts_with(paths.workspace_dir(root));
            // Declared slash commands — name + action, so a tool/wasm plugin
            // card can show what it contributes instead of only its hooks.
            let commands: Vec<serde_json::Value> = m
                .capabilities
                .commands
                .iter()
                .map(|c| {
                    serde_json::json!({
                        "name": c.name,
                        "qualified": format!("{id}:{}", c.name),
                        "description": c.description,
                        "action": c.action,
                    })
                })
                .collect();
            // A plugin that never loaded has no live status — and a
            // TRUST-REFUSED one lands in `errors`, where `status()` emits
            // `hooks: []`. Treat both as "fall back to the manifest" so the
            // card still shows the hooks that WOULD run.
            let hooks = match field("hooks") {
                live if live.as_array().map(|a| !a.is_empty()).unwrap_or(false) => live,
                _ => serde_json::json!(m
                    .capabilities
                    .hooks
                    .iter()
                    .map(|h| serde_json::json!({
                        "event": h.event,
                        "command": h
                            .run
                            .as_ref()
                            .map(|r| {
                                std::iter::once(r.command.clone())
                                    .chain(r.args.iter().cloned())
                                    .collect::<Vec<_>>()
                                    .join(" ")
                            })
                            .unwrap_or_default(),
                    }))
                    .collect::<Vec<_>>()),
            };
            let tools = match field("tools") {
                live if field("connected") == true => live,
                _ => serde_json::json!(m
                    .capabilities
                    .tools
                    .iter()
                    .map(|t| serde_json::json!(t.name))
                    .collect::<Vec<_>>()),
            };
            out.push(serde_json::json!({
                "id": id,
                "name": m.name,
                "version": m.version,
                // `null` for a pure plugin — `kind` only exists when there is
                // an `entry` for it to describe.
                "kind": m.kind.map(|k| match k {
                    agent_plugin::PluginKind::Mcp => "mcp",
                    agent_plugin::PluginKind::Wasm => "wasm",
                }),
                "entry": m.entry,
                // Live tool names when connected; manifest `capabilities.tools`
                // names otherwise (an unloaded wasm/declarative plugin still
                // shows what it exports).
                "tools": tools,
                "commands": m.capabilities.commands.len(),
                // Full declared command list — `commands` stays a count for
                // existing readers; the card renders names from this.
                "commandList": commands,
                "sandboxed": m.sandboxed,
                "dir": m.dir.to_string_lossy(),
                "connected": field("connected"),
                "serverVersion": field("serverVersion"),
                "error": field("error"),
                // Lifecycle hooks the plugin declares — live list when it
                // connected, the manifest's own declaration otherwise.
                "hooks": hooks,
                "trusted": trusted,
                "repoLocal": repo_local,
                // Persisted toggle intent — NOT the live `enabled` (which is
                // also false for load failures and trust refusals).
                "enabled": enabled,
            }));
        }
        out
    }
}
