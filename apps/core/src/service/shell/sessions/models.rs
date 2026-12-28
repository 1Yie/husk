//! Provider configuration views, protected key round trips and probes.
//! The window holds the model lock and verifies revisions around reads and writes.
use super::{Reply, SessionManager};

pub(super) fn info(
    mgr: &mut SessionManager,
    selected: i64,
    payload: Option<serde_json::Value>,
) -> Reply {
    let defaults = payload
        .as_ref()
        .and_then(|p| p.get("defaults"))
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let info = if defaults {
        mgr.default_model_info()
    } else {
        mgr.model_for_view(selected)
    };
    Ok(serde_json::to_value(&info).map_err(|e| e.to_string())?)
}

// The settings eye button reads only the selected provider's configured
// value. Keep the general config view masked and do not resolve handles.
pub(super) fn provider_api_key(
    payload: Option<serde_json::Value>,
    paths: &agent_paths::AppPaths,
) -> Reply {
    let provider = payload
        .as_ref()
        .and_then(|p| p.get("provider"))
        .and_then(|p| p.as_str())
        .ok_or("get_provider_api_key requires provider")?;
    let cfg = husk_llm::AppConfig::load(husk_host::profile::model_dir(&paths.config_dir), None)
        .map_err(|_| "无法读取模型配置".to_string())?;
    Ok(serde_json::Value::String(
        configured_provider_api_key(&cfg, provider)?.to_string(),
    ))
}

pub(super) fn config(
    mgr: &mut SessionManager,
    selected: i64,
    paths: &agent_paths::AppPaths,
) -> Reply {
    let path = husk_llm::AppConfig::default_path(husk_host::profile::model_dir(&paths.config_dir));
    // NORMALIZED view — `AppConfig::load` folds naked provider
    // maps + camelCase aliases into the canonical shape. A file that
    // fails to parse is reported as `load_error` and the editor stays
    // read-only — it must not look empty, or the next save would
    // replace the user's file with a blank document.
    let cfg_dir = husk_host::profile::model_dir(&paths.config_dir);
    let (cfg, load_error) = match husk_llm::AppConfig::load(cfg_dir, None) {
        Ok(c) => (c, None),
        Err(e) => (husk_llm::AppConfig::default(), Some(e.to_string())),
    };
    let mut config_val = serde_json::to_value(&cfg).unwrap_or_else(|_| serde_json::json!({}));
    mask_config_keys(&mut config_val);
    let model = mgr.model_for_view(selected);
    Ok(serde_json::json!({
        "path": path.to_string_lossy().to_string(),
        "config": config_val,
        "load_error": load_error,
        "permission_mode": model.active_permission_mode,
        "thinking_level": model.active_thinking_level,
    }))
}

pub(super) fn save(payload: Option<serde_json::Value>, paths: &agent_paths::AppPaths) -> Reply {
    let cfg_dir = husk_host::profile::model_dir(&paths.config_dir);
    let path = husk_llm::AppConfig::default_path(cfg_dir);
    let Some(val) = payload else {
        return Err("save_app_config requires payload".into());
    };
    // Masked keys come back as the mask; restore the stored key first
    // so an untouched provider keeps its secret. Read the file as it is
    // on disk now, not a cached copy.
    let mut val = val;
    let stored = husk_llm::AppConfig::load(cfg_dir, Some(&path)).unwrap_or_default();
    unmask_config_keys(&mut val, &stored);
    // Normalize BEFORE writing; `save_to` refuses to replace a file
    // that no longer parses and keeps a `.bak` of the previous one.
    let cfg = normalize_config_payload(&val)?;
    husk_llm::AppConfig::save_to(&path, &cfg).map_err(|e| e.to_string())?;
    // The owner broadcasts this committed revision to all workspaces.
    Ok(serde_json::json!({ "success": true }))
}

/// Turn a `save_app_config` payload into a config document.
///
/// Accepts the canonical `{providers:{…}}` shape or a naked provider map.
/// A payload that does not deserialize is an error — it must never fall
/// through to an empty document, because the caller writes whatever comes
/// back to disk.
fn normalize_config_payload(val: &serde_json::Value) -> Result<husk_llm::AppConfig, String> {
    let mut cfg = match serde_json::from_value::<husk_llm::AppConfig>(val.clone()) {
        Ok(c) if !c.providers.is_empty() => return validate_config_payload(c),
        Ok(c) => c,
        Err(e) => return Err(format!("config payload: {e}")),
    };
    if let Some(obj) = val.as_object() {
        for (k, v) in obj {
            if matches!(
                k.as_str(),
                "active_provider"
                    | "activeProvider"
                    | "active_model"
                    | "activeModel"
                    | "fallback_chain"
                    | "fallbackChain"
                    | "orch"
                    | "providers"
            ) {
                continue;
            }
            let p = serde_json::from_value::<husk_llm::ProviderConfig>(v.clone())
                .map_err(|e| format!("provider `{k}`: {e}"))?;
            cfg.providers.insert(k.clone(), p);
        }
    }
    if cfg.providers.is_empty() {
        return Err("config has no providers — refusing to write".into());
    }
    validate_config_payload(cfg)
}

fn validate_config_payload(cfg: husk_llm::AppConfig) -> Result<husk_llm::AppConfig, String> {
    if let Some(orch) = &cfg.orch {
        orch.validate(&cfg)?;
    }
    Ok(cfg)
}

/// Read the configured value for the settings reveal action. Env/keyring
/// references must stay references when the editor is saved.
fn configured_provider_api_key<'a>(
    config: &'a husk_llm::AppConfig,
    provider: &str,
) -> Result<&'a str, String> {
    config
        .providers
        .get(provider)
        .map(|p| p.api_key.as_str())
        .ok_or_else(|| "提供商不存在".to_string())
}

/// Placeholder in the masked config view. Submitting it means "keep the stored key".
const KEY_MASK: &str = "\u{2022}\u{2022}\u{2022}\u{2022}";

/// Mask every plaintext `api_key` in an outgoing config view. `env:` and
/// `keyring:` handles are not secrets and pass through so the user can see
/// where the key comes from; anything else is replaced by [`KEY_MASK`].
fn mask_config_keys(config: &mut serde_json::Value) {
    let Some(providers) = config.get_mut("providers").and_then(|p| p.as_object_mut()) else {
        return;
    };
    for provider in providers.values_mut() {
        if let Some(key) = provider.get_mut("api_key") {
            let is_handle = key
                .as_str()
                .map(|k| k.is_empty() || k.starts_with("env:") || k.starts_with("keyring:"))
                .unwrap_or(true);
            if !is_handle {
                *key = serde_json::Value::String(KEY_MASK.into());
            }
        }
    }
}

/// Undo [`mask_config_keys`] on an incoming payload: a provider whose key is
/// the mask keeps the key already stored for that provider id — or, for a
/// renamed provider, under the id named by its one-shot `renamed_from`
/// marker. The marker is stripped here, so it never reaches the file.
fn unmask_config_keys(payload: &mut serde_json::Value, stored: &husk_llm::AppConfig) {
    let Some(providers) = payload.get_mut("providers").and_then(|p| p.as_object_mut()) else {
        return;
    };
    for (id, provider) in providers.iter_mut() {
        let source = provider
            .as_object_mut()
            .and_then(|o| o.remove("renamed_from"))
            .and_then(|v| v.as_str().map(str::to_string))
            .unwrap_or_else(|| id.clone());
        let is_mask = provider
            .get("api_key")
            .and_then(|k| k.as_str())
            .map(|k| k == KEY_MASK)
            .unwrap_or(false);
        if is_mask {
            let kept = stored
                .providers
                .get(&source)
                .map(|p| p.api_key.clone())
                .unwrap_or_default();
            provider["api_key"] = serde_json::Value::String(kept);
        }
    }
}

fn parse_probe_payload(
    payload: Option<serde_json::Value>,
    stored: &husk_llm::AppConfig,
) -> Result<(husk_llm::ProviderConfig, String), String> {
    let val = payload.ok_or("test_provider_config requires payload")?;
    let model = val
        .get("model")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or("请填写要测试的模型 ID")?
        .to_string();
    let provider_id = val
        .get("provider_id")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let mut provider_val = val
        .get("provider")
        .cloned()
        .ok_or("test_provider_config requires payload.provider")?;
    let is_mask = provider_val
        .get("api_key")
        .or_else(|| provider_val.get("apiKey"))
        .and_then(|v| v.as_str())
        .is_some_and(|k| k == KEY_MASK);
    if is_mask {
        let kept = provider_id
            .and_then(|id| stored.providers.get(id))
            .map(|p| p.api_key.clone())
            .unwrap_or_default();
        if let Some(obj) = provider_val.as_object_mut() {
            obj.remove("apiKey");
            obj.insert("api_key".into(), serde_json::Value::String(kept));
        }
    }
    let provider: husk_llm::ProviderConfig =
        serde_json::from_value(provider_val).map_err(|e| format!("provider config: {e}"))?;
    Ok((provider, model))
}

pub(in crate::service::shell) async fn test_provider_config_op(
    payload: Option<serde_json::Value>,
    paths: &agent_paths::AppPaths,
) -> Result<serde_json::Value, String> {
    let cfg_dir = husk_host::profile::model_dir(&paths.config_dir);
    let stored = husk_llm::AppConfig::load(cfg_dir, None).unwrap_or_default();
    let (provider, model) = parse_probe_payload(payload, &stored)?;
    let result =
        husk_llm::probe::probe_provider(&provider, &model, husk_llm::probe::DEFAULT_PROBE_TIMEOUT)
            .await;
    serde_json::to_value(result).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_payload_orch_preserves_masked_keys_and_validates_all_targets() {
        let mut value = serde_json::json!({
            "active_provider":"p","active_model":"manual",
            "providers":{"p":{"kind":"openai_completions","base_url":"https://example.invalid","api_key":"fixture","models":["manual","shared"]}},
            "orch":{"strategy":"balanced","dynamic":true,"shared_context":true,"shared_workspace":true,"cache_aware":true,"compression":"relevant","max_iterations":40,
            "auto_validate":true,"recovery":true,"delegation":false,"termination":"on_completion","roles":{}}
        });
        for name in [
            "browse",
            "reasoning",
            "execution",
            "dispatch",
            "perspective",
        ] {
            value["orch"]["roles"][name] = serde_json::json!({"target":{"provider":"p","model":"shared"},"context_window":64000,"max_output_tokens":2048,"tools":"read_only","timeout_seconds":90,"retries":1});
        }
        let original = normalize_config_payload(&value).unwrap();
        mask_config_keys(&mut value);
        assert_eq!(value["providers"]["p"]["api_key"], KEY_MASK);
        value["orch"]["roles"]["execution"]["tools"] = serde_json::json!("session");
        unmask_config_keys(&mut value, &original);
        let loaded = normalize_config_payload(&value).unwrap();
        assert_eq!(loaded.providers["p"].api_key, "fixture");
        assert_eq!(loaded.active_model.as_deref(), Some("manual"));
        let orch = loaded.orch.unwrap();
        assert_eq!(orch.roles.len(), 4);
        let clean = serde_json::to_value(&orch).unwrap();
        assert_eq!(clean.as_object().unwrap().len(), 1);
        assert!(clean["roles"].get("perspective").is_none());
        assert_eq!(clean["roles"]["execution"]["tools"], "session");
        assert_eq!(clean["roles"]["execution"].as_object().unwrap().len(), 2);
        let mut missing = value.clone();
        missing["orch"]["roles"]
            .as_object_mut()
            .unwrap()
            .remove("browse");
        assert!(normalize_config_payload(&missing)
            .unwrap_err()
            .contains("Browse"));
        value["orch"]["roles"]["execution"]["target"]["provider"] = serde_json::json!("gone");
        assert!(normalize_config_payload(&value)
            .unwrap_err()
            .contains("gone"));
    }

    /// A field of the wrong type must surface as an error before a save.
    #[test]
    fn config_payload_type_error_is_reported_not_swallowed() {
        let bad = serde_json::json!({
            "providers": { "a": { "kind": "openai_completions", "base_url": "https://x",
                                  "models": [{ "id": "m", "context_window": 1.5 }] } }
        });
        let err = normalize_config_payload(&bad).expect_err("must not silently default");
        assert!(err.contains("config payload"), "{err}");
    }

    /// The general config view must not carry plaintext keys to the webview.
    /// Handles (`env:` / `keyring:`) are not secrets and stay visible.
    #[test]
    fn config_view_masks_plaintext_keys_only() {
        let mut view = serde_json::json!({
            "providers": {
                "plain": { "api_key": "sk-plaintext-LEAK-ME" },
                "envd": { "api_key": "env:OPENAI_API_KEY" },
                "kr": { "api_key": "keyring:husk/kr" },
                "none": { "api_key": "" }
            }
        });
        mask_config_keys(&mut view);
        let p = &view["providers"];
        assert_eq!(p["plain"]["api_key"], KEY_MASK);
        assert_eq!(p["envd"]["api_key"], "env:OPENAI_API_KEY");
        assert_eq!(p["kr"]["api_key"], "keyring:husk/kr");
        assert_eq!(p["none"]["api_key"], "");
        assert!(!view.to_string().contains("LEAK-ME"));
    }

    /// Saving the view back must not destroy the stored key: the mask means
    /// "unchanged", while a freshly typed key replaces it.
    #[test]
    fn mask_round_trip_keeps_stored_key() {
        let stored: husk_llm::AppConfig = serde_json::from_value(serde_json::json!({
            "providers": {
                "plain": { "kind": "openai_completions", "base_url": "https://x", "api_key": "sk-stored-123" },
                "other": { "kind": "openai_completions", "base_url": "https://y", "api_key": "sk-other-999" }
            }
        }))
        .unwrap();
        let mut payload = serde_json::json!({
            "providers": {
                "plain": { "api_key": KEY_MASK },
                "other": { "api_key": "sk-typed-new" }
            }
        });
        unmask_config_keys(&mut payload, &stored);
        assert_eq!(payload["providers"]["plain"]["api_key"], "sk-stored-123");
        assert_eq!(payload["providers"]["other"]["api_key"], "sk-typed-new");
    }

    /// A renamed provider still sends the mask; its key is stored under the
    /// OLD id, which the one-shot `renamed_from` marker names. The marker
    /// itself must not survive into the payload that gets written.
    #[test]
    fn renamed_provider_keeps_its_stored_key() {
        let stored: husk_llm::AppConfig = serde_json::from_value(serde_json::json!({
            "providers": {
                "deepseek": { "kind": "openai_completions", "base_url": "https://x", "api_key": "sk-renamed-original" }
            }
        }))
        .unwrap();
        let mut payload = serde_json::json!({
            "providers": {
                "DeepSeek": { "api_key": KEY_MASK, "renamed_from": "deepseek" }
            }
        });
        unmask_config_keys(&mut payload, &stored);
        let p = &payload["providers"]["DeepSeek"];
        assert_eq!(p["api_key"], "sk-renamed-original");
        assert!(p.get("renamed_from").is_none());
    }

    #[test]
    fn provider_api_key_reveal_reads_only_the_selected_configured_value() {
        let config: husk_llm::AppConfig = serde_json::from_value(serde_json::json!({
            "providers": {
                "plain": { "kind": "openai_completions", "base_url": "https://example.invalid", "api_key": "test-reveal-value" },
                "envd": { "kind": "openai_completions", "base_url": "https://example.invalid", "api_key": "env:HUSK_TEST_API_KEY" },
                "kr": { "kind": "openai_completions", "base_url": "https://example.invalid", "api_key": "keyring:husk/test" },
                "empty": { "kind": "openai_completions", "base_url": "https://example.invalid", "api_key": "" }
            }
        }))
        .unwrap();
        for (provider, expected) in [
            ("plain", "test-reveal-value"),
            ("envd", "env:HUSK_TEST_API_KEY"),
            ("kr", "keyring:husk/test"),
            ("empty", ""),
        ] {
            assert_eq!(
                configured_provider_api_key(&config, provider).unwrap(),
                expected
            );
        }
        assert!(configured_provider_api_key(&config, "missing").is_err());
        let mut view = serde_json::to_value(&config).unwrap();
        mask_config_keys(&mut view);
        assert_eq!(view["providers"]["plain"]["api_key"], KEY_MASK);
    }

    #[test]
    fn config_payload_naked_provider_map_is_accepted() {
        let naked = serde_json::json!({
            "deepseek": { "kind": "openai_completions", "base_url": "https://x" }
        });
        let cfg = normalize_config_payload(&naked).expect("naked map");
        assert!(cfg.providers.contains_key("deepseek"));
    }

    #[test]
    fn config_payload_without_providers_is_refused() {
        let empty = serde_json::json!({ "active_provider": "x" });
        assert!(normalize_config_payload(&empty).is_err());
    }

    #[test]
    fn probe_payload_unmasks_saved_provider_key_and_requires_model() {
        let stored: husk_llm::AppConfig = serde_json::from_value(serde_json::json!({
            "providers": {
                "openai": {
                    "kind": "openai_completions",
                    "base_url": "https://api.openai.com/v1",
                    "api_key": "sk-stored-secret"
                }
            }
        }))
        .unwrap();

        let (cfg, model) = parse_probe_payload(
            Some(serde_json::json!({
                "provider_id": "openai",
                "model": "gpt-4.1-mini",
                "provider": {
                    "kind": "openai_completions",
                    "base_url": "https://api.openai.com/v1",
                    "api_key": KEY_MASK
                }
            })),
            &stored,
        )
        .unwrap();
        assert_eq!(cfg.api_key, "sk-stored-secret");
        assert_eq!(model, "gpt-4.1-mini");

        assert!(parse_probe_payload(
            Some(serde_json::json!({
                "model": "   ",
                "provider": {
                    "kind": "openai_completions",
                    "base_url": "https://api.openai.com/v1"
                }
            })),
            &stored,
        )
        .is_err());
    }
}
