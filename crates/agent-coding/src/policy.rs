//! The coding product's turn policy — what happens when a model round goes
//! quiet. Implements [`agent_kernel::turn_policy::TurnPolicy`], so the engine
//! loop never names this type; the host installs it at spawn
//! and hands [`coding_policy_factory`] to the subagent
//! spawner for children.
//!
//! The policy owns its per-turn state (followup counters, the architecture
//! baseline, the goal/plan controllers) behind interior mutability: the
//! engine calls [`TurnPolicy::begin_turn`] at turn start and never sees any
//! of it.

use std::path::PathBuf;
use std::sync::Arc;

use agent_capabilities::WorkspaceCtx;
use agent_ipc::UiEvent;
use agent_kernel::tools::registry::ToolCtx;
use agent_kernel::turn_policy::{Effect, TurnPolicy, Verdict};
use agent_llm_core::ChatMessage;

/// The coding product's contract: plan nudge, goal pushback, blueprint rework,
/// and the `computer` action cap.
///
/// Checks run in this order and the first one that asks for more work wins, so
/// a round pushed back for a plan or a goal is never also blueprint-checked.
pub struct CodingPolicy {
    /// The session's `.blueprint/` switch — shared with the host, which flips
    /// it live from the settings; the engine never sees it.
    architecture: ArchitectureSwitch,
    /// The session's goal/plan signal, as installed in the context's
    /// extension slots. `None` in contexts that carry no contract tools —
    /// the matching contract then stays silent instead of assuming.
    goal: Option<std::sync::Arc<crate::goal::GoalController>>,
    plan: Option<std::sync::Arc<crate::plan::PlanController>>,
    state: std::sync::Mutex<TurnCounters>,
}

/// The session's live `.blueprint/` on/off switch. Cloning shares the flag:
/// the host keeps one clone to flip, the policy reads the other. On by default.
#[derive(Clone)]
pub struct ArchitectureSwitch(Arc<std::sync::atomic::AtomicBool>);

impl ArchitectureSwitch {
    pub fn set(&self, enabled: bool) {
        self.0.store(enabled, std::sync::atomic::Ordering::Relaxed);
    }
    pub fn get(&self) -> bool {
        self.0.load(std::sync::atomic::Ordering::Relaxed)
    }
}

impl Default for ArchitectureSwitch {
    fn default() -> Self {
        Self(Arc::new(std::sync::atomic::AtomicBool::new(true)))
    }
}

/// Nudge texts and caps. They are the product's contract with the model.
const MAX_GOAL_FOLLOWUPS: usize = 8;
const MAX_PLAN_FOLLOWUPS: usize = 1;
const MAX_BLUEPRINT_FOLLOWUPS: usize = 1;

/// Hard cap on `computer` calls in one turn. A session grant removes the
/// per-call prompt, so this is what bounds a runaway or injected loop of
/// synthetic input; the model is told to stop and report instead.
const MAX_COMPUTER_ACTIONS_PER_TURN: usize = 60;

#[derive(Default)]
struct TurnCounters {
    goal_followups: usize,
    plan_followups: usize,
    blueprint_followups: usize,
    workspaces: Vec<WorkspaceTurn>,
    computer_actions: usize,
}

#[derive(Clone)]
struct WorkspaceTurn {
    root: PathBuf,
    tracker: Option<Arc<crate::tracker::WriteTracker>>,
    baseline: Option<crate::blueprint::Baseline>,
}

impl CodingPolicy {
    /// Build from this context's own contract controllers.
    pub fn from_ctx(ctx: &ToolCtx) -> Self {
        Self {
            architecture: ctx
                .ext
                .get::<ArchitectureSwitch>()
                .as_deref()
                .cloned()
                .unwrap_or_default(),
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

    /// The handle the host flips when the user toggles `.blueprint/`.
    pub fn architecture_switch(&self) -> ArchitectureSwitch {
        self.architecture.clone()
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

    fn goal_settled(&self) -> bool {
        self.goal
            .as_ref()
            .is_some_and(|g| g.state() != crate::goal::GoalState::Running)
    }
}

#[async_trait::async_trait]
impl TurnPolicy for CodingPolicy {
    fn advertise_tool(&self, ctx: &ToolCtx, name: &str) -> bool {
        match name {
            "memory_search" | "remember" => {
                ctx.depth == 0
                    && ctx
                        .ext
                        .get::<crate::remember::MemoryHandle>()
                        .and_then(|h| h.get())
                        .is_some()
            }
            "blueprint" | "blueprint_edit" => self.architecture.get(),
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
        is_readonly: bool,
    ) -> Option<String> {
        let root = match ctx.root() {
            Ok(root) => root.to_path_buf(),
            Err(error) => return Some(error.to_string()),
        };
        let tracker = ctx.ext.get::<crate::tracker::WriteTracker>();
        if agent_kernel::invocation_scope::is_invocation_scoped(ctx) && tracker.is_none() {
            return Some("execution scope requires its own write tracker".into());
        }
        // The architecture baseline is the workspace as the turn found it,
        // taken lazily right before the first tool that can change it — before
        // any write lands, so it is the state the turn started from. A
        // read-only turn never pays for it. The flag is claimed under the
        // lock; the (slow) snapshot runs without holding it — a std
        // MutexGuard is not Send, and this future must stay Send.
        let take_baseline = {
            let mut state = self.state.lock().unwrap();
            if tool == "computer" {
                state.computer_actions += 1;
                if state.computer_actions > MAX_COMPUTER_ACTIONS_PER_TURN {
                    return Some(format!(
                        "computer action limit reached ({MAX_COMPUTER_ACTIONS_PER_TURN} per turn) — \
                         stop driving the desktop and report progress to the user"
                    ));
                }
            }
            let existing = state.workspaces.iter().position(|workspace| {
                workspace.root == root
                    && match (&workspace.tracker, &tracker) {
                        (Some(left), Some(right)) => Arc::ptr_eq(left, right),
                        (None, None) => true,
                        _ => false,
                    }
            });
            if existing.is_none() && !is_readonly {
                let index = state.workspaces.len();
                state.workspaces.push(WorkspaceTurn {
                    root: root.clone(),
                    tracker,
                    baseline: None,
                });
                Some((index, root, self.architecture.get()))
            } else {
                None
            }
        };
        if let Some((index, root, architecture_enabled)) = take_baseline {
            let baseline = tokio::task::spawn_blocking(move || {
                crate::blueprint::snapshot(&root, architecture_enabled)
            })
            .await
            .ok()
            .flatten();
            self.state.lock().unwrap().workspaces[index].baseline = baseline;
        }
        None
    }

    async fn on_quiet_round(&self, view: &dyn agent_kernel::turn_policy::TurnView) -> Verdict {
        let mode = view.mode();
        // A wake-up turn was opened by host notices, not by the user: nobody
        // asked for work here, so the contracts that push it — submit a plan,
        // advance the goal — stay out. The blueprint check below still runs:
        // it reports on what this turn actually wrote.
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

        // Blueprint contract — the files this turn wrote are checked against
        // `.blueprint/`. Errors buy one rework round; in goal mode a declared
        // completion is re-opened so the model has to declare again.
        let report = self.check_blueprint().await;
        let mut state = self.state.lock().unwrap();
        let blocked = mode == crate::MODE_GOAL
            && self
                .goal
                .as_ref()
                .is_some_and(|g| g.state() == crate::goal::GoalState::Blocked);
        if let Some(r) = report.as_ref().filter(|r| {
            !blocked && r.errors() > 0 && state.blueprint_followups < MAX_BLUEPRINT_FOLLOWUPS
        }) {
            state.blueprint_followups += 1;
            let mut nudge = crate::blueprint::nudge(r);
            if mode == crate::MODE_GOAL && self.goal_settled() {
                if let Some(g) = &self.goal {
                    g.reset();
                }
                nudge.push_str("\n目标的完成宣告已撤回 — 修正后重新调用 `goal_complete`。");
            }
            return Verdict::Nudge { hidden: nudge };
        }
        if asked && mode == crate::MODE_GOAL {
            if let Some(goal) = &self.goal {
                goal.finish_validation(report.as_ref().is_some_and(|r| r.errors() > 0));
            }
        }
        // The plan card lands ahead of the final message so it is the last
        // thing the composer sees; the blueprint report lands behind it.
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
        let after_final: Vec<Effect> = report
            .map(|r| {
                let (errors, text) = (r.errors(), r.render());
                Effect {
                    history: Some(if errors > 0 {
                        ChatMessage::notice_error(text.clone())
                    } else {
                        ChatMessage::notice(text.clone())
                    }),
                    ui: Some(UiEvent::Custom {
                        kind: "blueprint_report".into(),
                        payload: serde_json::json!({
                            "errors": errors,
                            "warnings": r.issues.len() - errors,
                            "text": text,
                        }),
                    }),
                }
            })
            .into_iter()
            .collect();
        Verdict::Finish {
            before_final,
            after_final,
        }
    }
}

impl CodingPolicy {
    /// Run architecture checks over each executing workspace's tracked changes.
    /// The baseline diff adds the paths a tool that
    /// bypasses the tracker (`bash`) rewrote. The baseline is taken lazily by
    /// [`TurnPolicy::before_dispatch`] before the first write, so it is the
    /// state the turn started from. A turn with no writes and no baseline
    /// skips the check.
    async fn check_blueprint(&self) -> Option<crate::blueprint::Report> {
        let enabled = self.architecture.get();
        let workspaces = self.state.lock().unwrap().workspaces.clone();
        if workspaces.is_empty() {
            return None;
        }
        tokio::task::spawn_blocking(move || {
            let mut report = None::<crate::blueprint::Report>;
            for workspace in workspaces {
                let written = workspace
                    .tracker
                    .as_ref()
                    .map(|tracker| tracker.touched_this_turn())
                    .unwrap_or_default();
                let external = workspace
                    .baseline
                    .as_ref()
                    .map(|before| crate::blueprint::changed_since(&workspace.root, before))
                    .unwrap_or_default();
                if let Some(current) = crate::blueprint::check_turn(
                    &workspace.root,
                    enabled,
                    &written,
                    &external,
                    workspace.baseline.as_ref(),
                ) {
                    report
                        .get_or_insert_with(Default::default)
                        .issues
                        .extend(current.issues);
                }
            }
            report
        })
        .await
        .ok()
        .flatten()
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
        std::fs::create_dir(dir.path().join(".blueprint")).unwrap();
        std::fs::create_dir(dir.path().join("unowned")).unwrap();
        std::fs::write(
            dir.path().join(".blueprint/product.md"),
            "+++\nowns = [\"src/**\"]\n+++\nProduct sources.\n",
        )
        .unwrap();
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
    async fn scoped_workspaces_keep_private_baselines_and_one_action_budget() {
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
        assert_eq!(policy.state.lock().unwrap().workspaces.len(), 2);
        for (scope, name) in [
            (&first_scope, "unowned/first-only.rs"),
            (&second_scope, "unowned/second-only.rs"),
        ] {
            std::fs::write(scope.ctx().root().unwrap().join(name), "pub fn orphan() {}").unwrap();
            scope
                .ctx()
                .ext
                .get::<crate::tracker::WriteTracker>()
                .unwrap()
                .lock()
                .record_write(
                    PathBuf::from(name),
                    None,
                    b"pub fn orphan() {}".to_vec(),
                    "agent",
                );
        }
        let Verdict::Nudge { hidden } = policy.on_quiet_round(&PlanView { notice: true }).await
        else {
            panic!("both execution workspaces must be checked");
        };
        assert!(hidden.contains("first-only.rs"), "{hidden}");
        assert!(hidden.contains("second-only.rs"), "{hidden}");
        policy.begin_turn();
        assert!(policy
            .before_dispatch(second_scope.ctx(), "computer", true)
            .await
            .is_none());
        assert!(policy.state.lock().unwrap().workspaces.is_empty());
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
        let Verdict::Nudge { hidden } = child_policy
            .on_quiet_round(&PlanView { notice: true })
            .await
        else {
            panic!("the child's workspace must be checked");
        };
        assert!(hidden.contains("child-only.rs"), "{hidden}");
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
