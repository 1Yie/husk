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
    fn automatic_observation(&self) -> bool {
        Controlled::automatic_observation(self)
    }
    fn requires_keyframe(&self, staged: usize) -> bool {
        use agent_kernel::compaction::{KEEP_TOOL_IMAGES, PRUNE_TOOL_IMAGES_AT};
        // Embedded history is projected anew on each request. Once over
        // budget, every retained suffix must include a full reference.
        staged >= PRUNE_TOOL_IMAGES_AT
            && (staged - PRUNE_TOOL_IMAGES_AT).is_multiple_of(KEEP_TOOL_IMAGES.max(1))
    }
    fn stop(self) {
        Controlled::stop(self);
    }
}

/// A click approval can never authorize extra sampling. Only a gate that
/// already allows application screenshots without prompting may enable it.
pub(crate) fn automatic_observation(gate: &agent_kernel::permissions::PermissionGate) -> bool {
    use agent_kernel::permissions::{CallRisk, Decision};
    use agent_kernel::tools::registry::ToolClass;
    matches!(
        gate.decide(
            "screenshot",
            Some(ToolClass::Observation),
            true,
            CallRisk::Critical,
            ""
        ),
        Decision::Allow
    )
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
