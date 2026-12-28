//! Bind coding tool visibility to the same scope used for dispatch.
pub(crate) use husk_device::control::{guarded, requested};
use std::sync::Arc;

pub(crate) fn install(ctx: &mut agent_kernel::tools::ToolCtx) {
    // Standalone embedded actors have no foreground input surface by
    // default. Core separately checks the originating window's live offer.
    let scope = Arc::new(
        husk_device::control::ControlScope::new(|| crate::desktop::settings().enabled)
            .with_auto_desktop(|| {
                crate::profile::headless() || crate::desktop::has_window_controls()
            }),
    );
    ctx.ext.insert_shared(scope.clone());
    ctx.ext
        .insert_shared(Arc::new(husk_coding::policy::DeviceScope(Box::new(
            move |name| scope.check(name, false).is_ok(),
        ))));
}

#[cfg(test)]
mod tests {
    use super::*;
    use husk_device::control::{ControlScope, Target};
    #[tokio::test]
    async fn wrong_environment_cannot_be_reviewed_or_executed() {
        let mut ctx = agent_kernel::tools::ToolCtx::new();
        install(&mut ctx);
        let ctx = Arc::new(ctx);
        let scope = ctx.ext.get::<ControlScope>().unwrap();
        let (registry, child) = crate::session::base_registries();
        scope.begin(Target::Browser);
        for spec in [
            registry.spec("ui_snapshot").unwrap(),
            registry.spec("computer").unwrap(),
            child.spec("screenshot").unwrap(),
        ] {
            let args = serde_json::json!({});
            assert!(spec.review.as_ref().unwrap()(&args, &ctx)
                .deny
                .unwrap()
                .contains("built-in"));
            assert!((spec.exec)(args, ctx.clone())
                .await
                .err()
                .unwrap()
                .to_string()
                .contains("built-in"));
        }
    }
}
