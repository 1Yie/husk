use super::{AppConfig, ModelConfig};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Function {
    Browse,
    Reasoning,
    Execution,
    Dispatch,
}

impl Function {
    pub const ALL: [Self; 4] = [
        Self::Browse,
        Self::Reasoning,
        Self::Execution,
        Self::Dispatch,
    ];
}

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Target {
    pub provider: String,
    pub model: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolAccess {
    None,
    ReadOnly,
    Session,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RoleConfig {
    pub target: Target,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fallbacks: Vec<Target>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    pub tools: ToolAccess,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct OrchConfig {
    #[serde(deserialize_with = "read_roles")]
    pub roles: BTreeMap<Function, RoleConfig>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub delegation: bool,
}

fn read_roles<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<BTreeMap<Function, RoleConfig>, D::Error> {
    let mut roles = BTreeMap::<String, serde_json::Value>::deserialize(deserializer)?;
    roles.remove("perspective");
    roles
        .into_iter()
        .map(|(name, profile)| {
            let role = serde_json::from_value(name.into()).map_err(serde::de::Error::custom)?;
            let config = serde_json::from_value(profile).map_err(serde::de::Error::custom)?;
            Ok((role, config))
        })
        .collect()
}

impl Target {
    pub fn resolve(&self, app: &AppConfig) -> Result<ModelConfig, String> {
        let provider = app
            .providers
            .get(&self.provider)
            .filter(|p| !self.model.trim().is_empty() && p.find_model(&self.model).is_some())
            .ok_or_else(|| format!("编排器找不到模型 {}/{}", self.provider, self.model))?;
        let mut model = provider.model_opts(&self.model);
        let compat = provider.effective_compat(&self.model);
        if model.sampling_params.as_ref().is_some_and(|p| {
            [
                compat.max_tokens_field_name(),
                "model",
                "max_tokens",
                "max_completion_tokens",
                "max_output_tokens",
                "maxOutputTokens",
                "tools",
                "messages",
                "input",
                "n",
            ]
            .iter()
            .any(|k| p.get(k).is_some())
                || p.pointer("/generationConfig/maxOutputTokens").is_some()
        }) {
            return Err(format!(
                "编排器模型 {} 的采样参数覆盖了路由或输出限制",
                self.model
            ));
        }
        model.compat = Some(compat);
        Ok(model)
    }
}

impl RoleConfig {
    pub fn targets(&self) -> impl Iterator<Item = &Target> {
        std::iter::once(&self.target).chain(self.fallbacks.iter())
    }

    pub fn mapped_effort(&self, model: &ModelConfig) -> Result<Option<String>, String> {
        let Some(level) = self.effort.as_deref().filter(|l| *l != "off") else {
            return Ok(None);
        };
        if model.reasoning != Some(false) && super::THINKING_LEVELS.contains(&level) {
            if let Some(map) = &model.thinking_level_map {
                if let Some(Some(value)) = map
                    .get(level)
                    .filter(|v| v.as_ref().is_some_and(|s| !s.trim().is_empty()))
                {
                    return Ok(Some(value.clone()));
                }
            } else if model.reasoning == Some(true) {
                return Ok(Some(level.to_owned()));
            }
        }
        Err(format!("模型 {} 不支持推理等级 {level}", model.id))
    }
}

impl OrchConfig {
    pub fn validate(&self, app: &AppConfig) -> Result<(), String> {
        if self.delegation
            && !self
                .roles
                .get(&Function::Dispatch)
                .is_some_and(|r| r.tools == ToolAccess::Session)
        {
            return Err("独立委派需要调度角色的工具权限设为跟随会话".into());
        }
        for role in Function::ALL {
            let cfg = self
                .roles
                .get(&role)
                .ok_or_else(|| format!("编排器缺少 {role:?} 配置"))?;
            let mut seen = BTreeSet::new();
            for target in cfg.targets() {
                if !seen.insert(target) {
                    return Err(format!("{role:?} 包含重复模型"));
                }
                let m = target.resolve(app)?;
                if m.context_window == Some(0) || m.max_tokens == Some(0) {
                    return Err(format!("{role:?} 的模型窗口或输出上限无效"));
                }
                if cfg.mapped_effort(&m)?.is_some()
                    && app.providers[&target.provider]
                        .effective_compat(&target.model)
                        .supports_reasoning_effort
                        == Some(false)
                {
                    return Err(format!("模型 {} 的提供商已禁用推理等级", target.model));
                }
            }
        }
        Ok(())
    }
}
