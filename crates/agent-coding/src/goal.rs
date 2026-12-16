//! `goal_complete` / `goal_blocked` — the goal-mode control protocol.
//!
//! Lifecycle signals from the model to the harness, not observations or
//! mutations; registered only in the goal-mode registry. A declaration is the
//! model's claim, not harness verification: `goal_complete` ends the turn with
//! the stated result (`GoalState::Complete` is the seam for an acceptance stage),
//! `goal_blocked` ends it with the blocker as the report. `ToolError` and
//! `GoalBlocked` are different outcomes and must not be conflated.

use std::sync::{Arc, Mutex};

use futures::FutureExt;
use serde::Deserialize;

use agent_kernel::tools::registry::{schema_for, Args, ToolCtx, ToolError, ToolResult, ToolSpec};

/// The declared lifecycle state — the model's claim, not a verified fact.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GoalState {
    Running = 0,
    Complete = 1,
    Blocked = 2,
    Undeclared = 3,
    ValidationFailed = 4,
}

impl GoalState {
    pub fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::Complete,
            2 => Self::Blocked,
            3 => Self::Undeclared,
            4 => Self::ValidationFailed,
            _ => Self::Running,
        }
    }
}

/// The first accepted declaration carries the user-facing result.
#[derive(Debug, Clone)]
pub enum GoalSignal {
    Complete {
        summary: String,
        reported_evidence: Option<String>,
    },
    Blocked {
        reason: String,
    },
}

/// State and payload change under a single lock, including concurrent
/// declarations from one program. Only policy validation can reopen a goal.
pub struct GoalController {
    inner: Mutex<(GoalState, Option<GoalSignal>)>,
}

impl GoalController {
    pub fn new() -> Self {
        Self {
            inner: Mutex::new((GoalState::Running, None)),
        }
    }

    pub fn reset(&self) {
        *self.inner.lock().unwrap() = (GoalState::Running, None);
    }

    fn declare(&self, state: GoalState, signal: GoalSignal) -> bool {
        let mut current = self.inner.lock().unwrap();
        if current.0 != GoalState::Running {
            return false;
        }
        *current = (state, Some(signal));
        true
    }

    pub fn complete(&self, summary: String, reported_evidence: Option<String>) -> bool {
        self.declare(
            GoalState::Complete,
            GoalSignal::Complete {
                summary,
                reported_evidence,
            },
        )
    }

    pub fn blocked(&self, reason: String) -> bool {
        self.declare(GoalState::Blocked, GoalSignal::Blocked { reason })
    }

    pub(crate) fn finish_validation(&self, failed: bool) {
        let mut current = self.inner.lock().unwrap();
        if failed && current.0 == GoalState::Complete {
            *current = (GoalState::ValidationFailed, None);
        } else if current.0 == GoalState::Running {
            current.0 = GoalState::Undeclared;
        }
    }

    pub fn state(&self) -> GoalState {
        self.inner.lock().unwrap().0
    }

    pub fn outcome(&self) -> &'static str {
        match self.state() {
            GoalState::Complete => "goal_complete",
            GoalState::Blocked => "goal_blocked",
            GoalState::ValidationFailed => "goal_validation_failed",
            _ => "goal_undeclared",
        }
    }

    pub fn report(&self) -> Option<String> {
        let current = self.inner.lock().unwrap();
        match &*current {
            (GoalState::ValidationFailed, _) => Some("目标验收未通过，架构蓝图仍有错误。".into()),
            (GoalState::Undeclared, _) => Some("已达到目标提醒上限，尚未声明完成或阻塞。".into()),
            (
                _,
                Some(GoalSignal::Complete {
                    summary,
                    reported_evidence,
                }),
            ) => Some(match reported_evidence {
                Some(notes) => format!("{summary}\n\n{notes}"),
                None => summary.clone(),
            }),
            (_, Some(GoalSignal::Blocked { reason })) => Some(format!("目标受阻，{reason}")),
            _ => None,
        }
    }

    pub fn take_signal(&self) -> Option<GoalSignal> {
        self.inner.lock().unwrap().1.take()
    }
}

impl Default for GoalController {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct GoalCompleteArgs {
    /// What was achieved — becomes the turn's final report.
    summary: String,
    /// Model-REPORTED acceptance notes: the checks you ran and their
    /// outcomes (tests passed, build green). Declared, not verified.
    #[serde(default)]
    reported_evidence: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct GoalBlockedArgs {
    /// The concrete blocker — the missing decision, broken dependency, or
    /// external action required. Becomes the turn's final report.
    reason: String,
}

pub fn spec_complete() -> ToolSpec {
    ToolSpec {
        name: "goal_complete",
        schema: schema_for::<GoalCompleteArgs>(
            "Declare the goal achieved — ends the turn. Only call this when the goal is \
             verifiably met; a declared completion IS the result the user sees.",
        ),
        readonly: true, // auto-allowed control signal, not a filesystem read
        class: agent_kernel::tools::registry::ToolClass::Control,
        network: false,
        staged: false,
        review: None,
        cancel_aware: false,
        exec: Arc::new(|args, ctx| exec_complete(args, ctx).boxed()),
    }
}

pub fn spec_blocked() -> ToolSpec {
    ToolSpec {
        name: "goal_blocked",
        schema: schema_for::<GoalBlockedArgs>(
            "Declare the goal unreachable — ends the turn with the blocker as the report. \
             Call when you cannot make progress without outside input.",
        ),
        readonly: true, // auto-allowed control signal
        class: agent_kernel::tools::registry::ToolClass::Control,
        network: false,
        staged: false,
        review: None,
        cancel_aware: false,
        exec: Arc::new(|args, ctx| exec_blocked(args, ctx).boxed()),
    }
}

async fn exec_complete(args: Args, ctx: Arc<ToolCtx>) -> Result<ToolResult, ToolError> {
    let parsed: GoalCompleteArgs =
        serde_json::from_value(args).map_err(|e| ToolError::Args(e.to_string()))?;
    // A control signal with an empty claim is meaningless — stricter than
    // ordinary tool args.
    let summary = parsed.summary.trim();
    if summary.is_empty() {
        return Err(ToolError::Args("summary must not be empty".into()));
    }
    let evidence = parsed
        .reported_evidence
        .map(|e| e.trim().to_string())
        .filter(|e| !e.is_empty());
    let goal = ctx.require::<GoalController>("goal control")?;
    if !goal.complete(summary.to_string(), evidence.clone()) {
        return Err(ToolError::Failed("goal already settled".into()));
    }
    let mut out = format!("✅ 目标已宣告完成\n{summary}");
    if let Some(ev) = evidence {
        out.push_str(&format!("\n\n验收依据（模型声明，未经验证）：\n{ev}"));
    }
    Ok(ToolResult::text(out))
}

async fn exec_blocked(args: Args, ctx: Arc<ToolCtx>) -> Result<ToolResult, ToolError> {
    let parsed: GoalBlockedArgs =
        serde_json::from_value(args).map_err(|e| ToolError::Args(e.to_string()))?;
    let reason = parsed.reason.trim();
    if reason.is_empty() {
        return Err(ToolError::Args("reason must not be empty".into()));
    }
    let goal = ctx.require::<GoalController>("goal control")?;
    if !goal.blocked(reason.to_string()) {
        return Err(ToolError::Failed("goal already settled".into()));
    }
    Ok(ToolResult::text(format!("⛔ 目标受阻\n{reason}")))
}
