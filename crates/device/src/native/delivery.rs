use crate::native::{NativeContext, NativeTurn};
use agent_capabilities::{UiCtx, WorkspaceCtx, WorkspacePaths};
use agent_computer::ui::*;
use serde_json::json;
use std::{
    io::Cursor,
    path::Path,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering::Relaxed},
        Arc,
    },
};

// The tree always reports unchanged. Only the returned PNG can reveal
// whether the content moved, independently of a blinking counter.
#[derive(Default)]
struct Reader {
    accepted: AtomicU64,
    cleared: AtomicU64,
    observed: AtomicU64,
    window: AtomicU64,
    snapshot: AtomicU64,
    wheels: AtomicU64,
    offset: AtomicU64,
}

#[async_trait::async_trait]
impl UiBackend for Reader {
    async fn apps(&self) -> anyhow::Result<Vec<UiApp>> {
        unreachable!()
    }
    async fn snapshot(&self, _: &str) -> anyhow::Result<UiSnapshot> {
        unreachable!()
    }
    fn screen_point(&self, _: &str, id: u64, _: Location) -> Option<ScreenPoint> {
        (id == self.snapshot.load(Relaxed)).then(|| ScreenPoint {
            position: [120., 100.],
            window: Some(self.window.load(Relaxed)),
            bounds: [0., 0., 240., 160.],
            active: false,
        })
    }
    fn acknowledge_image(&self, id: u64) {
        self.accepted.store(id, Relaxed);
    }
    fn clear(&self) {
        self.cleared.fetch_add(1, Relaxed);
    }
    async fn observe_window(
        &self,
        name: &str,
        window: Option<u64>,
        grant: Arc<dyn Feedback>,
        _: Option<Arc<AtomicBool>>,
    ) -> anyhow::Result<WindowImage> {
        grant.check_observe()?;
        assert!(grant.before(0).await.is_err());
        self.observed.fetch_add(1, Relaxed);
        self.screenshot(name, window).await
    }
    async fn refresh_window(
        &self,
        app: &str,
        repair: bool,
        replace: bool,
    ) -> anyhow::Result<Option<(WindowImage, String)>> {
        assert_eq!(app, "Reader");
        assert!(replace);
        if !repair && self.offset.load(Relaxed) == 0 {
            return Ok(None);
        }
        Ok(Some((
            self.screenshot(app, None).await?,
            r#"{"view":"full"}"#.to_owned(),
        )))
    }
    async fn screenshot(&self, _: &str, _: Option<u64>) -> anyhow::Result<WindowImage> {
        let snapshot_id = self.snapshot.fetch_add(1, Relaxed) + 1;
        let offset = self.offset.load(Relaxed) as u32;
        let mut image = image::RgbaImage::from_fn(240, 160, |x, y| {
            let color = if x > 60 && (y + offset) % 12 < 4 {
                30
            } else {
                255
            };
            image::Rgba([color, color, color, 255])
        });
        image.put_pixel(128, 44, image::Rgba([snapshot_id as u8, 0, 0, 255]));
        let mut png = Cursor::new(Vec::new());
        image.write_to(&mut png, image::ImageFormat::Png)?;
        Ok(WindowImage {
            window_id: Some(self.window.load(Relaxed)),
            snapshot_id,
            png: png.into_inner(),
            size: [240, 160],
        })
    }
    async fn perform_batch(
        &self,
        requests: Vec<Request>,
        _: Option<Arc<AtomicBool>>,
    ) -> anyhow::Result<BatchResult> {
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].snapshot_id, self.snapshot.load(Relaxed));
        let delivery = match requests[0].action {
            Action::Scroll(..) => {
                self.wheels.fetch_add(1, Relaxed);
                "wheel"
            }
            Action::Click(..) => "pointer",
            Action::Wait(_) => "wait",
            _ => unreachable!(),
        };
        Ok(BatchResult {
            completed: 1,
            evidence: vec![ActionEvidence {
                delivery,
                effect: Effect::Unchanged,
            }],
            error: None,
            window_id: Some(self.window.load(Relaxed)),
            window_before: Some(WindowBaseline::default()),
        })
    }
}

fn turn(root: &Path, reader: &Arc<Reader>) -> NativeTurn {
    let root = root.canonicalize().unwrap();
    let cancel = Arc::new(AtomicBool::new(false));
    let mut ctx = NativeContext {
        ext: Default::default(),
        cancel: cancel.clone(),
    }
    .with_workspace(&root)
    .with_ui_backend(reader.clone());
    ctx.install_paths(agent_paths::AppPaths::new(
        root.clone(),
        root.clone(),
        crate::profile::workspace_dir_name(),
    ));
    let automatic = Arc::new(AtomicBool::new(false));
    let session = crate::desktop::DesktopSession::install::<NativeContext>(
        |_| {},
        super::WindowLease {
            cancel: cancel.clone(),
            automatic: automatic.clone(),
        },
    );
    session.install_observation(&mut ctx);
    ctx.ext.insert(Arc::new(super::ScreenshotFiles::default()));
    ctx.ext.insert(Arc::new(super::PendingImage::default()));
    NativeTurn {
        automatic,
        root,
        cancel,
        page: None,
        _desktop: None,
        tools: [
            ("screenshot", agent_tools_computer::screenshot::spec()),
            ("computer", agent_tools_computer::computer::spec()),
        ]
        .into(),
        ctx: Arc::new(ctx),
        serial: Default::default(),
    }
}

#[tokio::test]
async fn only_a_delivered_frame_advances_the_baseline() {
    let dir = tempfile::tempdir().unwrap();
    let reader = Arc::new(Reader::default());
    let device = turn(dir.path(), &reader);
    let capture = |auto| device.prepare_claim("screenshot", json!({"app":"Reader"}), auto, false);
    let (output, guard) = capture(true).await.unwrap();
    assert!(output.image.is_some());
    assert!(output
        .text
        .starts_with(agent_tools_computer::screenshot::ATTACHED));
    assert_eq!(reader.observed.load(Relaxed), 1);
    assert_eq!(reader.accepted.load(Relaxed), 0);
    assert!(device.serial.try_lock().is_err());
    assert_eq!(
        std::fs::read_dir(
            dir.path()
                .join(crate::profile::workspace_dir_name())
                .join("attachments")
        )
        .unwrap()
        .count(),
        0
    );
    drop(guard);
    assert_eq!(reader.cleared.load(Relaxed), 1);
    assert_eq!(reader.accepted.load(Relaxed), 0);
    let (_, accepted) = capture(false).await.unwrap();
    assert_eq!(reader.observed.load(Relaxed), 1);
    accepted.accept();
    assert_eq!(reader.accepted.load(Relaxed), 2);
    assert!(device.serial.try_lock().is_ok());
}

#[tokio::test]
async fn separate_scroll_decisions_do_not_depend_on_png_noise_or_receipt_language() {
    let dir = tempfile::tempdir().unwrap();
    let reader = Arc::new(Reader::default());
    reader.window.store(89, Relaxed);
    let device = turn(dir.path(), &reader);
    device
        .execute("screenshot", json!({"app":"Reader"}))
        .await
        .unwrap();
    for target in [json!({"coordinate":[120,100]}), json!({"element":57})] {
        for offset in [4, 8, 8, 8, 8, 9] {
            reader.offset.store(offset, Relaxed);
            let mut args = json!({
                "app":"Reader", "snapshot_id":reader.snapshot.load(Relaxed),
                "action":"scroll","scroll_direction":"down","pages":0.7, "observe":"screenshot"
            });
            args.as_object_mut()
                .unwrap()
                .extend(target.as_object().unwrap().clone());
            let out = device.execute("computer", args).await.unwrap();
            assert!(out.image.is_some());
            assert_eq!(reader.accepted.load(Relaxed), reader.snapshot.load(Relaxed));
        }
    }
    assert_eq!(reader.wheels.load(Relaxed), 12);
    device.stop();
    assert!(device
        .execute("screenshot", json!({"app":"Reader"}))
        .await
        .is_err());
}

#[tokio::test]
async fn projection_uses_existing_grant_and_commits_only_new_pixels() {
    let dir = tempfile::tempdir().unwrap();
    let reader = Arc::new(Reader::default());
    reader.window.store(93, Relaxed);
    let device = turn(dir.path(), &reader);
    let args = json!({"app":"Reader","replace":true});
    let refresh = || device.prepare_claim(crate::WINDOW_UPDATE, args.clone(), true, false);
    assert!(!crate::allowed(false, crate::WINDOW_UPDATE));
    assert!(refresh().await.is_err());
    device
        .execute_claim("screenshot", json!({"app":"Reader"}), true)
        .await
        .unwrap();
    assert!(device
        .execute(crate::WINDOW_UPDATE, args.clone())
        .await
        .is_err());
    let (quiet, guard) = refresh().await.unwrap();
    assert!(quiet.text.is_empty() && quiet.image.is_none());
    guard.accept();
    assert_eq!(reader.snapshot.load(Relaxed), 1);
    reader.offset.store(6, Relaxed);
    let (update, guard) = refresh().await.unwrap();
    assert!(update.text.contains("snapshot_id=2") && update.text.contains("window_id=\"93\""));
    assert!(update.image.is_some());
    assert_eq!(reader.accepted.load(Relaxed), 1);
    guard.accept();
    assert_eq!(reader.accepted.load(Relaxed), 2);
    assert_eq!(reader.wheels.load(Relaxed), 0);
    assert_eq!(reader.observed.load(Relaxed), 1);
    device.stop();
    assert!(refresh().await.is_err());
}
