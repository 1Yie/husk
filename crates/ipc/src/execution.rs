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
    CodeMode,
}

impl ExecutionStrategy {
    pub fn parse(value: &str) -> Result<Self> {
        match value {
            "react" => Ok(Self::React),
            "code_mode" => Ok(Self::CodeMode),
            _ => bail!("unknown execution_strategy: {value}"),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::React => "react",
            Self::CodeMode => "code_mode",
        }
    }
}
