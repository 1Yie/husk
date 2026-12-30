use crate::{allowed, Output};
use agent_tool::{Extensions, ToolContext, ToolSpec};
use serde_json::Value;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};

use agent_tools_computer::screenshot::{ImageDelivery, PendingImage, ScreenshotFiles};

#[cfg(test)]
mod delivery;

/// Keep the desktop serialized until the receiver accepts the image or
/// rejects the claim. Dropping an unaccepted image invalidates its binding.
pub struct DeliveryGuard<'a> {
    image: Option<ImageDelivery>,
    _serial: Option<tokio::sync::MutexGuard<'a, ()>>,
}

impl DeliveryGuard<'_> {
    pub fn accept(self) {
        if let Some(image) = self.image {
            image.accept();
        }
    }
}

/// Local tools receive only the workspace and native capabilities of this
/// window. There is no model, child delegation, session or persistent grant.
#[derive(Clone)]
struct NativeContext {
    ext: Extensions,
    cancel: Arc<AtomicBool>,
}
impl ToolContext for NativeContext {
    fn extensions(&self) -> &Extensions {
        &self.ext
    }
    fn extensions_mut(&mut self) -> &mut Extensions {
        &mut self.ext
    }
    fn cancel_flag(&self) -> Option<Arc<AtomicBool>> {
        Some(self.cancel.clone())
    }
}

/// Core applies the session permission policy. The window still needs
/// per-operation confirmation, and cancellation invalidates the current
/// grant between preview and dispatch and between every pair of steps.
#[derive(Clone)]
struct WindowLease {
    cancel: Arc<AtomicBool>,
    automatic: Arc<AtomicBool>,
}
impl crate::desktop::InputControl for WindowLease {
    type Permission = ();
    fn input_permission(&self, _: &str, _: Option<(&str, bool)>) -> Option<()> {
        (!self.cancel.load(Ordering::Acquire)).then_some(())
    }
    fn automatic_observation(&self) -> bool {
        self.automatic.load(Ordering::Acquire) && !self.cancel.load(Ordering::Acquire)
    }
    fn stop(self) {
        self.cancel.store(true, Ordering::Release);
    }
}

/// Owned by one GUI window. A live main-window session can borrow its
/// current tab. Diagnostic calls can address only a temporary negative key.
pub struct NativeTurn {
    automatic: Arc<AtomicBool>,
    root: std::path::PathBuf,
    cancel: Arc<AtomicBool>,
    page: Option<(std::path::PathBuf, i64, crate::browser::PageTask)>,
    _desktop: Option<crate::desktop::DesktopTurn<WindowLease>>,
    tools: std::collections::HashMap<&'static str, ToolSpec<NativeContext>>,
    ctx: Arc<NativeContext>,
    serial: tokio::sync::Mutex<()>,
}
impl NativeTurn {
    pub fn new(root: &std::path::Path, key: i64, browser: bool) -> Result<Self, String> {
        if key >= 0 {
            return Err("无效的临时设备窗口".into());
        }
        Self::build(root, key, browser)
    }
    /// Call only after the Core has accepted a device lease for this
    /// (workspace, session, window). Keep the user's page after the turn.
    pub fn for_browser_session(root: &std::path::Path, id: i64) -> Result<Self, String> {
        if id <= 0 {
            return Err("无效的浏览器会话".into());
        }
        Self::build(root, id, true)
    }
    fn build(root: &std::path::Path, key: i64, browser: bool) -> Result<Self, String> {
        use agent_capabilities::{DesktopCtx, UiCtx, WorkspaceCtx, WorkspacePaths};
        if crate::profile::headless() {
            return Err("无效的设备窗口".into());
        }
        let cancel = Arc::new(AtomicBool::new(false));
        let mut ctx = NativeContext {
            ext: Extensions::default(),
            cancel: cancel.clone(),
        }
        .with_workspace(root);
        ctx.install_paths(agent_paths::AppPaths::new(
            root.to_owned(),
            root.to_owned(),
            crate::profile::workspace_dir_name(),
        ));
        ctx.ext.insert(Arc::new(
            agent_tools_computer::screenshot::ScreenshotFiles::default(),
        ));
        let mut tools = std::collections::HashMap::new();
        let mut register = |spec: ToolSpec<NativeContext>| {
            tools.insert(spec.name, spec);
        };
        crate::control::install(&mut ctx);
        let automatic = Arc::new(AtomicBool::new(false));
        let mut page = None;
        let mut desktop = None;
        if browser {
            let task = crate::browser::managed_page(&mut ctx, root, key)
                .ok_or("浏览器未启用或禁止智能体操作")?;
            crate::browser::specs(|_| true, |spec| register(crate::control::guarded(spec)));
            page = Some((root.to_owned(), key, task));
        } else {
            if !crate::desktop::settings().enabled {
                return Err("电脑控制已关闭".into());
            }
            ctx = ctx
                .with_desktop(agent_computer::detect_backend())
                .with_ui_backend(agent_computer::ui::detect_backend());
            let control = WindowLease {
                cancel: cancel.clone(),
                automatic: automatic.clone(),
            };
            let session = crate::desktop::DesktopSession::install(&mut register, control);
            session.install_observation(&mut ctx);
            ctx.ext.insert(Arc::new(PendingImage::default()));
            ctx.ext
                .insert(Arc::new(crate::desktop::ForceKeyframe::default()));
            desktop = Some(session.turn());
            register(crate::control::guarded(agent_tools_computer::ui::spec()));
            register(crate::desktop::screenshot_spec());
        }
        Ok(Self {
            automatic,
            root: root.to_owned(),
            cancel,
            page,
            _desktop: desktop,
            tools,
            ctx: Arc::new(ctx),
            serial: Default::default(),
        })
    }
    pub fn stopped(&self) -> bool {
        self.cancel.load(Ordering::Acquire)
            || if let Some((_, _, task)) = &self.page {
                !crate::browser::agent_enabled() || !task.active()
            } else {
                !crate::desktop::settings().enabled
            }
    }
    pub fn stop(&self) {
        use agent_capabilities::UiCtx;
        self.cancel.store(true, Ordering::Release);
        if let Ok(backend) = self.ctx.ui_backend() {
            backend.stop_observing();
        }
    }
    pub async fn execute(&self, name: &str, args: Value) -> Result<Output, String> {
        self.execute_claim(name, args, false).await
    }

    /// Only the Core claim can opt into automatic observation. Old clients
    /// and diagnostic calls retain one-shot semantics.
    pub async fn execute_claim(
        &self,
        name: &str,
        args: Value,
        automatic: bool,
    ) -> Result<Output, String> {
        let (output, guard) = self.prepare_claim(name, args, automatic, false).await?;
        if output.image.is_some() {
            guard.accept();
        }
        Ok(output)
    }

    pub async fn prepare_claim(
        &self,
        name: &str,
        args: Value,
        automatic: bool,
        force_keyframe: bool,
    ) -> Result<(Output, DeliveryGuard<'_>), String> {
        self.prepare_checked_claim(name, args, automatic, force_keyframe, None)
            .await
    }

    /// Check the issuing Core's exact claim when the native backend is about
    /// to send input. The callback never enters a shared or later context.
    pub async fn prepare_checked_claim(
        &self,
        name: &str,
        args: Value,
        automatic: bool,
        force_keyframe: bool,
        check: Option<Box<dyn Fn() -> bool + Send + Sync>>,
    ) -> Result<(Output, DeliveryGuard<'_>), String> {
        let serial = if self.page.is_none() {
            Some(self.serial.lock().await)
        } else {
            None
        };
        if name == crate::WINDOW_UPDATE {
            if self.stopped()
                || self.page.is_some()
                || !automatic
                || !self.automatic.load(Ordering::Acquire)
            {
                return Err("窗口观察已结束".into());
            }
            let app = args["app"].as_str().ok_or("缺少原观察窗口")?;
            let update = agent_tools_computer::screenshot::refresh(
                self.ctx.as_ref(),
                app,
                args["repair"] == true,
                force_keyframe || args["replace"] == true,
            )
            .await
            .map_err(|e| e.to_string())?;
            if self.stopped() {
                return Err("设备操作已停止".into());
            }
            let (text, image, delivery) = match update {
                Some((text, png, delivery)) if png.len() <= crate::output::LIMIT => {
                    (text, Some(png), Some(delivery))
                }
                Some(_) => return Err("截图过大".into()),
                None => (String::new(), None, None),
            };
            return Ok((
                Output { text, image },
                DeliveryGuard {
                    image: delivery,
                    _serial: serial,
                },
            ));
        }
        if self.stopped() || !allowed(self.page.is_some(), name) {
            return Err("设备操作不可用".into());
        }
        if matches!(name, "computer" | "screenshot") {
            self.automatic.store(automatic, Ordering::Release);
            if let Some(flag) = self.ctx.service::<crate::desktop::ForceKeyframe>() {
                flag.0.store(force_keyframe, Ordering::Release);
            }
        }
        let spec = self.tools.get(name).ok_or("未知设备操作")?;
        // Core validates and approves the operation before handing it off.
        // Only this window can check its OS input permission. Recheck stop
        // after a platform prompt before delivering any native action.
        if let Some(review) = &spec.review {
            let check = review(&args, &self.ctx);
            if let Some(reason) = check.deny {
                return Err(reason);
            }
            if let Some(prepare) = check.prepare {
                prepare.await?;
                if self.stopped() {
                    return Err("设备操作已停止".into());
                }
            }
        }
        let mut ctx = self.ctx.clone();
        if let Some(check) = check.filter(|_| name == "computer") {
            Arc::make_mut(&mut ctx)
                .ext
                .insert(Arc::new(crate::desktop::DispatchCheck(check)));
        }
        let result = (spec.exec)(args, ctx).await;
        let guard = DeliveryGuard {
            image: self
                .ctx
                .service::<PendingImage>()
                .and_then(|slot| slot.take()),
            _serial: serial,
        };
        let output = result
            .map_err(|e| e.to_string())
            .and_then(|out| Output::from_tool(&self.root, out));
        // The transport owns the bounded PNG bytes now. This window never
        // replays the staging path, including when transfer fails.
        if self.page.is_none() {
            if let Some(files) = self.ctx.service::<ScreenshotFiles>() {
                files.clear();
            }
        }
        if self.stopped() {
            return Err("设备操作已停止".into());
        }
        Ok((output?, guard))
    }
}
impl Drop for NativeTurn {
    fn drop(&mut self) {
        self.stop();
        if let Some((root, key, _)) = &self.page {
            if *key < 0 {
                crate::browser::remove(root, Some(*key));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop::InputControl;

    #[tokio::test]
    async fn observations_preserve_the_current_content_and_original_effect() -> anyhow::Result<()> {
        use agent_capabilities::{UiCtx, WorkspaceCtx, WorkspacePaths};
        use agent_computer::ui::*;
        use serde_json::json;

        // Replay both receipt shapes without sending input to a real app.
        // The live window fixture covers motion during actual PNG encoding.
        #[derive(Default)]
        struct MovingWindow {
            dispatched: AtomicBool,
            captured: AtomicBool,
        }
        #[async_trait::async_trait]
        impl UiBackend for MovingWindow {
            async fn apps(&self) -> anyhow::Result<Vec<UiApp>> {
                unreachable!()
            }
            async fn snapshot(&self, _: &str) -> anyhow::Result<UiSnapshot> {
                unreachable!()
            }
            async fn snapshot_window(
                &self,
                app: &str,
                window: Option<u64>,
            ) -> anyhow::Result<UiSnapshot> {
                assert_eq!((app, window), ("Google Chrome", Some(89)));
                assert!(self.dispatched.load(Ordering::SeqCst));
                assert!(!self.captured.swap(true, Ordering::SeqCst));
                Ok(UiSnapshot {
                    snapshot_id: 10,
                    nodes: vec![UiNode {
                        role: "text".into(),
                        name: Some("Reply 12: the library now supports offline mode".into()),
                        ..Default::default()
                    }],
                    truncated: false,
                    notes: vec![],
                })
            }
            async fn perform_batch(
                &self,
                requests: Vec<Request>,
                _: Option<Arc<AtomicBool>>,
            ) -> anyhow::Result<BatchResult> {
                assert!(!self.dispatched.swap(true, Ordering::SeqCst));
                assert_eq!(requests.len(), 1);
                let (delivery, effect) = match requests[0].action {
                    Action::Click(..) => ("accessibility", Effect::Unverified),
                    Action::Scroll(..) => ("wheel", Effect::Unchanged),
                    _ => unreachable!(),
                };
                Ok(BatchResult {
                    completed: 1,
                    evidence: vec![ActionEvidence { delivery, effect }],
                    window_id: Some(89),
                    window_before: Some(WindowBaseline::default()),
                    error: None,
                })
            }
            async fn screenshot_after_input(
                &self,
                _: &str,
                original: u64,
                _: WindowBaseline,
                check: &(dyn Fn() -> anyhow::Result<()> + Sync),
            ) -> anyhow::Result<(WindowImage, Option<String>)> {
                check()?;
                assert!(self.dispatched.load(Ordering::SeqCst));
                assert!(!self.captured.swap(true, Ordering::SeqCst));
                let mut png = std::io::Cursor::new(Vec::new());
                image::RgbaImage::new(2, 2).write_to(&mut png, image::ImageFormat::Png)?;
                Ok((
                    WindowImage {
                        window_id: Some(original),
                        snapshot_id: 10,
                        png: png.into_inner(),
                        size: [2, 2],
                    },
                    Some("dynamic: The window was changing during capture.".into()),
                ))
            }
        }
        for mut args in [
            json!({"action":"left_click","element":106,"observe":"screenshot"}),
            json!({"actions":[{"action":"scroll","coordinate":[700,460],"scroll_direction":"down","pages":5}],"observe":"screenshot"}),
            json!({"action":"scroll","element":57,"scroll_direction":"down","pages":0.7,"observe":"snapshot"}),
            json!({"action":"scroll","element":57,"scroll_direction":"down","pages":0.7,"observe":"screenshot"}),
        ] {
            let dir = tempfile::tempdir()?;
            let root = dir.path().canonicalize()?;
            let mut ctx = NativeContext {
                ext: Extensions::default(),
                cancel: Arc::default(),
            }
            .with_workspace(&root)
            .with_ui_backend(Arc::new(MovingWindow::default()));
            ctx.install_paths(agent_paths::AppPaths::new(
                root.clone(),
                root.clone(),
                crate::profile::workspace_dir_name(),
            ));
            let batch = args["actions"].is_array();
            let snapshot = args["observe"] == "snapshot";
            let scroll = args["action"] == "scroll";
            args["app"] = json!("Google Chrome");
            args["snapshot_id"] = json!(9);
            let tool = crate::control::guarded(agent_tools_computer::computer::spec());
            let result = (tool.exec)(args, Arc::new(ctx)).await?;
            let output = Output::from_tool(&root, result).map_err(anyhow::Error::msg)?;
            if scroll {
                assert!(output.text.contains("effect=unchanged"));
            }
            if snapshot {
                assert!(output.image.is_none());
                assert!(output.text.contains("snapshot_id: 10"));
                assert!(output
                    .text
                    .contains("the library now supports offline mode"));
                continue;
            }
            let image = image::load_from_memory(&output.image.unwrap())?;
            assert_eq!((image.width(), image.height()), (2, 2));
            assert!(output.text.contains("dynamic:"));
            assert!(output.text.contains("snapshot_id=10"));
            if batch {
                let receipt: Value = serde_json::from_str(&output.text)?;
                assert_eq!(receipt["status"], "completed");
                assert_eq!(receipt["effect"], "unchanged");
                assert!(receipt["observationError"].is_null());
            } else if !scroll {
                assert!(output.text.contains("effect=unverified"));
                assert!(!output.text.contains("Observation failed"));
            }
        }
        Ok(())
    }

    #[test]
    fn native_stop_revokes_input_and_observation_in_the_bound_tool_context() {
        let lease = WindowLease {
            cancel: Arc::default(),
            automatic: Arc::default(),
        };
        let ctx = NativeContext {
            ext: Extensions::default(),
            cancel: lease.cancel.clone(),
        };
        let observation = Some(("ui_snapshot", true));
        assert!(lease.input_permission("type", observation).is_some());
        lease.clone().stop();
        assert!(lease.input_permission("type", observation).is_none());
        assert!(lease.input_permission("launch", None).is_none());
        assert!(ctx.cancel_flag().unwrap().load(Ordering::Acquire));
    }
}
