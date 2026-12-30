//! Profile-wide settings are edited by independent windows. A stale editor
//! must never overwrite a later commit or attach a grant to a new selection.
use super::*;
use sha2::{Digest, Sha256};

pub(super) fn revision(paths: &agent_paths::AppPaths) -> Result<String, String> {
    let path = husk_llm::AppConfig::default_path(husk_host::profile::model_dir(&paths.config_dir));
    let data = match fs::read(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok("missing".into()),
        Err(e) => return Err(e.to_string()),
        Ok(data) => data,
    };
    Ok(hex(&data))
}

fn hex(data: &[u8]) -> String {
    Sha256::digest(data)
        .iter()
        .map(|v| format!("{v:02x}"))
        .collect()
}

impl Window {
    pub(super) fn prepare_edit(
        &self,
        core: &Service,
        sel: &Selection,
        op: &str,
        args: &Value,
    ) -> Result<Vec<Arc<Core>>, String> {
        const STALE: &str = "窗口、会话或插件已变化，请刷新后重新编辑";
        if args["grantTarget"] != self.grant_target(sel) {
            return Err(STALE.into());
        }
        let Some(source) = args.get("source") else {
            if matches!(op, "remove_mcp" | "plugin_uninstall" | "plugin_settings")
                || args.get("epoch").is_some()
                || args.get("revision").is_some()
            {
                return Err(STALE.into());
            }
            // Creation uses persist_noclobber and grants no trust.
            return Ok(Vec::new());
        };
        let source = source.as_str().ok_or(STALE)?;
        let row = self
            .inventory(core, sel)?
            .into_iter()
            .find(|p| p["dir"] == source)
            .filter(|p| {
                p["id"] == args["id"]
                    && p["epoch"] == args["epoch"]
                    && p["revision"] == args["revision"]
            })
            .ok_or(STALE)?;
        if matches!(
            op,
            "plugin_install" | "plugin_uninstall" | "plugin_settings"
        ) && row["package"] != true
        {
            return Err("请在设置的连接器页面管理 MCP 服务".into());
        }
        if matches!(op, "remove_mcp" | "add_mcp") && row["package"] == true {
            return Err("请在插件页面管理此插件".into());
        }
        if row["oneShotInFlight"] == true {
            return Err("请先结束调用或撤销单次授权".into());
        }
        if row["inUseElsewhere"] == true {
            return Err("此插件由其他窗口或会话使用".into());
        }
        let mut affected: Vec<_> = sel.project.iter().cloned().collect();
        if row["repoLocal"] != true {
            for (_, other) in core.workspaces()? {
                if sel
                    .project
                    .as_ref()
                    .is_some_and(|project| Arc::ptr_eq(project, &other))
                {
                    continue;
                }
                if other.host.connector_borrowed(source) {
                    return Err("另一个工作区仍在使用此插件，请先撤销临时授权".into());
                }
                affected.push(other);
            }
        }
        Ok(affected)
    }
    pub(super) fn inventory(&self, core: &Service, sel: &Selection) -> Result<Vec<Value>, String> {
        if let Some(project) = &sel.project {
            return self.plugin_rows(sel, project);
        }
        let mut rows = WorkspaceCore::global_plugins(&core.paths);
        let target = self.grant_target(sel);
        for row in &mut rows {
            row["grantTarget"] = json!(target);
        }
        Ok(rows)
    }
    pub(super) fn grant_target(&self, selection: &Selection) -> String {
        hex(format!("{}:{}", self.key, selection.revision).as_bytes())
    }
    pub(super) fn plugin_rows(
        &self,
        sel: &Selection,
        project: &Core,
    ) -> Result<Vec<Value>, String> {
        let instance = sel.view.as_ref().map_or(0, |v| v.instance());
        let mut rows = project.host.plugin_overview(Some(&self.key), instance)?;
        let token = self.grant_target(sel);
        for row in &mut rows {
            row["grantTarget"] = json!(token);
        }
        Ok(rows)
    }
}

impl Service {
    pub(super) fn refresh_models(&self) {
        self.for_each_manager(|manager| manager.reload_after_save());
    }
    fn for_each_manager(&self, mut update: impl FnMut(&mut SessionManager)) {
        // Clone the handles first. Do not hold either registry across a
        // project startup, disk reads or per-actor notifications.
        let projects = self
            .projects
            .lock()
            .unwrap()
            .values()
            .cloned()
            .collect::<Vec<_>>();
        let windows = self
            .windows
            .entries
            .lock()
            .unwrap()
            .values()
            .filter_map(Weak::upgrade)
            .collect::<Vec<_>>();
        let mut managers = Vec::new();
        for slot in projects {
            if let Some(project) = slot.lock().unwrap().as_ref() {
                managers.push(project.host.desktop_manager());
            }
        }
        for window in windows {
            let selected = window.selection.lock().unwrap().clone();
            if selected.project.is_none() {
                managers.push(selected.manager.clone());
            }
        }
        for manager in managers {
            if let Ok(mut manager) = manager.lock() {
                update(&mut manager);
            }
        }
    }
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Preferences {
    script_tool_enabled: Option<bool>,
    permission_mode: Option<String>,
    agent_mode: Option<String>,
    thinking_level: Option<String>,
    active_provider: Option<String>,
    active_model: Option<String>,
    subagent_provider: Option<String>,
    subagent_model: Option<String>,
    subagent_thinking_level: Option<String>,
    default_workspace_mode: Option<String>,
    compact_at: Option<f32>,
    approval_timeout_secs: Option<u64>,
    question_timeout_secs: Option<u64>,
    memory_enabled: Option<bool>,
    memory_distill: Option<bool>,
    semantic_recall: Option<bool>,
    desktop_notifications: Option<bool>,
    notification_sound: Option<bool>,
}

impl Service {
    pub(super) fn update_defaults(
        &self,
        manager: &Mutex<SessionManager>,
        args: Value,
    ) -> Result<Value, String> {
        use husk_host::{prefs, sandbox_prefs};
        let limits = sandbox_prefs::parse_patch(&args)?;
        let mut patch: Preferences =
            serde_json::from_value(args.clone()).map_err(|e| e.to_string())?;
        if let Some(value) = patch.permission_mode.as_mut() {
            *value = prefs::parse_permission_mode(value)?.as_str().to_string();
        }
        if patch
            .default_workspace_mode
            .as_deref()
            .is_some_and(|v| !matches!(v, "last" | "office" | "build"))
            || patch
                .agent_mode
                .as_deref()
                .is_some_and(|v| !matches!(v, "build" | "plan" | "goal"))
        {
            return Err("无效的启动或代理模式".into());
        }
        let active = args.get("active_provider").is_some() || args.get("active_model").is_some();
        let subagent =
            args.get("subagent_provider").is_some() || args.get("subagent_model").is_some();
        let text = |v: Option<String>| v.filter(|s| !s.trim().is_empty());
        let mut committed = None;
        let mut semantic_changed = false;
        prefs::update_defaults(|p| {
            let previous = p.memory_enabled && p.semantic_recall;
            if let Some(lim) = limits {
                sandbox_prefs::merge_patch(p, &args, lim);
            }
            if let Some(enabled) = patch.script_tool_enabled {
                p.script_tool_enabled = enabled;
            }
            if let Some(mode) = patch.permission_mode {
                p.permission_mode = mode;
            }
            if let Some(mode) = patch.agent_mode {
                p.agent_mode = mode;
            }
            if let Some(mode) = patch.default_workspace_mode {
                p.default_workspace_mode = mode;
            }
            if let Some(level) = patch.thinking_level {
                p.thinking_level = text(Some(level));
            }
            if let Some(value) = patch.compact_at {
                p.compact_at = value.clamp(0.5, 0.95);
            }
            if let Some(v) = patch.approval_timeout_secs {
                p.approval_timeout_secs = v;
            }
            if let Some(v) = patch.question_timeout_secs {
                p.question_timeout_secs = v;
            }
            if let Some(v) = patch.memory_enabled {
                p.memory_enabled = v;
            }
            if let Some(v) = patch.memory_distill {
                p.memory_distill = v;
            }
            if let Some(v) = patch.semantic_recall {
                p.semantic_recall = v;
            }
            if let Some(v) = patch.desktop_notifications {
                p.desktop_notifications = v;
            }
            if let Some(v) = patch.notification_sound {
                p.notification_sound = v;
            }
            if active {
                (p.active_provider, p.active_model) = text(patch.active_provider)
                    .zip(text(patch.active_model))
                    .unzip();
            }
            if subagent {
                (p.subagent_provider, p.subagent_model) = text(patch.subagent_provider)
                    .zip(text(patch.subagent_model))
                    .unzip();
            }
            if args.get("subagent_thinking_level").is_some() {
                p.subagent_thinking_level = text(patch.subagent_thinking_level);
            }
            semantic_changed = previous != (p.memory_enabled && p.semantic_recall);
            committed = Some(p.clone());
        })
        .map_err(|e| e.to_string())?;
        let saved = committed.ok_or("未保存偏好设置")?;
        sandbox_prefs::set(sandbox_prefs::stored_limits(&saved));
        if semantic_changed {
            husk_context::memory::semantic::set_enabled(
                saved.memory_enabled && saved.semantic_recall,
                self.paths.data_dir.join("models"),
            );
        }
        self.for_each_manager(|m| m.publish_defaults(&saved));
        self.windows
            .events
            .send(Arc::new(json!({"control":"settings"})));

        // Reset overrides only in the editing workspace, leaving the existing
        // session's current mode and other workspaces' choices untouched.
        let permission = args["permission_mode"].is_string();
        let thinking = args["thinking_level"].is_string();
        let agent = args["agent_mode"].is_string();
        if active || permission || thinking || agent {
            let store = manager.lock().map_err(|e| e.to_string())?.active_store();
            if let Some(store) = store {
                store
                    .update_prefs(|ws| {
                        if active {
                            ws.provider = None;
                            ws.model = None;
                        }
                        if permission {
                            ws.permission_mode = None;
                        }
                        if thinking {
                            ws.thinking_level = None;
                        }
                        if agent {
                            ws.agent_mode = None;
                        }
                    })
                    .map_err(|e| format!("已保存全局偏好，未能清除工作区覆盖设置。{e}"))?;
            }
        }
        Ok(json!({"success":true}))
    }
}
