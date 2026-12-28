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

#[derive(Default)]
struct TurnCounters {
    goal_followups: usize,
    plan_followups: usize,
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

/// Additional host restrictions on tools in a delegated registry. Apply both
/// at discovery and dispatch, including calls absent from the current schema.
pub struct DelegatedScope(pub Box<dyn Fn(&str) -> bool + Send + Sync>);

fn allowed_by_host(ctx: &ToolCtx, name: &str) -> bool {
    ctx.ext
        .get::<DelegatedScope>()
        .is_none_or(|scope| (scope.0)(name))
}

/// Request-only filtering, independent of execution permission.
pub struct SchemaVisibility(pub Box<dyn Fn(&ToolCtx, &str) -> bool + Send + Sync>);

/// Host capability checked when building each foreground request.
pub struct DeviceScope(pub Box<dyn Fn(&str) -> bool + Send + Sync>);
pub struct DesktopAvailable(pub Box<dyn Fn() -> bool + Send + Sync>);
pub struct BrowserAvailable(pub Box<dyn Fn() -> bool + Send + Sync>);

/// Diagnostics receive the existing decision, never a second grant check.
#[derive(Default)]
pub struct VisibilityTrace(pub std::sync::Mutex<std::collections::BTreeMap<String, &'static str>>);

pub fn exclusion(ctx: &ToolCtx, name: &str) -> Option<&'static str> {
    if ctx.depth == 0
        && ctx
            .ext
            .get::<SchemaVisibility>()
            .is_some_and(|v| !(v.0)(ctx, name))
    {
        return Some("unloaded");
    }
    if !allowed_by_host(ctx, name) {
        return Some("child_scope");
    }
    if ctx
        .ext
        .get::<DeviceScope>()
        .is_some_and(|scope| !(scope.0)(name))
    {
        return Some("device_scope");
    }
    match name {
        "computer" | "ui_snapshot" | "screenshot" => (ctx.depth != 0
            || !ctx.ext.get::<DesktopAvailable>().is_some_and(|d| (d.0)()))
        .then_some("desktop_unavailable"),
        _ if name.starts_with("browser_") => (ctx.depth != 0
            || !ctx.ext.get::<BrowserAvailable>().is_some_and(|b| (b.0)()))
        .then_some("browser_unavailable"),
        "memory_search" | "remember" => (ctx.depth != 0
            || ctx
                .ext
                .get::<crate::remember::MemoryHandle>()
                .and_then(|h| h.get())
                .is_none())
        .then_some("memory_unavailable"),
        _ => None,
    }
}

#[async_trait::async_trait]
impl TurnPolicy for CodingPolicy {
    fn advertise_tool(&self, ctx: &ToolCtx, name: &str) -> bool {
        let reason = exclusion(ctx, name);
        if ctx.depth == 0 {
            if let Some(trace) = ctx.ext.get::<VisibilityTrace>() {
                let mut reasons = trace.0.lock().unwrap();
                if let Some(reason) = reason {
                    reasons.insert(name.to_owned(), reason);
                } else {
                    reasons.remove(name);
                }
            }
        }
        reason.is_none()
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
        if !allowed_by_host(ctx, tool) {
            return Some("Tool unavailable in the delegated session mode".into());
        }
        if let Err(error) = ctx.root() {
            return Some(error.to_string());
        }
        let tracker = ctx.ext.get::<crate::tracker::WriteTracker>();
        if agent_kernel::invocation_scope::is_invocation_scoped(ctx) && tracker.is_none() {
            return Some("execution scope requires its own write tracker".into());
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
                    hidden: crate::tool_catalog::PROMPTS.plan_nudge.as_str().into(),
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
                    hidden: crate::tool_catalog::PROMPTS.goal_nudge.as_str().into(),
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
        crate::tracker::WriteTracker::new(husk_context::TrackingMode::AgentOnly).install(ctx);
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

    #[tokio::test]
    async fn delegated_scope_filters_both_discovery_and_dispatch() {
        let dir = workspace();
        let mut ctx = ToolCtx::new().with_workspace(dir.path());
        ctx.ext.insert(Arc::new(DelegatedScope(Box::new(|name| {
            name != "office_get"
        }))));
        let policy = CodingPolicy::from_ctx(&ctx);
        for (name, allowed) in [("office_get", false), ("smart_read", true)] {
            assert_eq!(policy.advertise_tool(&ctx, name), allowed);
            assert_eq!(
                policy.before_dispatch(&ctx, name, true).await.is_none(),
                allowed
            );
        }
    }

    #[test]
    fn desktop_tools_require_a_live_foreground_grant() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let mut ctx = ToolCtx::new();
        let policy = CodingPolicy::from_ctx(&ctx);
        let tools = ["computer", "ui_snapshot", "screenshot"];
        let visible = |ctx: &ToolCtx, expected| {
            for tool in tools {
                assert_eq!(policy.advertise_tool(ctx, tool), expected, "{tool}");
            }
        };
        visible(&ctx, false);
        let grant = Arc::new(AtomicBool::new(true));
        let active = grant.clone();
        ctx.ext.insert(Arc::new(DesktopAvailable(Box::new(move || {
            active.load(Ordering::Acquire)
        }))));
        visible(&ctx, true);
        ctx.depth = 1;
        visible(&ctx, false);
        ctx.depth = 0;
        grant.store(false, Ordering::Release);
        visible(&ctx, false);
    }

    fn workspace() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("unowned")).unwrap();
        dir
    }

    fn scoped(root: &std::path::Path, id: &str, tracking: bool) -> InvocationScope {
        let mut ctx = ToolCtx::new().with_workspace(root);
        if tracking {
            crate::tracker::WriteTracker::new(husk_context::TrackingMode::AgentOnly)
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
    async fn scoped_dispatch_permits_long_desktop_tasks() {
        let first = workspace();
        let second = workspace();
        let first_scope = scoped(first.path(), "first", true);
        let second_scope = scoped(second.path(), "second", true);
        let policy = CodingPolicy::from_ctx(first_scope.ctx());
        for scope in [&first_scope, &second_scope] {
            for _ in 0..100 {
                assert!(policy
                    .before_dispatch(scope.ctx(), "computer", false)
                    .await
                    .is_none());
            }
        }
    }

    #[tokio::test]
    async fn child_factory_uses_current_workspace_and_isolates_writes() {
        let parent_root = workspace();
        let child_root = workspace();
        let mut parent = ToolCtx::new().with_workspace(parent_root.path());
        crate::install_contract(&mut parent);
        crate::tracker::WriteTracker::new(husk_context::TrackingMode::AgentOnly)
            .install(&mut parent);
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
