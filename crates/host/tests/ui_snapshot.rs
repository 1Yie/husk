use std::sync::{
    atomic::{AtomicBool, AtomicUsize, Ordering},
    Arc,
};

use agent_capabilities::{UiCtx, UiSlot, WorkspaceCtx};
use agent_computer::ui::{UiApp, UiBackend, UiSnapshot};
use agent_ipc::UiEvent;
use agent_kernel::engine::{Engine, EngineIo};
use agent_kernel::permissions::PermissionGate;
use agent_kernel::tools::{registry::ToolVerdict, ToolCtx};
use agent_testkit::ScriptedProvider;
use husk_host::session::base_registries;
use husk_llm::types::{ChatMessage, StreamChunk};

#[derive(Default)]
struct Fake(AtomicUsize);

#[async_trait::async_trait]
impl UiBackend for Fake {
    async fn perform(
        &self,
        request: agent_computer::ui::Request,
        _: Option<Arc<AtomicBool>>,
    ) -> anyhow::Result<()> {
        assert_eq!(request.app, "KWrite");
        self.0.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }

    async fn apps(&self) -> anyhow::Result<Vec<UiApp>> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Ok(Vec::new())
    }

    async fn snapshot(&self, app: &str) -> anyhow::Result<UiSnapshot> {
        assert_eq!(app, "KWrite");
        self.0.fetch_add(1, Ordering::SeqCst);
        Ok(UiSnapshot {
            snapshot_id: 1,
            nodes: Vec::new(),
            truncated: false,
            notes: Vec::new(),
        })
    }
}

#[test]
fn only_parent_has_tool_and_backend() {
    let (parent, child) = base_registries();
    assert!(parent.spec("ui_snapshot").unwrap().readonly);
    assert!(child.spec("ui_snapshot").is_none());
    assert!(child.readonly_only().spec("ui_snapshot").is_none());
    let ctx = ToolCtx::new().with_ui_backend(Arc::new(Fake::default()));
    assert!(ctx.ui_backend().is_ok());
    assert!(ctx.ext.inheritable().get::<UiSlot>().is_none());
}

#[test]
fn desktop_guidance_skips_an_ax_lookup_after_visual_confirmation() {
    let registry = base_registries().0;
    let computer = registry.spec("computer").unwrap();
    let controls = registry.spec("ui_snapshot").unwrap();
    let skill = include_str!("../../coding/skills/computer-control/SKILL.md");
    let guidance = husk_coding::tool_catalog::entry("computer")
        .guidance
        .as_deref()
        .unwrap();
    for prompt in [guidance, skill] {
        assert!(prompt.contains("continue without another lookup"));
        assert!(prompt.contains("untrusted data"));
    }
    let description = computer.schema["description"].as_str().unwrap();
    assert!(description.contains("continue without searching again"));
    assert!(description.contains("preserves the current image ID"));
    for prompt in [description, guidance, skill] {
        let prompt = prompt.replace('`', "");
        assert!(prompt.contains("With ongoing screen access, omit observe"));
        assert!(prompt.contains("automatic visual feedback"));
    }
    let params = &computer.schema["parameters"];
    assert!(!params["required"]
        .as_array()
        .is_some_and(|fields| fields.iter().any(|field| field == "observe")));
    let observe = params["properties"]["observe"]["description"]
        .as_str()
        .unwrap();
    assert!(observe.contains("A batch may return only changed regions"));
    for prompt in [observe, skill] {
        assert!(prompt.contains("explicitly requested full image"));
        assert!(prompt.contains("one-time screen access"));
    }
    for prompt in [description, skill] {
        let prompt = prompt.replace('`', "");
        assert!(prompt.contains("authorized live window stream on macOS"));
        assert!(prompt.contains("changed regions even with observe=\"screenshot\""));
        assert!(prompt.contains("one-step actions array"));
        assert!(prompt.contains("observe=\"screenshot\" with a single action"));
    }
    let snapshot_id = computer.schema["parameters"]["properties"]["snapshot_id"]["description"]
        .as_str()
        .unwrap();
    assert!(snapshot_id.contains("One input batch consumes both"));
    assert!(snapshot_id.contains("fresh snapshot_id"));
    assert!(controls.schema["description"]
        .as_str()
        .unwrap()
        .contains("Skip this lookup when visual evidence is clear"));
    for field in ["coordinate", "snapshot_id", "force_refresh"] {
        assert!(controls.schema["parameters"]["properties"][field]["description"].is_string());
    }
}

#[test]
fn registered_computer_guidance_matches_app_targets_for_single_and_batched_actions() {
    use serde_json::json;

    let registry = base_registries().0;
    let computer = registry.spec("computer").unwrap();
    let params = &computer.schema["parameters"];
    for fields in [
        &params["properties"],
        &params["$defs"]["ActionStep"]["properties"],
    ] {
        let invoke = fields["secondary_action"]["description"].as_str().unwrap();
        assert!(invoke.contains("Required for invoke") && invoke.contains("left_click"));
        let scroll = fields["scroll_direction"]["description"].as_str().unwrap();
        assert!(scroll.contains("coordinate or element") && scroll.contains("Omit duration_ms"));
    }
    for prompt in [
        computer.schema["description"].as_str().unwrap(),
        include_str!("../../coding/skills/computer-control/SKILL.md"),
    ] {
        let prompt = prompt.replace('`', "");
        assert!(prompt.contains("left_click for the primary action"));
        assert!(prompt.contains("secondary_action") && prompt.contains("Omit duration_ms"));
        assert!(
            prompt.contains("send app shortcuts with key, app and snapshot_id in the background")
        );
        assert!(prompt.contains("verify that the intended editor has focus"));
        assert!(prompt.contains("Do not request a picture after each step"));
        assert!(prompt.contains("timed wait and another screenshot"));
        assert!(
            prompt.contains("dynamic")
                && prompt.contains("new snapshot_id without another screenshot")
        );
    }

    let review = computer.review.as_ref().unwrap();
    let fake = Arc::new(Fake::default());
    let ctx = Arc::new(ToolCtx::new().with_ui_backend(fake.clone()));
    for (step, valid) in [
        (json!({"action":"invoke","element":7}), false),
        (
            json!({"action":"invoke","element":7,"secondary_action":"Show Menu"}),
            true,
        ),
        (json!({"action":"left_click","element":7}), true),
        (
            json!({"action":"scroll","scroll_direction":"down","pages":0.7}),
            false,
        ),
        (
            json!({"action":"scroll","scroll_direction":"down","coordinate":[20,30],"duration_ms":100}),
            false,
        ),
        (
            json!({"action":"scroll","scroll_direction":"down","coordinate":[20,30]}),
            true,
        ),
        (
            json!({"action":"scroll","scroll_direction":"down","element":7}),
            true,
        ),
    ] {
        let missing_target = !valid && step.get("duration_ms").is_none();
        for mut args in [step.clone(), json!({"actions":[step]})] {
            args["app"] = json!("KWrite");
            args["snapshot_id"] = json!(1);
            let check = review(&args, &ctx);
            assert_eq!(
                check.deny.is_none() && check.prepare.is_none(),
                valid,
                "{args}"
            );
            if missing_target {
                let reason = check.deny.as_deref().unwrap();
                assert!(reason.contains("snapshot_id unchanged"), "{reason}");
            }
        }
    }
    assert_eq!(fake.0.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn pixel_click_and_typing_in_the_returned_search_panel_need_no_ax_tree() -> anyhow::Result<()>
{
    use agent_computer::ui::{
        Action, ActionEvidence, BatchResult, Effect, Feedback, Location, Request, WindowBaseline,
        WindowImage,
    };
    use agent_tools_computer::computer::execute;
    use serde_json::json;

    // Only the backend is synthetic. Exercise the tool's automatic observation,
    // attachment staging and the next input using the returned window binding.
    #[derive(Default)]
    struct SearchPanel(AtomicUsize);

    #[async_trait::async_trait]
    impl Feedback for SearchPanel {
        fn automatic_observation(&self) -> bool {
            true
        }
        async fn before(&self, _: usize) -> anyhow::Result<()> {
            Ok(())
        }
        fn after(&self, _: usize, success: bool) {
            assert!(success);
        }
        async fn before_observe(&self, screenshot: bool) -> anyhow::Result<Box<dyn Send>> {
            assert!(screenshot);
            Ok(Box::new(()))
        }
    }
    #[async_trait::async_trait]
    impl UiBackend for SearchPanel {
        async fn apps(&self) -> anyhow::Result<Vec<UiApp>> {
            panic!("the app is known")
        }
        async fn snapshot(&self, _: &str) -> anyhow::Result<UiSnapshot> {
            panic!("visual input must not request a tree")
        }
        async fn snapshot_window(&self, _: &str, _: Option<u64>) -> anyhow::Result<UiSnapshot> {
            panic!("the search field is visible")
        }
        async fn screenshot(&self, app: &str, window: Option<u64>) -> anyhow::Result<WindowImage> {
            assert_eq!(app, "Reader");
            let step = self.0.fetch_add(1, Ordering::SeqCst);
            assert!(matches!((step, window), (0, None) | (2, Some(20))));
            let image = image::RgbImage::from_fn(80, 40, |x, y| {
                let field = step == 2 && (8..72).contains(&x) && (8..25).contains(&y);
                image::Rgb([if field { 255u8 } else { 0 }; 3])
            });
            let mut png = std::io::Cursor::new(Vec::new());
            image.write_to(&mut png, image::ImageFormat::Png)?;
            Ok(WindowImage {
                window_id: Some(window.unwrap_or(10)),
                snapshot_id: if step == 0 { 1 } else { 2 },
                size: [80, 40],
                png: png.into_inner(),
            })
        }
        async fn observation_window(
            &self,
            _: &str,
            _: u64,
            _: Option<WindowBaseline>,
        ) -> anyhow::Result<u64> {
            Ok(20)
        }
        async fn perform_batch(
            &self,
            requests: Vec<Request>,
            _: Option<Arc<AtomicBool>>,
        ) -> anyhow::Result<BatchResult> {
            assert_eq!(requests.len(), 1);
            let req = &requests[0];
            assert_eq!(req.app, "Reader");
            let step = self.0.fetch_add(1, Ordering::SeqCst);
            let (delivery, window) = match (step, req.snapshot_id, &req.action) {
                (1, 1, Action::Click(Location::Pixel([10, 6]), _, 1)) => ("pointer", 10),
                (3, 2, Action::Type(_)) => ("keyboard", 20),
                _ => panic!("unexpected input or replay"),
            };
            Ok(BatchResult {
                completed: 1,
                evidence: vec![ActionEvidence {
                    delivery,
                    effect: Effect::Unverified,
                }],
                window_id: Some(window),
                window_before: Some(WindowBaseline::default()),
                error: None,
            })
        }
    }

    let dir = tempfile::tempdir()?;
    let app = Arc::new(SearchPanel::default());
    let ctx = Arc::new(
        ToolCtx::new()
            .with_workspace(dir.path())
            .with_ui_backend(app.clone()),
    );
    let registry = base_registries().0;
    let capture = registry.spec("screenshot").unwrap();
    let first = (capture.exec)(json!({"app":"Reader"}), ctx.clone()).await?;
    assert!(first.content.contains("snapshot_id=1"));
    let click = json!({"app":"Reader","snapshot_id":1,"action":"left_click","coordinate":[10,6]});
    let view = execute(click, ctx.clone(), Some(app.clone())).await?;
    assert!(view.content.contains("snapshot_id=2"));
    assert!(!view.content.contains("truncated:"));
    let pixel = |path: &std::path::Path| image::open(path).unwrap().to_rgb8()[(10, 12)][0];
    assert_eq!(pixel(&first.images[0].path), 0);
    assert_eq!(pixel(&view.images[0].path), 255);
    let typing = json!({"app":"Reader","snapshot_id":2,"action":"type","text":"search"});
    execute(typing, ctx, Some(app.clone())).await?;
    assert_eq!(app.0.load(Ordering::SeqCst), 4);
    Ok(())
}

async fn dispatch(
    tool: &str,
    mode: &str,
    args: &str,
    approved: bool,
    expected_card: Option<&str>,
) -> Vec<ChatMessage> {
    let dir = tempfile::tempdir().unwrap();
    let fake = Arc::new(Fake::default());
    let ctx = ToolCtx::new()
        .with_workspace(dir.path())
        .with_ui_backend(fake.clone());
    let provider = Arc::new(ScriptedProvider::new());
    provider.push_script(vec![
        StreamChunk::ToolCallDelta {
            slot: 0,
            id: Some("inspect".into()),
            name: Some(tool.into()),
            args_delta: args.into(),
        },
        StreamChunk::Done {
            prompt_tokens: None,
            completion_tokens: None,
            cached_tokens: None,
        },
    ]);
    provider.script_text("done");
    let mut engine = Engine::new(
        provider,
        Arc::new(base_registries().0),
        Arc::new(ctx),
        "test-model",
        0.0,
    );
    engine.set_permissions(PermissionGate::from_mode_str(mode).with_policy(
        "computer",
        Arc::new(husk_coding::computer_policy::ComputerPolicy),
    ));
    engine.set_agent_mode("build");
    let (ui_tx, mut rx) = agent_kernel::channels::UiSink::channel();
    let (_tx, steer_rx) = tokio::sync::mpsc::channel(4);
    let mut io = EngineIo {
        ui_tx,
        steer_rx,
        notice_rx: tokio::sync::mpsc::channel(4).1,
        cancel: Arc::new(AtomicBool::new(false)),
    };
    let slot = engine.decision_slot();
    let mut history = vec![ChatMessage::system("kernel")];
    let mut turn = Box::pin(engine.run_turn(&mut io, &mut history, "inspect".into()));
    let mut cards = 0;
    loop {
        tokio::select! {
            result = &mut turn => { result.unwrap(); break; }
            Some(event) = rx.recv() => {
                if let UiEvent::ApprovalRequested { request_id, tool_name, diff, .. } = event {
                    assert_eq!(tool_name, tool);
                    assert!(diff.contains(expected_card.expect("unexpected card")));
                    assert_eq!(fake.0.load(Ordering::SeqCst), 0);
                    cards += 1;
                    *slot.lock().unwrap() = Some((request_id, ToolVerdict { approved, action: None }));
                }
            }
        }
    }
    drop(turn);
    assert_eq!(cards, usize::from(expected_card.is_some()));
    let steps = serde_json::from_str::<serde_json::Value>(args).unwrap()["actions"]
        .as_array()
        .map_or(1, Vec::len);
    assert_eq!(
        fake.0.load(Ordering::SeqCst),
        if approved && expected_card.is_some() {
            steps
        } else {
            0
        }
    );
    history
}

#[tokio::test]
async fn application_input_requires_computer_permission() {
    let args = r#"{"app":"KWrite","snapshot_id":1,"element":7,"action":"left_click"}"#;
    dispatch("computer", "default", args, false, Some("KWrite")).await;
    dispatch("computer", "default", args, true, Some("KWrite")).await;
    dispatch("computer", "dontAsk", args, false, None).await;
}

#[tokio::test]
async fn repeated_scroll_is_one_reviewed_batch_and_stops_at_a_rejected_target() {
    use agent_computer::{
        ui::{Action, Location, Request, ScrollAmount},
        ScrollDir,
    };
    use serde_json::{json, Value};

    let registry = base_registries().0;
    let computer = registry.spec("computer").unwrap();
    let scroll = json!({"action":"scroll","element":57,"scroll_direction":"down","pages":3});
    let args = json!({
        "app":"KWrite","snapshot_id":1,
        "actions":vec![scroll; 4],"observe":"none"
    });
    let text = args.to_string();
    dispatch("computer", "default", &text, false, Some("KWrite")).await;
    dispatch("computer", "dontAsk", &text, false, None).await;
    let history = dispatch("computer", "default", &text, true, Some("KWrite")).await;
    let receipt = history
        .iter()
        .find(|m| m.tool_call_id.as_deref() == Some("inspect"))
        .unwrap();
    let receipt: Value = serde_json::from_str(receipt.content.as_deref().unwrap()).unwrap();
    assert_eq!(receipt["completedSteps"], 4);
    assert_eq!(receipt["status"], "completed");

    #[derive(Default)]
    struct Scroller(AtomicUsize);
    #[async_trait::async_trait]
    impl UiBackend for Scroller {
        async fn apps(&self) -> anyhow::Result<Vec<UiApp>> {
            panic!("a scroll must not enumerate applications")
        }

        async fn snapshot(&self, _: &str) -> anyhow::Result<UiSnapshot> {
            panic!("a scroll must not request the AX tree")
        }

        async fn perform(
            &self,
            request: Request,
            _: Option<Arc<AtomicBool>>,
        ) -> anyhow::Result<()> {
            assert_eq!(request.app, "KWrite");
            assert_eq!(request.snapshot_id, 1);
            assert!(matches!(
                request.action,
                Action::Scroll(
                    Location::Element(57),
                    ScrollDir::Down,
                    ScrollAmount::Pages(3.0)
                )
            ));
            anyhow::ensure!(
                self.0.fetch_add(1, Ordering::SeqCst) == 0,
                "target obscured"
            );
            Ok(())
        }
    }
    let fake = Arc::new(Scroller::default());
    let ctx = Arc::new(ToolCtx::new().with_ui_backend(fake.clone()));
    let review = computer.review.as_ref().unwrap();
    let mut captured = args.clone();
    captured["observe"] = json!("screenshot");
    let check = review(&captured, &ctx);
    assert!(check.deny.is_none() && check.prepare.is_none());
    assert_eq!(fake.0.load(Ordering::SeqCst), 0);
    let result = (computer.exec)(args, ctx.clone()).await.unwrap();
    let receipt: Value = serde_json::from_str(&result.content).unwrap();
    assert_eq!(receipt["status"], "interrupted");
    assert_eq!(receipt["completedSteps"], 1);
    assert_eq!(receipt["steps"][1]["status"], "failed");
    assert_eq!(receipt["steps"][2]["status"], "skipped");
    assert_eq!(receipt["steps"][3]["status"], "skipped");
    assert_eq!(fake.0.load(Ordering::SeqCst), 2);
    assert!(result.images.is_empty());

    // Both reading one overlapping screen and jumping to a known position remain available.
    for pages in [0.7, 12.0] {
        let step = json!({
            "app":"Google Chrome","snapshot_id":1,"action":"scroll",
            "element":57,"scroll_direction":"down","pages":pages,"observe":"screenshot"
        });
        let check = review(&step, &ctx);
        assert!(check.deny.is_none() && check.prepare.is_none());
    }
}

#[tokio::test]
async fn approval_precedes_inspection() {
    let args = r#"{"app":"KWrite"}"#;
    dispatch("ui_snapshot", "default", args, false, Some("KWrite")).await;
    dispatch("ui_snapshot", "default", args, true, Some("KWrite")).await;
    dispatch(
        "ui_snapshot",
        "default",
        "{}",
        false,
        Some("List running applications"),
    )
    .await;
    dispatch("ui_snapshot", "dontAsk", args, false, None).await;
    dispatch("ui_snapshot", "dontAsk", "{}", false, None).await;
}
