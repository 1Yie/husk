//! Live panel observation tests. The existing-panel test simulates dispatch.
//! Only the disposable HuskTileFixture tests send actual input.
#![cfg(target_os = "macos")]
use agent_capabilities::{UiCtx, WorkspaceCtx};
use agent_computer::ui::*;
use agent_kernel::tools::ToolCtx;
use anyhow::Result;
use std::sync::{atomic::AtomicBool, Arc};

struct OpenPanel {
    native: Arc<dyn UiBackend>,
    parent: u64,
    panel: u64,
    failed_press: bool,
}
#[async_trait::async_trait]
impl UiBackend for OpenPanel {
    async fn apps(&self) -> Result<Vec<UiApp>> {
        unreachable!()
    }
    async fn snapshot(&self, _: &str) -> Result<UiSnapshot> {
        unreachable!()
    }
    async fn perform_batch(
        &self,
        requests: Vec<Request>,
        _: Option<Arc<AtomicBool>>,
    ) -> Result<BatchResult> {
        assert_eq!(requests.len(), 1);
        if self.failed_press {
            return Ok(BatchResult {
                completed: 0,
                window_id: Some(self.parent),
                window_before: None,
                error: Some(BatchFailure::ActionFailed("AXPress failed".into())),
                evidence: Vec::new(),
            });
        }
        Ok(BatchResult {
            completed: 1,
            window_id: Some(self.parent),
            window_before: None,
            error: None,
            evidence: vec![ActionEvidence {
                delivery: "pointer",
                effect: Effect::Unverified,
            }],
        })
    }
    async fn observation_window(
        &self,
        app: &str,
        original: u64,
        before: Option<WindowBaseline>,
    ) -> Result<u64> {
        self.native.observation_window(app, original, before).await
    }
    async fn screenshot(&self, app: &str, window: Option<u64>) -> Result<WindowImage> {
        assert_eq!(window, Some(self.panel));
        let shot = self.native.screenshot(app, window).await?;
        assert_eq!(shot.window_id, window);
        // A lower-left click must map into the panel, never the document.
        let [w, h] = shot.size;
        let pixel = [(w / 4) as i32, (h * 93 / 100) as i32];
        let click = self
            .native
            .screen_point(app, shot.snapshot_id, Location::Pixel(pixel))
            .unwrap();
        assert_eq!(click.window, window);
        let [x, y, width, height] = click.bounds;
        assert!(((click.position[0] - x) / width - 0.25).abs() < 0.01);
        assert!(((click.position[1] - y) / height - 0.93).abs() < 0.01);
        println!(
            "Mapped {pixel:?} to {:?} in {:?}",
            click.position, click.bounds
        );
        Ok(shot)
    }
}

#[tokio::test]
#[ignore = "requires an open file panel and screen recording"]
async fn panel_png_reaches_computer_result() -> Result<()> {
    check_panel(false, false).await?;
    check_panel(false, true).await?;
    // AXPress can report an error after the sheet has appeared. A fresh
    // capture should still reach the caller, with an interrupted receipt.
    check_panel(true, true).await
}

fn interrupted_observation(content: &str) -> Result<String> {
    let receipt: serde_json::Value = serde_json::from_str(content)?;
    assert_eq!(receipt["status"], "interrupted");
    assert_eq!(receipt["completedSteps"], 0);
    assert_eq!(receipt["steps"].as_array().unwrap().len(), 1);
    assert_eq!(receipt["steps"][0]["action"], "left_click");
    assert_eq!(receipt["steps"][0]["status"], "failed");
    Ok(receipt["observation"].as_str().unwrap().to_owned())
}

#[derive(Clone)]
struct ApprovedWindow;
impl husk_device::desktop::InputControl for ApprovedWindow {
    type Permission = ();
    fn input_permission(&self, _: &str, _: Option<(&str, bool)>) -> Option<()> {
        Some(())
    }
    fn automatic_observation(&self) -> bool {
        true
    }
    fn stop(self) {}
}

async fn check_panel(failed_press: bool, automatic: bool) -> Result<()> {
    let app = std::env::var("HUSK_TEST_PANEL_APP")?;
    let parent = std::env::var("HUSK_TEST_PARENT_ID")?.parse()?;
    let panel = std::env::var("HUSK_TEST_PANEL_ID")?.parse()?;
    let root = tempfile::tempdir()?;
    let ctx = Arc::new(
        ToolCtx::new()
            .with_workspace(root.path())
            .with_ui_backend(Arc::new(OpenPanel {
                parent,
                panel,
                failed_press,
                native: detect_backend(),
            })),
    );
    let mut args = serde_json::json!({
        "app": app, "snapshot_id": 2, "action": "left_click",
        "coordinate": [172, 20]
    });
    if !automatic {
        args["observe"] = serde_json::json!("screenshot");
    }
    let mut registry = agent_kernel::tools::ToolRegistry::default();
    let _turn = husk_device::desktop::DesktopSession::install(
        |spec| registry.register(spec),
        ApprovedWindow,
    )
    .turn();
    let result = (registry.spec("computer").unwrap().exec)(args, ctx).await?;
    let observation = if failed_press {
        interrupted_observation(&result.content)?
    } else {
        result.content
    };
    assert!(observation.contains(&format!("window_id=\"{panel}\"")));
    assert_eq!(result.images.len(), 1);
    let image = image::open(&result.images[0].path)?;
    if let Ok(path) = std::env::var("HUSK_TEST_PANEL_PREVIEW") {
        image.thumbnail(750, 500).save(path)?;
    }
    if let Ok(expected) = std::env::var("HUSK_TEST_PANEL_ASPECT") {
        let aspect = expected.parse::<f64>()?;
        assert!((image.width() as f64 / image.height() as f64 - aspect).abs() < 0.01);
    }
    println!(
        "Returned window {panel} PNG {}x{}, auto={automatic} failed_press={failed_press}",
        image.width(),
        image.height()
    );
    Ok(())
}

#[cfg(feature = "observation-metrics")]
#[tokio::test]
#[ignore = "requires the isolated scroll fixture, Accessibility and Screen Recording"]
async fn visual_scroll_in_a_background_window() -> Result<()> {
    use image::GenericImageView;
    let app = std::env::var("HUSK_TEST_PANEL_APP")?;
    assert_eq!(app, "HuskTileFixture");
    let parent = std::env::var("HUSK_TEST_PARENT_ID")?.parse()?;
    let native = detect_backend();
    let first = native.screenshot(&app, Some(parent)).await?;
    assert_eq!(first.window_id, Some(parent));
    let green = |image: &image::DynamicImage| {
        let [r, g, b, _] = image.get_pixel(image.width() / 2, image.height() * 3 / 4).0;
        g > 100 && g.saturating_sub(r) > 50 && g.saturating_sub(b) > 30
    };
    assert!(!green(&image::load_from_memory(&first.png)?));
    let root = tempfile::tempdir()?;
    let ctx = Arc::new(
        ToolCtx::new()
            .with_workspace(root.path())
            .with_ui_backend(native.clone()),
    );
    let args = serde_json::json!({
        "app": app, "snapshot_id": first.snapshot_id, "action": "scroll",
        "coordinate": [600, 400], "scroll_direction": "down", "pages": 0.7,
        "observe": "screenshot"
    });
    let result = agent_tools_computer::computer::execute(args, ctx, None).await?;
    assert!(result.content.contains(&format!("window_id=\"{parent}\"")));
    assert_eq!(result.images.len(), 1);
    assert!(green(&image::open(&result.images[0].path)?));
    assert_eq!(agent_computer::metrics::counts()[0], 0);
    assert!(native
        .screen_point(&app, first.snapshot_id, Location::Pixel([600, 400]))
        .is_none());
    Ok(())
}

/// The fixture presents an in-window layer or an independent sheet one second
/// after its New Folder button is pressed. Never send input to arbitrary apps.
#[tokio::test]
#[ignore = "requires the isolated HuskTileFixture test app, Accessibility and Screen Recording"]
async fn delayed_panel_after_one_click() -> Result<()> {
    use image::GenericImageView;
    let app = std::env::var("HUSK_TEST_PANEL_APP")?;
    assert_eq!(app, "HuskTileFixture");
    let number = |key| std::env::var(key).unwrap().parse::<u64>().unwrap();
    let (parent, panel) = (number("HUSK_TEST_PARENT_ID"), number("HUSK_TEST_PANEL_ID"));
    let root = tempfile::tempdir()?;
    let native = detect_backend();
    let first = native.screenshot(&app, Some(parent)).await?;
    assert_eq!(first.window_id, Some(parent));
    let id = first.snapshot_id;
    let point = [
        first.size[0] as u64 * number("HUSK_TEST_CLICK_X") / 10000,
        first.size[1] as u64 * number("HUSK_TEST_CLICK_Y") / 10000,
    ];
    drop(first);
    let ctx = Arc::new(
        ToolCtx::new()
            .with_workspace(root.path())
            .with_ui_backend(native.clone()),
    );
    let start = std::time::Instant::now();
    let args = serde_json::json!({
        "app": app, "snapshot_id": id, "action": "left_click",
        "coordinate": point, "observe": "screenshot"
    });
    let result = agent_tools_computer::computer::execute(args, ctx, None).await?;
    let elapsed = start.elapsed().as_millis();
    assert_eq!(result.images.len(), 1, "{}", result.content);
    // A delivered AXPress can still report an error. The fixture independently
    // checks the press count. Read IDs from the decoded observation in either case.
    let observation = if result.content.trim_start().starts_with('{') {
        interrupted_observation(&result.content)?
    } else {
        result.content
    };
    assert!(
        observation.contains(&format!("window_id=\"{panel}\"")),
        "{observation}"
    );
    let image = image::open(&result.images[0].path)?;
    let [r, g, b, _] = image.get_pixel(image.width() / 2, image.height() / 2).0;
    let transient = number("HUSK_TEST_DURATION_MS") > 0;
    println!("elapsed={elapsed}ms rgb={r},{g},{b} {observation}");
    assert_eq!(
        g > 130 && g.saturating_sub(r) > 70 && g.saturating_sub(b) > 30,
        !transient
    );
    if transient {
        assert!(observation.contains("reverted"));
    }
    let new_id = observation
        .split("snapshot_id=")
        .nth(1)
        .unwrap()
        .split_whitespace()
        .next()
        .unwrap()
        .parse()?;
    assert_ne!(id, new_id);
    assert!(native
        .screen_point(&app, id, Location::Pixel([1, 1]))
        .is_none());
    assert_eq!(
        native
            .screen_point(&app, new_id, Location::Pixel([1, 1]))
            .unwrap()
            .window,
        Some(panel)
    );
    Ok(())
}

#[cfg(feature = "observation-metrics")]
#[async_trait::async_trait]
impl Feedback for ApprovedWindow {
    fn automatic_observation(&self) -> bool {
        true
    }
    async fn before(&self, _: usize) -> Result<()> {
        unreachable!()
    }
    fn after(&self, _: usize, _: bool) {
        unreachable!()
    }
    async fn before_observe(&self, _: bool) -> Result<Box<dyn Send>> {
        unreachable!()
    }
}

/// Measure the actual approved tool path and the single-PNG transport, without
/// logging screenshots, application content, input or accessibility values.
#[cfg(feature = "observation-metrics")]
#[tokio::test]
#[ignore = "scripts/check-window-observer.py --benchmark only"]
async fn visual_feedback_metrics() -> Result<()> {
    fn usage() -> (f64, i64) {
        // SAFETY: getrusage initializes the whole struct on success.
        let mut usage = std::mem::MaybeUninit::uninit();
        assert_eq!(
            unsafe { libc::getrusage(libc::RUSAGE_SELF, usage.as_mut_ptr()) },
            0
        );
        let u = unsafe { usage.assume_init() };
        let seconds = |v: libc::timeval| v.tv_sec as f64 + v.tv_usec as f64 / 1e6;
        (seconds(u.ru_utime) + seconds(u.ru_stime), u.ru_maxrss)
    }
    let app = std::env::var("HUSK_TEST_PANEL_APP")?;
    assert_eq!(app, "HuskTileFixture");
    let number = |key| std::env::var(key).unwrap().parse::<u64>().unwrap();
    let parent = number("HUSK_TEST_PARENT_ID");
    let root = tempfile::tempdir()?;
    let native = detect_backend();
    let ctx = Arc::new(
        ToolCtx::new()
            .with_workspace(root.path())
            .with_ui_backend(native.clone()),
    );
    let mut registry = agent_kernel::tools::ToolRegistry::default();
    let _turn = husk_device::desktop::DesktopSession::install(
        |spec| registry.register(spec),
        ApprovedWindow,
    )
    .turn();
    let mut samples = Vec::new();
    use std::io::Write;
    let fd = number("HUSK_TEST_PNG_FD");
    anyhow::ensure!(fd > 2);
    let mut pipe = std::fs::OpenOptions::new()
        .write(true)
        .open(format!("/dev/fd/{fd}"))?;
    let (mut bytes, mut area) = (0, 0u64);
    let mut transmit = |png: Vec<u8>| -> Result<()> {
        bytes += png.len();
        pipe.write_all(&u32::try_from(png.len())?.to_be_bytes())?;
        pipe.write_all(&png)?;
        Ok(())
    };
    let cpu = usage().0;
    let wall = std::time::Instant::now();
    let first = native
        .observe_window(&app, Some(parent), Arc::new(ApprovedWindow), None)
        .await?;
    let [w, h] = first.size.map(u64::from);
    let mut id = first.snapshot_id;
    let point = [
        w * number("HUSK_TEST_CLICK_X") / 10000,
        h * number("HUSK_TEST_CLICK_Y") / 10000,
    ];
    transmit(first.png)?;
    native.acknowledge_image(id);
    let [_, _, _, startup_dirty, startup_pixels] = agent_computer::metrics::encodings();
    let mut focused = false;
    for _ in 0..20 {
        let args = serde_json::json!({"app":app,"snapshot_id":id,"action":"left_click","coordinate":point});
        let start = std::time::Instant::now();
        let result = (registry.spec("computer").unwrap().exec)(args, ctx.clone()).await?;
        samples.push(start.elapsed().as_micros());
        assert_eq!(
            result.images.len(),
            1,
            "missing visual feedback: {}",
            result.content
        );
        focused |= result.content.contains("editable_field_focused")
            && result.content.contains(r#""changed_regions":[{"#);
        id = result
            .content
            .split("snapshot_id=")
            .nth(1)
            .unwrap()
            .split_whitespace()
            .next()
            .unwrap()
            .parse()?;
        let file = &result.images[0].path;
        let (iw, ih) = image::image_dimensions(file)?;
        area += u64::from(iw) * u64::from(ih);
        transmit(std::fs::read(file)?)?;
    }
    let spec = agent_tools_computer::ui::spec::<ToolCtx>();
    let mut suppressed = 0;
    for _ in 0..3 {
        let args = serde_json::json!({"app":app,"window_id":parent.to_string(),"query":"Search"});
        let result = (spec.exec)(args, ctx.clone()).await?;
        suppressed += usize::from(result.content.contains("new_information"));
    }
    let (used, peak) = usage();
    let elapsed = wall.elapsed().as_secs_f64();
    samples.sort_unstable();
    let [trees, local, still_requests, frames, before, after] = agent_computer::metrics::counts();
    let [still, stream, keyframes, dirty, pixels] = agent_computer::metrics::encodings();
    let dirty = dirty - startup_dirty;
    let pixels = pixels - startup_pixels;
    anyhow::ensure!(pixels > 0 && stream + still >= 21);
    println!("clicks n=20 frames={frames} still_requests={still_requests} still_encodes={still} stream_encodes={stream} keyframes={keyframes} png={bytes} image_area={:.3}% selected_dirty={:.3}% rects={before}->{after} trees={trees} local={local} query_repeats_suppressed={suppressed} p50={}us p95={}us cpu={:.3}s ({:.1}% of one core) rss={}KiB editable_focus={focused}",
        100.*area as f64/(20*w*h) as f64,100.*dirty as f64/pixels as f64,samples[9],samples[18],used-cpu,100.*(used-cpu)/elapsed,peak/1024);
    native.stop_observing();
    anyhow::ensure!(focused, "missing editor focus event with a changed region");
    Ok(())
}

#[cfg(feature = "observation-metrics")]
#[tokio::test]
#[ignore = "requires the isolated HuskTileFixture and Screen Recording"]
async fn window_image_needs_no_tree() -> Result<()> {
    let app = std::env::var("HUSK_TEST_PANEL_APP")?;
    assert_eq!(app, "HuskTileFixture");
    let parent = std::env::var("HUSK_TEST_PARENT_ID")?.parse()?;
    let native = detect_backend();
    let image = native
        .observe_window(&app, Some(parent), Arc::new(ApprovedWindow), None)
        .await?;
    native.acknowledge_image(image.snapshot_id);
    let [still, stream, keyframes, ..] = agent_computer::metrics::encodings();
    assert_eq!(
        (still, stream, keyframes),
        (0, 1, 1),
        "first view must start the authorized stream"
    );
    assert_eq!(image.window_id, Some(parent));
    assert!(image.png.starts_with(b"\x89PNG\r\n\x1a\n"));
    assert_eq!(agent_computer::metrics::counts()[0], 0);
    let point = native
        .screen_point(&app, image.snapshot_id, Location::Pixel([10, 10]))
        .unwrap();
    assert_eq!(point.window, Some(parent));
    assert!(native
        .screen_point(&app, image.snapshot_id, Location::Element(0))
        .is_none());
    native.clear();
    assert!(native
        .screen_point(&app, image.snapshot_id, Location::Pixel([10, 10]))
        .is_none());
    Ok(())
}

#[cfg(feature = "observation-metrics")]
#[tokio::test]
#[ignore = "requires the isolated HuskTileFixture and Screen Recording"]
async fn request_refresh_uses_the_parked_window() -> Result<()> {
    use husk_device::{NativeTurn, WINDOW_UPDATE};
    use serde_json::json;
    let app = std::env::var("HUSK_TEST_PANEL_APP")?;
    assert_eq!(app, "HuskTileFixture");
    let window = std::env::var("HUSK_TEST_PARENT_ID")?;
    let root = tempfile::tempdir()?;
    let device = NativeTurn::new(root.path(), -1, false).map_err(anyhow::Error::msg)?;
    let started = std::time::Instant::now();
    let initial = device
        .execute_claim("screenshot", json!({"app":app,"window_id":window}), true)
        .await
        .map_err(|error| {
            anyhow::anyhow!(
                "initial observation: {error}, counts={:?}",
                agent_computer::metrics::counts()
            )
        })?;
    let identifier = |text: &str| {
        text.split("snapshot_id=")
            .nth(1)
            .unwrap()
            .split_whitespace()
            .next()
            .unwrap()
            .parse::<u64>()
            .unwrap()
    };
    let complete = |bytes: &[u8]| {
        image::load_from_memory(bytes)
            .unwrap()
            .to_rgb8()
            .pixels()
            .filter(|p| p[0] < 60 && p[1] > 130 && p[2] < 115)
            .count()
            > 256
    };
    assert!(!complete(initial.image.as_deref().unwrap()));
    let first_view = started.elapsed();
    let before = identifier(&initial.text);
    // The fixture updates itself between calls. Wait for the fixture's
    // completion event, independently of the observer's own scheduling.
    let trigger = std::path::PathBuf::from(std::env::var("HUSK_TEST_TRIGGER")?);
    std::fs::File::create_new(&trigger)?;
    let log = trigger.with_file_name("log");
    let now = std::time::Instant::now();
    while !std::fs::read_to_string(&log)?
        .lines()
        .any(|s| s == "presented")
    {
        anyhow::ensure!(now.elapsed().as_secs() < 8, "fixture did not present");
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    let update = || device.execute_claim(WINDOW_UPDATE, json!({"app":app,"replace":true}), true);
    let presented = std::time::Instant::now();
    let fresh = update().await.map_err(anyhow::Error::msg)?;
    println!(
        "first view {first_view:?}, completed document in {:?}",
        presented.elapsed()
    );
    assert!(complete(fresh.image.as_deref().expect("late document")));
    assert_ne!(identifier(&fresh.text), before);
    assert!(fresh.text.contains(&format!("window_id=\"{window}\"")));
    assert!(fresh.text.contains("\"view\":\"full\""));
    // A fully covered macOS window can recompose its corners and solid
    // fill one second after display. Exercise both sides of that boundary.
    let immediate = update().await.map_err(anyhow::Error::msg)?;
    assert!(immediate.image.is_none() && immediate.text.is_empty());
    tokio::time::sleep(std::time::Duration::from_millis(1250).saturating_sub(presented.elapsed()))
        .await;
    let quiet = update().await.map_err(anyhow::Error::msg)?;
    assert!(quiet.image.is_none() && quiet.text.is_empty());
    assert_eq!(&agent_computer::metrics::encodings()[..3], &[0, 2, 2]);
    assert_eq!(agent_computer::metrics::counts()[0], 0);
    device.stop();
    assert!(update().await.is_err());
    Ok(())
}
