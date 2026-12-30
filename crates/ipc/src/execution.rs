//! Runtime installation remains private to Core.
use anyhow::{bail, Result};

#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UserPublicationDecision {
    Publish,
    Discard,
}

/// Legacy settings and IPC names for enabling the additional `codemode` tool.
/// Both values keep the ordinary ReAct loop and direct tools.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExecutionStrategy {
    React,
    // Older desktop clients validate the legacy IPC spelling exactly.
    #[serde(alias = "codemode")]
    CodeMode,
}

impl ExecutionStrategy {
    pub fn from_script_tool(enabled: bool) -> Self {
        if enabled {
            Self::CodeMode
        } else {
            Self::React
        }
    }

    pub fn script_tool_enabled(self) -> bool {
        self == Self::CodeMode
    }

    pub fn parse(value: &str) -> Result<Self> {
        match value {
            "react" => Ok(Self::React),
            "codemode" | "code_mode" => Ok(Self::CodeMode),
            _ => bail!("unknown execution_strategy: {value}"),
        }
    }

    /// Canonical value for persisted session settings.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::React => "react",
            Self::CodeMode => "codemode",
        }
    }
}

#[test]
fn old_and_current_settings_select_one_script_tool() {
    for id in ["code_mode", "codemode"] {
        let strategy = ExecutionStrategy::parse(id).unwrap();
        assert!(strategy.script_tool_enabled());
        assert_eq!(strategy.as_str(), "codemode");
        assert_eq!(
            serde_json::from_value::<ExecutionStrategy>(id.into()).unwrap(),
            strategy
        );
        assert_eq!(serde_json::to_value(strategy).unwrap(), "code_mode");
    }
}
