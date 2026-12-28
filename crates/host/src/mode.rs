//! Agent mode — what the session is allowed to aim at, orthogonal to the
//! permission gate (which governs *how* tool calls get approved).
//!
//! | Mode    | Tools                                    | Turn ends when            |
//! |---------|------------------------------------------|---------------------------|
//! | `build` | full registry                            | model stops calling tools |
//! | `plan`  | readonly tools only                      | same — writes impossible  |
//! | `goal`  | full registry + `goal_*` contract tools  | `goal_complete` declared  |
//! | `office`| full registry + `office_*` document tools | model stops calling tools |

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AgentMode {
    #[default]
    Build,
    Plan,
    Goal,
    Office,
}

impl AgentMode {
    pub fn from_str(s: &str) -> Self {
        match s {
            husk_coding::MODE_PLAN => Self::Plan,
            husk_coding::MODE_GOAL => Self::Goal,
            "office" => Self::Office,
            _ => Self::Build,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Build => "build",
            Self::Plan => husk_coding::MODE_PLAN,
            Self::Goal => husk_coding::MODE_GOAL,
            Self::Office => "office",
        }
    }

    /// Stable objectives and restrictions apply even on a tool-free round.
    pub fn prompt_block(&self) -> &'static str {
        match self {
            Self::Build => crate::tool_text::PROMPTS.build.as_str(),
            Self::Plan => crate::tool_text::PROMPTS.plan.as_str(),
            Self::Goal => crate::tool_text::PROMPTS.goal.as_str(),
            Self::Office => crate::tool_text::PROMPTS.office.as_str(),
        }
    }

    /// Contract used in office mode when the external `officecli` binary is not
    /// installed on this machine and `office_*` tools are omitted from the schema.
    pub fn office_unavailable_prompt() -> &'static str {
        crate::tool_text::PROMPTS.office_unavailable.as_str()
    }
}
