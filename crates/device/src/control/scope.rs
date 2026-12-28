//! Selection is per session turn. Observing the tool list never claims a route.
use std::sync::Mutex;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Target {
    #[default]
    Auto,
    Browser,
    Desktop,
    Inactive,
}

pub struct ControlScope {
    target: Mutex<Target>,
    desktop_enabled: fn() -> bool,
    auto_desktop: fn() -> bool,
}

impl ControlScope {
    pub fn new(desktop_enabled: fn() -> bool) -> Self {
        Self {
            target: Mutex::default(),
            desktop_enabled,
            auto_desktop: || true,
        }
    }

    pub fn with_auto_desktop(mut self, available: fn() -> bool) -> Self {
        self.auto_desktop = available;
        self
    }

    pub fn begin(&self, target: Target) {
        *self.target.lock().unwrap() = target;
    }

    pub fn check(&self, name: &str, claim: bool) -> Result<(), &'static str> {
        let requested = match name {
            "screenshot" | "ui_snapshot" | "computer" => Target::Desktop,
            name if name.starts_with("browser_") => Target::Browser,
            _ => return Ok(()),
        };
        let mut target = self.target.lock().unwrap();
        match (*target, requested) {
            (Target::Inactive, _) => return Err("No foreground device request"),
            (Target::Auto, Target::Desktop) if !(self.auto_desktop)() => return Err("No desktop window is attached"),
            (Target::Browser, Target::Desktop) => return Err("This task is in Husk's built-in browser. Use browser_snapshot and browser_act. Do not switch to desktop tools."),
            (Target::Desktop, Target::Browser) => return Err("This task targets a desktop application. Use ui_snapshot, screenshot and computer with the named app. Do not open the sidebar."),
            (_, Target::Desktop) if !(self.desktop_enabled)() => return Err("Computer control is disabled in settings"),
            (Target::Auto, _) if claim => *target = requested,
            _ => {}
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_execution_claims_a_turn_and_settings_still_apply() {
        let scope = ControlScope::new(|| true);
        assert!(scope.check("computer", false).is_ok());
        scope.check("browser_open", false).unwrap();
        scope.check("computer", true).unwrap();
        assert!(scope.check("browser_act", true).is_err());
        scope.begin(Target::Auto);
        scope.check("browser_find", true).unwrap();
        assert!(scope.check("screenshot", false).is_err());
        scope.check("bash", false).unwrap();
        let disabled = ControlScope::new(|| false);
        disabled.begin(Target::Desktop);
        assert!(disabled.check("computer", false).is_err());
        disabled.begin(Target::Auto);
        assert!(disabled.check("ui_snapshot", true).is_err());
        disabled.check("browser_snapshot", true).unwrap();
    }

    #[test]
    fn background_and_unbound_sessions_do_not_offer_desktop_input() {
        let scope = ControlScope::new(|| true).with_auto_desktop(|| false);
        assert!(scope.check("computer", false).is_err());
        assert!(scope.check("screenshot", true).is_err());
        assert!(scope.check("browser_tabs", false).is_ok());
        scope.begin(Target::Inactive);
        assert!(scope.check("computer", true).is_err());
        assert!(scope.check("browser_tabs", true).is_err());
        scope.begin(Target::Desktop);
        assert!(scope.check("computer", false).is_ok());
    }

    #[test]
    fn concurrent_first_actions_cannot_claim_both() {
        let scope = ControlScope::new(|| true);
        std::thread::scope(|s| {
            let browser = s.spawn(|| scope.check("browser_open", true));
            let desktop = s.spawn(|| scope.check("computer", true));
            assert_ne!(
                browser.join().unwrap().is_ok(),
                desktop.join().unwrap().is_ok()
            );
        });
    }
}
