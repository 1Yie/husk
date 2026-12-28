//! The session gate belongs to Core. A native window can approve an action
//! only while the originating session still permits that same operation.
use crate::desktop::{input_permission, observation_of};
use agent_kernel::{
    permissions::{PermissionGate, PermissionMode},
    tools::registry::ToolError,
};
use serde_json::Value;
use std::sync::{Arc, RwLock};

pub(super) struct InputGrant {
    gate: Arc<RwLock<PermissionGate>>,
    action: String,
    observation: Option<(&'static str, bool)>,
    issued: (PermissionMode, bool),
}

impl std::fmt::Debug for InputGrant {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("InputGrant")
            .field("issued", &self.issued)
            .finish_non_exhaustive()
    }
}

impl InputGrant {
    pub(super) fn new(gate: Arc<RwLock<PermissionGate>>, args: &Value) -> Result<Self, ToolError> {
        let action = agent_tools_computer::computer::action_of(args);
        let observation = observation_of(args);
        let issued = gate
            .read()
            .ok()
            .and_then(|g| input_permission(&g, &action, observation))
            .ok_or_else(|| ToolError::Failed("desktop control no longer allowed".into()))?;
        Ok(Self {
            gate,
            action,
            observation,
            issued,
        })
    }

    pub(super) fn valid(&self) -> bool {
        // A claim holds the pending-slot mutex. Never wait for a concurrent
        // permission update while holding that lock.
        self.gate.try_read().is_ok_and(|g| {
            input_permission(&g, &self.action, self.observation) == Some(self.issued)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::device::Link;
    use agent_kernel::permissions::PermissionRules;
    use husk_coding::computer_policy::ComputerPolicy;
    use serde_json::json;

    fn gate(mode: PermissionMode, deny: &[&str]) -> Arc<RwLock<PermissionGate>> {
        let rules = PermissionRules {
            deny: deny.iter().map(|s| s.to_string()).collect(),
            ..Default::default()
        };
        Arc::new(RwLock::new(
            PermissionGate::new(mode, rules).with_policy("computer", Arc::new(ComputerPolicy)),
        ))
    }

    #[test]
    fn interactive_default_always_preserves_the_native_confirmation() {
        let gate = gate(PermissionMode::Default, &[]);
        for args in [
            json!({"action":"launch","text":"Editor"}),
            json!({"actions":[{"action":"wait","duration_ms":1}]}),
            json!({"action":"left_click","observe":"screenshot"}),
            json!({"action":"left_click","app":"Editor","observe":"screenshot"}),
            json!({"action":"type","app":"Editor","observe":"snapshot"}),
        ] {
            let grant = InputGrant::new(gate.clone(), &args).unwrap();
            assert_eq!(grant.issued, (PermissionMode::Default, false));
            assert!(grant.valid());
        }
    }

    #[test]
    fn compound_input_cannot_override_observation_or_launch_denials() {
        for (tool, observe) in [("screenshot", "  Screenshot "), ("ui_snapshot", "SNAPSHOT")] {
            let gate = gate(PermissionMode::Bypass, &[tool]);
            let args = json!({"app":"Editor","action":"left_click","observe":observe});
            assert!(InputGrant::new(gate.clone(), &args).is_err());
            assert!(InputGrant::new(gate, &json!({"action":"left_click"})).is_ok());
        }
        let denied = gate(PermissionMode::Bypass, &["computer:launch"]);
        assert!(InputGrant::new(denied, &json!({"action":"launch","text":"Editor"})).is_err());
    }

    #[tokio::test]
    async fn changing_permission_before_claim_prevents_device_delivery() {
        let link = Link::new("/computer test").unwrap();
        let gate = gate(PermissionMode::Bypass, &[]);
        let args = json!({"action":"left_click","observe":"screenshot"});
        assert!(link.call("computer", args.clone(), None).await.is_err());
        let input = InputGrant::new(gate.clone(), &args).unwrap();
        let call = tokio::spawn({
            let link = link.clone();
            async move { link.call("computer", args, Some(input)).await }
        });
        tokio::task::yield_now().await;
        let id = link.poll(None).unwrap()["request"].as_u64().unwrap();
        gate.write().unwrap().set_mode(PermissionMode::ReadOnly);
        assert!(link.poll(Some(id)).is_err());
        assert!(call.await.unwrap().is_err());
        assert!(link.poll(Some(id)).is_err());
    }
}
