use agent_kernel::tools::ToolCtx;
use husk_host::{
    desktop::{set_settings, ComputerSettings},
    session::base_registries,
};
use std::sync::Arc;

#[tokio::test]
async fn settings_apply_to_existing_tools_even_after_review() {
    let (parent, child) = base_registries();
    let ctx = Arc::new(ToolCtx::new());
    let args = serde_json::json!({});
    set_settings(ComputerSettings {
        enabled: false,
        ..Default::default()
    });
    for name in ["computer", "ui_snapshot", "screenshot"] {
        let spec = parent.spec(name).unwrap();
        let review = spec.review.as_ref().unwrap()(&args, &ctx);
        assert!(review.deny.unwrap().contains("disabled"));
        assert!(review.prepare.is_none());
        assert!((spec.exec)(args.clone(), ctx.clone())
            .await
            .err()
            .unwrap()
            .to_string()
            .contains("disabled"));
    }
    assert!(child.spec("computer").is_none());
    assert!(child.spec("ui_snapshot").is_none());
    set_settings(ComputerSettings::default());
    let review = parent.spec("ui_snapshot").unwrap().review.as_ref().unwrap()(&args, &ctx);
    assert!(!review.deny.unwrap_or_default().contains("disabled"));
}
