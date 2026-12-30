//! The session gate belongs to Core. A native window can approve an action
//! only while the originating session still permits that same operation.
use crate::desktop::{automatic_observation, input_permission, observation_of};
use agent_kernel::{
    permissions::{PermissionGate, PermissionMode},
    tools::registry::ToolError,
};
use agent_tools_computer::computer::{automatic_output, AutoOutput};
use serde_json::Value;
use std::sync::{Arc, RwLock};

#[derive(Clone)]
pub(super) struct InputGrant {
    pub(super) automatic: bool,
    gate: Arc<RwLock<PermissionGate>>,
    action: Option<String>,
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
        let (issued, automatic) = gate
            .read()
            .ok()
            .and_then(|g| {
                let issued = input_permission(&g, &action, observation)?;
                let eligible =
                    automatic_output(args).is_some() || observation == Some(("screenshot", true));
                Some((issued, eligible && automatic_observation(&g)))
            })
            .ok_or_else(|| ToolError::Failed("desktop control no longer allowed".into()))?;
        Ok(Self {
            automatic,
            gate,
            action: Some(action),
            observation,
            issued,
        })
    }

    fn screen_permission(g: &PermissionGate, scoped: bool) -> Option<(PermissionMode, bool)> {
        use agent_kernel::permissions::{CallRisk, Decision};
        use agent_kernel::tools::registry::ToolClass;
        let risk = if scoped {
            CallRisk::Critical
        } else {
            CallRisk::Normal
        };
        match g.decide("screenshot", Some(ToolClass::Observation), true, risk, "") {
            Decision::Deny { .. } => None,
            Decision::Allow => Some((g.mode(), true)),
            Decision::Ask { .. } => Some((g.mode(), false)),
        }
    }

    pub(super) fn for_capture(
        gate: Arc<RwLock<PermissionGate>>,
        args: &Value,
    ) -> Result<Self, ToolError> {
        let scoped = args["app"].is_string();
        let issued = gate
            .read()
            .ok()
            .and_then(|g| Self::screen_permission(&g, scoped))
            .ok_or_else(|| ToolError::Failed("screen observation no longer allowed".into()))?;
        Ok(Self {
            automatic: scoped && issued.1,
            gate,
            action: None,
            observation: Some(("screenshot", scoped)),
            issued,
        })
    }

    pub(super) fn permits_call(&self, name: &str) -> bool {
        matches!(
            (name, self.action.as_ref()),
            ("computer", Some(_)) | ("screenshot", None)
        ) && self.valid()
    }

    pub(super) fn allows_image(&self, args: &Value) -> bool {
        self.valid()
            && (matches!(self.observation, Some(("screenshot", _)))
                || (self.automatic
                    && matches!(
                        automatic_output(args),
                        Some(AutoOutput::Image | AutoOutput::Changes)
                    )))
    }

    pub(super) fn valid(&self) -> bool {
        // A claim holds the pending-slot mutex. Never wait for a concurrent
        // permission update while holding that lock.
        self.gate.try_read().is_ok_and(|g| {
            let current = match &self.action {
                Some(action) => input_permission(&g, action, self.observation),
                None => Self::screen_permission(&g, self.observation == Some(("screenshot", true))),
            };
            current == Some(self.issued) && (!self.automatic || automatic_observation(&g))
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
    fn initial_window_observation_needs_a_separate_reversible_screen_grant() {
        let app = json!({"app":"Reader"});
        let default = gate(PermissionMode::Default, &[]);
        let once = InputGrant::for_capture(default, &app).unwrap();
        assert!(!once.automatic && once.permits_call("screenshot"));
        let allowed = gate(PermissionMode::Bypass, &["computer"]);
        let watch = InputGrant::for_capture(allowed.clone(), &app).unwrap();
        assert!(watch.automatic && watch.permits_call("screenshot"));
        assert!(!watch.permits_call("computer"));
        assert!(
            !InputGrant::for_capture(allowed.clone(), &json!({}))
                .unwrap()
                .automatic
        );
        allowed.write().unwrap().set_mode(PermissionMode::Default);
        assert!(!watch.valid());
        assert!(
            InputGrant::for_capture(gate(PermissionMode::Bypass, &["screenshot"]), &app).is_err()
        );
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

    #[test]
    fn automatic_capture_needs_an_independent_unprompted_grant() {
        let args = json!({"app":"Editor", "snapshot_id":1, "action":"scroll", "scroll_direction":"down", "element":1});
        for (mode, deny, allowed) in [
            (PermissionMode::Default, &[][..], false),
            (PermissionMode::Bypass, &["screenshot"][..], false),
            (PermissionMode::Bypass, &[][..], true),
        ] {
            let gate = gate(mode, deny);
            gate.write().unwrap().allow_tool_for_session("computer");
            let grant = InputGrant::new(gate.clone(), &args).unwrap();
            assert_eq!(grant.automatic, allowed);
            assert_eq!(grant.allows_image(&args), allowed);
            assert!(grant.valid());
            for plain in [
                json!({"action":"left_click", "coordinate":[1,2]}),
                json!({"app":"Editor", "action":"left_click", "observe":"none"}),
                json!({"app":"Editor", "action":"wait", "duration_ms":10}),
                json!({"app":"Editor", "action":"launch"}),
            ] {
                let grant = InputGrant::new(gate.clone(), &plain).unwrap();
                assert!(!grant.automatic && !grant.allows_image(&plain));
            }
        }
    }

    #[tokio::test]
    async fn a_parked_grant_is_revoked_even_with_no_pending_input() {
        let link = Link::new("/computer test").unwrap();
        let gate = gate(PermissionMode::Bypass, &[]);
        let args = json!({"app":"Editor","action":"type","text":"test","snapshot_id":3});
        let grant = InputGrant::new(gate.clone(), &args).unwrap();
        assert!(grant.automatic && grant.allows_image(&args));
        let call = tokio::spawn({
            let link = link.clone();
            async move { link.call("computer", args, Some(grant)).await }
        });
        tokio::task::yield_now().await;
        let pending = link.poll(None).unwrap();
        assert!(pending.get("autoObserve").is_none());
        let id = pending["request"].as_u64().unwrap();
        assert_eq!(link.poll(Some(id)).unwrap()["autoObserve"], true);
        link.reply(id, Ok("status".into())).unwrap();
        call.await.unwrap().unwrap();
        assert!(link.poll(None).unwrap().is_null());
        gate.write().unwrap().set_mode(PermissionMode::Default);
        assert!(link.poll(None).is_err());
        assert!(link.is_closed());
    }

    #[tokio::test]
    async fn a_claimed_one_shot_batch_stops_on_revocation_before_delivery() {
        let link = Link::new("/computer test").unwrap();
        let gate = gate(PermissionMode::Bypass, &[]);
        let args = json!({"observe":"none","actions":[{"action":"type","text":"a"},{"action":"key","text":"tab"}]});
        let input = InputGrant::new(gate.clone(), &args).unwrap();
        assert!(!input.automatic);
        let call = tokio::spawn({
            let link = link.clone();
            async move { link.call("computer", args, Some(input)).await }
        });
        tokio::task::yield_now().await;
        let id = link.poll(None).unwrap()["request"].as_u64().unwrap();
        let lease = super::super::Lease::new(link.clone());
        assert!(lease.verify_input(id).is_err());
        assert_eq!(link.poll(Some(id)).unwrap()["autoObserve"], false);
        assert_eq!(lease.verify_input(id).unwrap(), true);
        assert!(lease.verify_input(id + 1).is_err());
        assert!(link.chunk(id, 0, "YQ==").is_err());
        gate.write().unwrap().set_mode(PermissionMode::ReadOnly);
        // The next press is checked even before the watchdog sees revocation.
        assert!(lease.verify_input(id).is_err());
        assert!(link.poll(None).is_err());
        assert!(link.is_closed());
        assert!(call.await.unwrap().is_err());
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
