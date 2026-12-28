//! Bind the native input lease to the session's live permission gate.
use crate::session_manager::Controlled;
pub use husk_device::desktop::*;
impl InputControl for Controlled {
    type Permission = (agent_kernel::permissions::PermissionMode, bool);

    fn input_permission(
        &self,
        action: &str,
        observation: Option<(&str, bool)>,
    ) -> Option<Self::Permission> {
        Controlled::input_permission(self, action, observation)
    }
    fn stop(self) {
        Controlled::stop(self);
    }
}

/// Recheck both halves of a compound operation against the live session gate.
pub(crate) fn input_permission(
    gate: &agent_kernel::permissions::PermissionGate,
    action: &str,
    observation: Option<(&str, bool)>,
) -> Option<(agent_kernel::permissions::PermissionMode, bool)> {
    use agent_kernel::permissions::{CallRisk, Decision};
    use agent_kernel::tools::registry::ToolClass;
    if let Some((tool, scoped)) = observation {
        let risk = if scoped {
            CallRisk::Critical
        } else {
            CallRisk::Normal
        };
        if matches!(
            gate.decide(tool, Some(ToolClass::Observation), true, risk, ""),
            Decision::Deny { .. }
        ) {
            return None;
        }
    }
    let decision = gate.decide(
        "computer",
        Some(ToolClass::Process),
        false,
        CallRisk::Normal,
        "",
    );
    match gate.escalate("computer", action, decision, "") {
        Decision::Deny { .. } => None,
        Decision::Allow => Some((gate.mode(), true)),
        Decision::Ask { .. } => Some((gate.mode(), false)),
    }
}
