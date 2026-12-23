//! The coding product's turn policy — what happens when a model round goes
//! quiet. Implements [`agent_kernel::turn_policy::TurnPolicy`], so the engine
//! loop never names this type; the host installs it at spawn
//! and hands [`coding_policy_factory`] to the subagent
//! spawner for children.

use std::sync::Arc;

use agent_capabilities::WorkspaceCtx;
use agent_ipc::UiEvent;
use agent_kernel::tools::registry::ToolCtx;
use agent_kernel::turn_policy::{Effect, TurnPolicy, Verdict};
use agent_llm_core::ChatMessage;

pub struct CodingPolicy {
    /// The session's goal/plan signal, as installed in the context's
    /// extension slots. `None` in contexts that carry no contract tools —
    /// the matching contract then stays silent instead of assuming.
    goal: Option<std::sync::Arc<crate::goal::GoalController>>,
    plan: Option<std::sync::Arc<crate::plan::PlanController>>,
    state: std::sync::Mutex<TurnCounters>,
}

/// Nudge texts and caps. They are the product's contract with the model.
const MAX_GOAL_FOLLOWUPS: usize = 8;
const MAX_PLAN_FOLLOWUPS: usize = 1;

/// Hard cap on `computer` calls in one turn. A session grant removes the
/// per-call prompt, so this is what bounds a runaway or injected loop of
/// synthetic input; the model is told to stop and report instead.
const MAX_COMPUTER_ACTIONS_PER_TURN: usize = 60;

#[derive(Default)]
struct TurnCounters {
    goal_followups: usize,
    plan_followups: usize,
    computer_actions: usize,
}

impl CodingPolicy {
    /// Build from this context's own contract controllers.
    pub fn from_ctx(ctx: &ToolCtx) -> Self {
        Self {
            goal: ctx.ext.get::<crate::goal::GoalController>(),
            plan: ctx.ext.get::<crate::plan::PlanController>(),
            state: std::sync::Mutex::new(TurnCounters::default()),
        }
    }

    /// Whether both contract controllers were found in the context. A host that
    /// assembles the coding product asserts this: `from_ctx` before
    /// [`crate::install_contract`] silently yields a policy whose plan/goal
    /// contracts never fire.
    pub fn has_contract(&self) -> bool {
        self.goal.is_some() && self.plan.is_some()
    }

    fn plan_submitted(&self) -> bool {
        self.plan
            .as_ref()
            .is_some_and(|p| p.state() == crate::plan::PlanState::Submitted)
    }

    fn goal_running(&self) -> bool {
        self.goal
            .as_ref()
            .is_some_and(|g| g.state() == crate::goal::GoalState::Running)
    }
}

/// Host capability checked when building each foreground request.
pub struct BrowserAvailable(pub Box<dyn Fn() -> bool + Send + Sync>);

#[async_trait::async_trait]
impl TurnPolicy for CodingPolicy {
    fn advertise_tool(&self, ctx: &ToolCtx, name: &str) -> bool {
        if ctx
            .ext
            .get::<crate::control::ControlScope>()
            .is_some_and(|scope| scope.check(name, false).is_err())
        {
            return false;
        }
        match name {
            _ if name.starts_with("browser_") => {
                ctx.depth == 0
                    && ctx
                        .ext
                        .get::<BrowserAvailable>()
                        .is_some_and(|available| (available.0)())
            }
            "memory_search" | "remember" => {
                ctx.depth == 0
                    && ctx
                        .ext
                        .get::<crate::remember::MemoryHandle>()
                        .and_then(|h| h.get())
                        .is_some()
            }
            _ => true,
        }
    }

    fn begin_turn(&self) {
        *self.state.lock().unwrap() = TurnCounters::default();
        if let Some(g) = &self.goal {
            g.reset();
        }
        if let Some(p) = &self.plan {
            p.reset();
        }
    }

    fn terminal_report(&self, mode: &str) -> Option<String> {
        if mode != crate::MODE_GOAL {
            return None;
        }
        self.goal.as_ref()?.report()
    }

    async fn before_dispatch(
        &self,
        ctx: &ToolCtx,
        tool: &str,
        _is_readonly: bool,
    ) -> Option<String> {
        if let Err(error) = ctx.root() {
            return Some(error.to_string());
        }
        let tracker = ctx.ext.get::<crate::tracker::WriteTracker>();
        if agent_kernel::invocation_scope::is_invocation_scoped(ctx) && tracker.is_none() {
            return Some("execution scope requires its own write tracker".into());
        }
        if tool == "computer" {
            let mut state = self.state.lock().unwrap();
            state.computer_actions += 1;
            if state.computer_actions > MAX_COMPUTER_ACTIONS_PER_TURN {
                return Some(format!(
                    "computer action limit reached ({MAX_COMPUTER_ACTIONS_PER_TURN} per turn) — \
                         stop driving the desktop and report progress to the user"
                ));
            }
        }
        None
    }

    async fn on_quiet_round(&self, view: &dyn agent_kernel::turn_policy::TurnView) -> Verdict {
        let mode = view.mode();
        // A wake-up turn was opened by host notices, not by the user: nobody
        // asked for work here, so the contracts that push it — submit a plan,
        // advance the goal — stay out.
        let asked = !view.is_notice_turn();

        // Plan contract — a working turn that did tool work but never submitted
        // gets ONE nudge, so a plain question cannot be pushed twice.
        {
            let mut state = self.state.lock().unwrap();
            if asked
                && mode == crate::MODE_PLAN
                && view.did_tool_work()
                && !self.plan_submitted()
                && state.plan_followups < MAX_PLAN_FOLLOWUPS
            {
                state.plan_followups += 1;
                return Verdict::Nudge {
                    hidden: "若方案已成型，请调用 `submit_plan` 提交结构化计划（summary/steps/verification/risks）；若本轮只是回答问题、没有方案要交付，直接结束即可。".into(),
                };
            }

            // Goal contract — in goal mode going quiet undeclared is not a finish.
            if asked
                && mode == crate::MODE_GOAL
                && self.goal_running()
                && state.goal_followups < MAX_GOAL_FOLLOWUPS
            {
                state.goal_followups += 1;
                return Verdict::Nudge {
                    hidden:
                        "目标尚未宣告完成 — 继续推进；确实无法前进时调用 `goal_blocked` 说明阻塞。"
                            .into(),
                };
            }
        }

        if asked && mode == crate::MODE_GOAL {
            if let Some(goal) = &self.goal {
                goal.finish_turn();
            }
        }
        let before_final: Vec<Effect> = if mode == crate::MODE_PLAN && self.plan_submitted() {
            self.plan
                .as_ref()
                .and_then(|p| p.take_signal())
                .map(|card| {
                    let plan = serde_json::to_string(&card).unwrap_or_default();
                    Effect {
                        history: Some(ChatMessage::card("plan", plan.clone())),
                        ui: Some(UiEvent::Custom {
                            kind: "plan_submitted".into(),
                            payload: serde_json::json!({ "plan": plan }),
                        }),
                    }
                })
                .into_iter()
                .collect()
        } else {
            Vec::new()
        };
        Verdict::Finish {
            before_final,
            after_final: Vec::new(),
        }
    }
}

/// Install the child's own contract controllers, tracker and observation
/// ledger, then build its policy. Workspace and backend services belong to
/// the current child context assembled by the host.
pub fn coding_policy_factory(
) -> Arc<dyn Fn(&ToolCtx, &mut ToolCtx) -> Box<dyn TurnPolicy> + Send + Sync> {
    Arc::new(|_parent: &ToolCtx, ctx: &mut ToolCtx| {
        crate::install_contract(ctx);
        // The child's own tracker, never the parent's: a child's writes must
        // not land in the parent's undo history.
        crate::tracker::WriteTracker::new(agent_context::TrackingMode::AgentOnly).install(ctx);
        // Its own ledger too: the child cannot see what the parent read, so
        // "you saw this already" would be false there.
        crate::observe::ObservationLedger::install(ctx);
        Box::new(CodingPolicy::from_ctx(ctx))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use agent_kernel::invocation_scope::{InvocationIdentity, InvocationScope};
    use agent_kernel::turn_policy::TurnView;

    fn workspace() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("unowned")).unwrap();
        dir
    }

    fn scoped(root: &std::path::Path, id: &str, tracking: bool) -> InvocationScope {
        let mut ctx = ToolCtx::new().with_workspace(root);
        if tracking {
            crate::tracker::WriteTracker::new(agent_context::TrackingMode::AgentOnly)
                .install(&mut ctx);
        }
        InvocationScope::new(
            Arc::new(ctx),
            InvocationIdentity {
                execution_id: id.into(),
                agent_id: "root".into(),
                session_id: "test".into(),
                trace_id: None,
                parent_call_id: None,
            },
            agent_kernel::hooks::HookChain::default(),
            None,
            None,
            None,
        )
    }

    #[tokio::test]
    async fn scoped_workspaces_share_one_action_budget() {
        let first = workspace();
        let second = workspace();
        let first_scope = scoped(first.path(), "first", true);
        let second_scope = scoped(second.path(), "second", true);
        let policy = CodingPolicy::from_ctx(first_scope.ctx());
        for scope in [&first_scope, &second_scope] {
            for _ in 0..MAX_COMPUTER_ACTIONS_PER_TURN / 2 {
                assert!(policy
                    .before_dispatch(scope.ctx(), "computer", false)
                    .await
                    .is_none());
            }
        }
        assert!(policy
            .before_dispatch(first_scope.ctx(), "computer", false)
            .await
            .unwrap()
            .contains("action limit"));
        policy.begin_turn();
        assert!(policy
            .before_dispatch(second_scope.ctx(), "computer", true)
            .await
            .is_none());
    }

    #[tokio::test]
    async fn child_factory_uses_current_workspace_without_resetting_parent_budget() {
        let parent_root = workspace();
        let child_root = workspace();
        let mut parent = ToolCtx::new().with_workspace(parent_root.path());
        crate::install_contract(&mut parent);
        crate::tracker::WriteTracker::new(agent_context::TrackingMode::AgentOnly)
            .install(&mut parent);
        let parent_policy = CodingPolicy::from_ctx(&parent);
        for _ in 0..MAX_COMPUTER_ACTIONS_PER_TURN {
            assert!(parent_policy
                .before_dispatch(&parent, "computer", true)
                .await
                .is_none());
        }
        let mut child = ToolCtx::new().with_workspace(child_root.path());
        let child_policy = coding_policy_factory()(&parent, &mut child);
        assert!(!Arc::ptr_eq(
            &parent.ext.get::<crate::goal::GoalController>().unwrap(),
            &child.ext.get::<crate::goal::GoalController>().unwrap(),
        ));
        assert!(child_policy
            .before_dispatch(&child, "bash", false)
            .await
            .is_none());
        std::fs::write(
            child.root().unwrap().join("unowned/child-only.rs"),
            "pub fn orphan() {}",
        )
        .unwrap();
        child
            .ext
            .get::<crate::tracker::WriteTracker>()
            .unwrap()
            .lock()
            .record_write(
                "unowned/child-only.rs",
                None,
                b"pub fn orphan() {}".to_vec(),
                "agent",
            );
        assert!(parent
            .ext
            .get::<crate::tracker::WriteTracker>()
            .unwrap()
            .touched_this_turn()
            .is_empty());
        assert!(matches!(
            child_policy
                .on_quiet_round(&PlanView { notice: true })
                .await,
            Verdict::Finish { .. }
        ));
        assert!(parent_policy
            .before_dispatch(&parent, "computer", true)
            .await
            .unwrap()
            .contains("action limit"));
    }

    #[tokio::test]
    async fn scoped_dispatch_reports_missing_workspace_or_tracker() {
        let root = workspace();
        let scope = scoped(root.path(), "missing-tracker", false);
        let policy = CodingPolicy::from_ctx(scope.ctx());
        assert!(policy
            .before_dispatch(scope.ctx(), "bash", false)
            .await
            .unwrap()
            .contains("write tracker"));
        assert!(policy
            .before_dispatch(&ToolCtx::new(), "bash", false)
            .await
            .is_some());
    }

    /// The view a policy sees: plan mode, one tool call behind it, and the
    /// notice flag under test.
    struct PlanView {
        notice: bool,
    }

    impl TurnView for PlanView {
        fn mode(&self) -> String {
            crate::MODE_PLAN.into()
        }
        fn did_tool_work(&self) -> bool {
            true
        }
        fn is_notice_turn(&self) -> bool {
            self.notice
        }
    }

    /// A wake-up is not a request for work: the plan contract must not nudge
    /// it, or an unattended session would keep trying to deliver a plan.
    #[tokio::test]
    async fn a_wake_up_gets_no_plan_nudge() {
        let ctx = ToolCtx::new();
        let policy = CodingPolicy::from_ctx(&ctx);

        let wake = policy.on_quiet_round(&PlanView { notice: true }).await;
        assert!(
            matches!(wake, Verdict::Finish { .. }),
            "a wake-up ends quietly"
        );

        let asked = policy.on_quiet_round(&PlanView { notice: false }).await;
        assert!(
            matches!(asked, Verdict::Nudge { .. }),
            "a user turn still gets its one nudge"
        );
    }
}
