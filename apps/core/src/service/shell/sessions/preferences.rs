//! Onboarding, default agent preferences, appearance and sandbox status.
use super::{Mutex, Reply, SessionManager};

pub(super) fn onboarding(state: &Mutex<SessionManager>, paths: &agent_paths::AppPaths) -> Reply {
    let model_configured = state
        .lock()
        .map_err(|e| e.to_string())?
        .model_info()
        .configured;
    let cfg_dir = husk_host::profile::model_dir(&paths.config_dir);
    let has_config_file = husk_host::prefs::config_file_exists(cfg_dir);
    let config_load_error = husk_llm::AppConfig::load(cfg_dir, None)
        .err()
        .map(|e| e.to_string());
    let has_workspaces = !husk_host::prefs::load_recent_workspaces().is_empty()
        || !husk_host::prefs::known_workspaces().is_empty();
    let onboarding = husk_host::prefs::load_onboarding_state();
    let should_show = husk_host::prefs::should_auto_show_onboarding(
        &onboarding,
        has_config_file,
        model_configured,
        has_workspaces,
    );
    Ok(serde_json::json!({
        "status": onboarding.status,
        "version": onboarding.version,
        "should_show": should_show,
        "model_configured": model_configured,
        "config_load_error": config_load_error,
    }))
}

pub(super) fn set_onboarding(payload: Option<serde_json::Value>) -> Reply {
    let status: husk_host::prefs::OnboardingStatus = payload
        .as_ref()
        .and_then(|p| p.get("status"))
        .ok_or_else(|| "set_onboarding_state requires payload.status".to_string())
        .and_then(|v| serde_json::from_value(v.clone()).map_err(|e| e.to_string()))?;
    let next = husk_host::prefs::OnboardingState {
        status,
        version: husk_host::prefs::CURRENT_ONBOARDING_VERSION,
    };
    husk_host::prefs::save_onboarding_state(&next).map_err(|e| e.to_string())?;
    serde_json::to_value(next).map_err(|e| e.to_string())
}

// Read a single consistent snapshot, including changes made by other windows.
pub(super) fn defaults() -> Reply {
    let saved = husk_host::prefs::checked_defaults().map_err(|e| e.to_string())?;
    let lim = husk_host::sandbox_prefs::stored_limits(&saved);
    Ok(serde_json::json!({
        "script_tool_enabled": saved.script_tool_enabled,
        "permission_mode": saved.permission_mode,
        "permission_modes": husk_host::prefs::permission_modes(),
        "thinking_level": saved.thinking_level,
        "agent_mode": saved.agent_mode,
        "default_workspace_mode": saved.default_workspace_mode,
        "compact_at": saved.compact_at,
        "approval_timeout_secs": saved.approval_timeout_secs,
        "question_timeout_secs": saved.question_timeout_secs,
        "active_provider": saved.active_provider,
        "active_model": saved.active_model,
        "subagent_provider": saved.subagent_provider,
        "subagent_model": saved.subagent_model,
        "subagent_thinking_level": saved.subagent_thinking_level,
        "memory_enabled": saved.memory_enabled,
        "memory_distill": saved.memory_distill,
        "semantic_recall": saved.semantic_recall,
        "desktop_notifications": saved.desktop_notifications,
        "notification_sound": saved.notification_sound,
        "sandbox_enabled": lim.enabled(),
        "sandbox_network": lim.network_label(),
        "sandbox_max_memory_mb": lim.max_memory_mb,
        "sandbox_max_processes": lim.max_processes,
        "sandbox_allowed_domains": lim.allowed_domains,
        "sandbox_denied_domains": lim.denied_domains,
    }))
}

// Appearance — the settings window's theme/accent/font choices,
// persisted next to `default_preferences.json`. Both windows read
// this at boot; a write from the settings window lands on the next
// main-window load.
pub(super) fn appearance() -> Reply {
    let s = husk_host::prefs::load_appearance_settings();
    Ok(serde_json::to_value(&s).map_err(|e| e.to_string())?)
}

pub(super) fn set_appearance(payload: Option<serde_json::Value>) -> Reply {
    let p = payload.ok_or("set_appearance needs payload")?;
    let cur = husk_host::prefs::load_appearance_settings();
    let s = merge_appearance_settings(&cur, &p)?;
    husk_host::prefs::save_appearance_settings(&s).map_err(|e| e.to_string())?;
    husk_host::prefs::set_reply_display(s.reply_display);
    Ok(serde_json::json!({ "success": true }))
}

pub(super) fn sandbox() -> Reply {
    let backend = husk_host::sandbox_prefs::detected();
    let caps = backend.capabilities();
    Ok(serde_json::json!({
        "backend": backend.id(),
        "tier": format!("{:?}", backend.tier()),
        "is_fallback": !caps.filesystem || !caps.network,
        "filesystem": caps.filesystem,
        "network": caps.network,
        "command_limits": backend.supports_command_limits(),
    }))
}

fn merge_appearance_settings(
    current: &husk_host::prefs::AppearanceSettings,
    patch: &serde_json::Value,
) -> Result<husk_host::prefs::AppearanceSettings, String> {
    let value = serde_json::to_value(current).unwrap_or_else(|_| serde_json::json!({}));
    let mut fields = match value {
        serde_json::Value::Object(fields) => fields,
        _ => serde_json::Map::new(),
    };
    if let Some(patch) = patch.as_object() {
        for (key, value) in patch {
            if let Some(current) = fields.get_mut(key) {
                *current = value.clone();
            }
        }
    }
    serde_json::from_value(serde_json::Value::Object(fields)).map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    #[test]
    fn appearance_patch_saves_strip_order_and_hidden_modules() {
        let current = husk_host::prefs::AppearanceSettings {
            theme_mode: "dark".into(),
            currency: "cny".into(),
            ..Default::default()
        };
        let patch = serde_json::json!({
            "status_strip": {
                "items": ["context", "tokens", "git", "retired-module"],
                "hidden": ["git"]
            }
        });
        let merged = super::merge_appearance_settings(&current, &patch).unwrap();
        assert_eq!(merged.theme_mode, "dark");
        assert_eq!(merged.currency, "cny");
        let encoded = serde_json::to_value(&merged).unwrap();
        assert_eq!(encoded["status_strip"], patch["status_strip"]);
        let reloaded: husk_host::prefs::AppearanceSettings =
            serde_json::from_value(encoded).unwrap();
        assert_eq!(reloaded.status_strip, merged.status_strip);
    }

    #[test]
    fn appearance_patch_preserves_layout_and_rejects_invalid_strip_values() {
        let layout = husk_host::prefs::StatusStripSettings {
            items: vec!["tokens".into(), "git".into()],
            hidden: vec!["git".into()],
        };
        let current = husk_host::prefs::AppearanceSettings {
            status_strip: Some(layout.clone()),
            ..Default::default()
        };
        let merged =
            super::merge_appearance_settings(&current, &serde_json::json!({"theme_mode": "dark"}))
                .unwrap();
        assert_eq!(merged.theme_mode, "dark");
        assert_eq!(merged.status_strip, Some(layout));
        assert!(super::merge_appearance_settings(
            &current,
            &serde_json::json!({"status_strip": {"items": 5}}),
        )
        .is_err());
    }
}
