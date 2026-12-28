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

macro_rules! coding_contract {
    () => {
        "For requested code changes, inspect relevant current code first. Preserve unrelated work. \
         Prefer `fuzzy_patch` with unique verbatim context for local edits and `apply_patch` for file creation, moves or multi-file changes. \
         Run the narrowest meaningful check, diagnose failures and retry within scope. Verify unfamiliar APIs against real contracts. \
         Read-only analysis needs no build."
    };
}

impl AgentMode {
    pub fn from_str(s: &str) -> Self {
        match s {
            agent_coding::MODE_PLAN => Self::Plan,
            agent_coding::MODE_GOAL => Self::Goal,
            "office" => Self::Office,
            _ => Self::Build,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Build => "build",
            Self::Plan => agent_coding::MODE_PLAN,
            Self::Goal => agent_coding::MODE_GOAL,
            Self::Office => "office",
        }
    }

    /// Complete contract rendered into each foreground request's live state —
    /// the model needs its current mode's instructions, not just a tool schema
    /// or the mode it had when the session was born.
    pub fn prompt_block(&self) -> &'static str {
        match self {
            Self::Build => concat!("Mode: build — software engineering and workspace tasks. ", coding_contract!()),
            Self::Plan => "Mode: plan — READ-ONLY. Inspect, search and reason without writes or mutating commands. \
                Answer direct questions in prose. For a planning deliverable, call `submit_plan` ONCE with a summary, \
                ordered steps (title, detail, files), verification and risks. The user reviews the plan before implementation.",
            Self::Goal => concat!(
                "Mode: goal — first confirm the objective and verifiable success criteria via `ask_question`. \
                 After confirmation work autonomously. Verify before calling `goal_complete` with evidence, \
                 or call `goal_blocked` with the specific blocker. The declaration is the final report. ",
                coding_contract!()
            ),
            Self::Office => "Mode: office — produce real Word (.docx), Excel (.xlsx) or PowerPoint (.pptx) files. \
                Before document work load format rules via `office_skill` (word/pptx/excel), and load any installed `officecli` skill if listed. \
                PPT means .pptx unless HTML/web slides are explicitly requested. \
                Use typed `office_*` tools (`officecli`) directly, `office_help` for properties and `office_exec` only for verbs without a dedicated tool. \
                Reserve shell tools for supporting work such as data prep or conversion. \
                Place each deliverable in <slug>/ and resources in <slug>/assets/, never loose at the workspace root. \
                Inspect images with `view_image` before embedding. Group each slide, card row or table block in one atomic `office_batch`. \
                Writes persist directly. Validate once with `office_validate` and `office_view` (`mode: \"issues\"`), fix blocking issues, and report actual saved paths.",
        }
    }

    /// Contract used in office mode when the external `officecli` binary is not
    /// installed on this machine and `office_*` tools are omitted from the schema.
    pub fn office_unavailable_prompt() -> &'static str {
        "Mode: office — `officecli` is not installed on this machine, so `office_*` document tools are unavailable. \
         Do not attempt to call `office_*` tools. Inform the user clearly if native .docx/.xlsx/.pptx editing via `officecli` is needed, \
         or complete tasks that only require available workspace, browser, shell or asset tools (`image_search`, `web_download`, `view_image`). \
         Place any generated deliverables in <slug>/ and assets in <slug>/assets/, and report actual saved paths."
    }
}
