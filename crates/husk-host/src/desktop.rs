//! Desktop input is exclusive across actors. A turn acquires it only after
//! approval, immediately before its first action, including in full access.
use crate::control::guarded;
use crate::session_manager::Controlled;
use agent_capabilities::{DesktopCtx, UiCtx};
pub use agent_computer::{ui::ScreenPoint, ScrollDir};
use agent_kernel::tools::{
    registry::{ToolError, ToolSpec},
    ToolCtx, ToolRegistry,
};
use agent_tools_computer::computer::{pointer_action, PointerAction};
use futures::FutureExt;
use std::sync::{atomic::Ordering, Arc, Mutex, OnceLock};
use std::time::Duration;
use tokio::sync::{oneshot, Semaphore, SemaphorePermit};

#[cfg(target_os = "macos")]
pub use agent_computer::install_main_thread;

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ComputerSettings {
    pub enabled: bool,
    pub show_cursor: bool,
    pub smooth: bool,
    pub click_feedback: bool,
}

impl Default for ComputerSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            show_cursor: true,
            smooth: true,
            click_feedback: true,
        }
    }
}

static SETTINGS: std::sync::LazyLock<Mutex<ComputerSettings>> =
    std::sync::LazyLock::new(Mutex::default);

pub fn settings() -> ComputerSettings {
    *SETTINGS.lock().unwrap_or_else(|e| e.into_inner())
}

pub fn set_settings(value: ComputerSettings) {
    *SETTINGS.lock().unwrap_or_else(|e| e.into_inner()) = value;
}

const DISABLED: &str = "Computer control is disabled in settings";

static INPUT: Semaphore = Semaphore::const_new(1);
static OVERLAY: OnceLock<Box<dyn Fn(OverlayEvent) + Send + Sync>> = OnceLock::new();

/// Shell integration is optional. Only the cursor animation waits for a webview.
pub fn install_overlay(show: impl Fn(OverlayEvent) + Send + Sync + 'static) {
    assert!(
        OVERLAY.set(Box::new(show)).is_ok(),
        "desktop overlay installed twice"
    );
}

type Ack = oneshot::Sender<Result<(), String>>;

// Keep a screenshot from racing a preview or restoring another capture's cursor.
static CURSOR: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CursorPoint {
    Normalized([f64; 2]),
    Screen(ScreenPoint),
    /// Desktop coordinates before a screenshot, or the current system pointer.
    Desktop(Option<[i32; 2]>),
}

pub enum OverlayEvent {
    Move(StopHandle, CursorPoint, Option<Ack>),
    Hover(StopHandle),
    Click(StopHandle),
    Scroll(StopHandle, ScrollDir),
    Keys(StopHandle, Vec<String>),
    KeysUp(StopHandle),
    HideCursor(Ack),
    RestoreCursor,
    Show(StopHandle),
    Close(StopHandle),
}

/// Allow the 425 ms spring animation plus rAF paint and IPC before falling back.
const MOVE_ACK_TIMEOUT: Duration = Duration::from_millis(1200);
/// Brief pause after the virtual cursor lands and enters hover before pressing.
const CLICK_SETTLE: Duration = Duration::from_millis(80);

async fn cursor_ack_with_timeout(
    rx: oneshot::Receiver<Result<(), String>>,
    limit: Duration,
) -> bool {
    match tokio::time::timeout(limit, rx).await {
        Ok(Ok(Ok(()))) => true,
        result => {
            tracing::warn!(?result, "desktop cursor unavailable");
            false
        }
    }
}

async fn cursor_ack(rx: oneshot::Receiver<Result<(), String>>) -> bool {
    cursor_ack_with_timeout(rx, Duration::from_millis(500)).await
}

// A cancelled hold must release its visual state as well.
struct ReleaseKeys(StopHandle);
impl Drop for ReleaseKeys {
    fn drop(&mut self) {
        if let Some(send) = OVERLAY.get() {
            send(OverlayEvent::KeysUp(self.0.clone()));
        }
    }
}

struct RestoreCursor;
impl Drop for RestoreCursor {
    fn drop(&mut self) {
        if let Some(send) = OVERLAY.get() {
            send(OverlayEvent::RestoreCursor);
        }
    }
}

pub(crate) fn screenshot_spec() -> ToolSpec {
    let mut spec = agent_tools_computer::screenshot::spec::<ToolCtx>();
    let exec = spec.exec;
    spec.exec = Arc::new(move |args, ctx| {
        let exec = exec.clone();
        async move {
            let Some(send) = OVERLAY.get() else {
                return exec(args, ctx).await;
            };
            let _lock = CURSOR.lock().await;
            // macOS captures a single WindowServer ID. The overlay is a
            // separate window and its animation frames may be suspended.
            #[cfg(target_os = "macos")]
            if args["app"].is_string() {
                if !settings().enabled {
                    return Err(ToolError::Failed(DISABLED.into()));
                }
                return exec(args, ctx).await;
            }
            let (tx, rx) = oneshot::channel();
            let _restore = RestoreCursor;
            send(OverlayEvent::HideCursor(tx));
            cursor_ack(rx).await;
            if !settings().enabled {
                return Err(ToolError::Failed(DISABLED.into()));
            }
            exec(args, ctx).await
        }
        .boxed()
    });
    guarded(spec)
}

// Never forward type/set_value text or a bare printable character to the HUD.
fn key_caps(action: &str, args: &serde_json::Value) -> Option<Vec<String>> {
    if !matches!(action, "key" | "hold_key") {
        return None;
    }
    let text = args["text"].as_str()?.trim();
    if text.is_empty() || text.len() > 64 {
        return None;
    }
    let mut caps = Vec::new();
    for token in text.split('+').map(str::trim) {
        if caps.len() == 6 || token.is_empty() || token.chars().any(char::is_control) {
            return None;
        }
        let lower = token.to_ascii_lowercase();
        let label = match lower.as_str() {
            "cmd" | "command" => "⌘",
            "shift" => "⇧",
            "ctrl" | "control" => "Ctrl",
            "alt" | "option" if cfg!(target_os = "macos") => "⌥",
            "alt" => "Alt",
            "pageup" | "page_up" | "prior" => "Page Up",
            "pagedown" | "page_down" | "next" => "Page Down",
            "return" | "enter" => "Enter",
            "escape" | "esc" => "Esc",
            "left" => "←",
            "right" => "→",
            "up" => "↑",
            "down" => "↓",
            _ if token.chars().count() == 1 && caps.is_empty() => "•",
            _ => token,
        };
        caps.push(if label.len() == 1 {
            label.to_ascii_uppercase()
        } else {
            label.to_owned()
        });
    }
    Some(caps)
}

struct Preview {
    point: CursorPoint,
    end: Option<CursorPoint>,
    click: bool,
    hover: bool,
}

impl Preview {
    fn new(args: &serde_json::Value, ctx: &ToolCtx, scroll: bool) -> Option<Self> {
        let action = match pointer_action(args) {
            Some(action) => action,
            // Global scroll accepts no coordinate. Never substitute the system
            // pointer for an unresolved application snapshot.
            None if scroll
                && args["coordinate"].is_null()
                && args["app"].is_null()
                && args["snapshot_id"].is_null()
                && args["element"].is_null() =>
            {
                return Some(Self {
                    point: CursorPoint::Desktop(None),
                    end: None,
                    click: false,
                    hover: false,
                });
            }
            None => return None,
        };
        let normalize = |at| {
            ctx.desktop()
                .ok()?
                .normalize(at)
                .map(CursorPoint::Normalized)
                .or_else(|| scroll.then_some(CursorPoint::Desktop(Some(at))))
        };
        let (at, end, click, hover) = match action {
            PointerAction::Move(at) => (at, None, false, false),
            PointerAction::Hover(at) => (at, None, false, true),
            PointerAction::Click(at) => (at, None, true, false),
            PointerAction::Drag(from, to) => (from, Some(normalize(to)?), false, false),
            PointerAction::Application {
                app,
                id,
                at,
                end,
                click,
                hover,
            } => {
                let ui = ctx.ui_backend().ok()?;
                let point = CursorPoint::Screen(ui.screen_point(&app, id, at)?);
                let end = end
                    .and_then(|to| ui.screen_point(&app, id, to))
                    .map(CursorPoint::Screen);
                return Some(Self {
                    point,
                    end,
                    click,
                    hover,
                });
            }
        };
        Some(Self {
            point: normalize(at)?,
            end,
            click,
            hover,
        })
    }

    async fn show(&self, stop: &StopHandle) -> bool {
        let Some(send) = OVERLAY.get() else {
            return false;
        };
        let (tx, rx) = oneshot::channel();
        send(OverlayEvent::Move(stop.clone(), self.point, Some(tx)));
        if !cursor_ack_with_timeout(rx, MOVE_ACK_TIMEOUT).await {
            return false;
        }
        if self.hover || (self.click && settings().click_feedback) {
            send(OverlayEvent::Hover(stop.clone()));
        }
        if self.click {
            tokio::time::sleep(CLICK_SETTLE).await;
        }
        true
    }
}

/// A delayed UI callback may never cancel the same actor's next turn.
#[derive(Clone)]
pub struct StopHandle {
    control: Arc<Mutex<Option<Controlled>>>,
    #[cfg(target_os = "macos")]
    focus: Arc<agent_computer::ui::BackgroundFocus>,
}

impl StopHandle {
    pub fn same(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.control, &other.control)
    }

    pub fn active(&self) -> bool {
        self.control.lock().is_ok_and(|control| control.is_some())
    }

    pub fn stop(&self) {
        let mut control = self.control.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(target) = control.take() {
            target.stop();
            #[cfg(target_os = "macos")]
            self.focus.finish();
        }
    }
}

struct Lease {
    stop: StopHandle,
    _permit: SemaphorePermit<'static>,
}

impl Drop for Lease {
    fn drop(&mut self) {
        self.stop
            .control
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        #[cfg(target_os = "macos")]
        self.stop.focus.finish();
        if let Some(send) = OVERLAY.get() {
            send(OverlayEvent::Close(self.stop.clone()));
        }
    }
}

pub(crate) struct DesktopSession {
    target: Controlled,
    lease: Mutex<Option<Lease>>,
}

struct StepPreview {
    pointer: Option<Preview>,
    direction: Option<ScrollDir>,
    keys: Option<Vec<String>>,
    hold: bool,
}

struct HostFeedback {
    stop: StopHandle,
    allowed: Box<dyn Fn() -> bool + Send + Sync>,
    steps: Vec<StepPreview>,
    hide_for_capture: bool,
    shown: std::sync::atomic::AtomicBool,
    hold: Mutex<Option<ReleaseKeys>>,
}

impl HostFeedback {
    fn check(&self) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.stop.active() && settings().enabled && (self.allowed)(),
            "desktop control stopped"
        );
        Ok(())
    }
}

#[async_trait::async_trait]
impl agent_computer::ui::Feedback for HostFeedback {
    #[cfg(target_os = "macos")]
    fn background_focus(&self) -> Option<Arc<agent_computer::ui::BackgroundFocus>> {
        Some(self.stop.focus.clone())
    }

    async fn before(&self, index: usize) -> anyhow::Result<()> {
        self.check()?;
        let step = &self.steps[index];
        let Some(send) = OVERLAY.get().filter(|_| settings().show_cursor) else {
            return Ok(());
        };
        let shown = match &step.pointer {
            Some(p) => p.show(&self.stop).await,
            None => false,
        };
        self.check()?;
        self.shown.store(shown, Ordering::Release);
        if shown && settings().show_cursor {
            if let Some(end) = step.pointer.as_ref().and_then(|p| p.end) {
                send(OverlayEvent::Move(self.stop.clone(), end, None));
            }
            if let Some(dir) = step.direction {
                send(OverlayEvent::Scroll(self.stop.clone(), dir));
            }
        }
        if step.hold && settings().show_cursor {
            if let Some(keys) = &step.keys {
                send(OverlayEvent::Keys(self.stop.clone(), keys.clone()));
                *self.hold.lock().unwrap() = Some(ReleaseKeys(self.stop.clone()));
            }
        }
        Ok(())
    }

    fn after(&self, index: usize, success: bool) {
        self.hold.lock().unwrap().take();
        let Some(send) = OVERLAY
            .get()
            .filter(|_| success && settings().show_cursor && self.stop.active())
        else {
            return;
        };
        let step = &self.steps[index];
        if let Some(keys) = step.keys.as_ref().filter(|_| !step.hold) {
            send(OverlayEvent::Keys(self.stop.clone(), keys.clone()));
            send(OverlayEvent::KeysUp(self.stop.clone()));
        } else if self.shown.load(Ordering::Acquire)
            && step.pointer.as_ref().is_some_and(|p| p.click)
        {
            send(OverlayEvent::Click(self.stop.clone()));
        }
    }

    async fn before_observe(&self, screenshot: bool) -> anyhow::Result<Box<dyn Send>> {
        self.check()?;
        if let Some(send) = OVERLAY
            .get()
            .filter(|_| screenshot && self.hide_for_capture)
        {
            let (tx, rx) = oneshot::channel();
            let restore = RestoreCursor;
            send(OverlayEvent::HideCursor(tx));
            cursor_ack(rx).await;
            self.check()?;
            return Ok(Box::new(restore));
        }
        Ok(Box::new(()))
    }
}

impl DesktopSession {
    pub fn install(registry: &mut ToolRegistry, target: Controlled) -> Arc<Self> {
        let session = Arc::new(Self {
            target,
            lease: Mutex::default(),
        });
        let mut spec = agent_tools_computer::computer::spec::<ToolCtx>();
        let controller = session.clone();
        spec.exec = Arc::new(move |args, ctx| {
            let controller = controller.clone();
            async move {
                use agent_tools_computer::computer;
                let action = computer::action_of(&args);
                let observation = computer::observe_of(&args).map(|mode| {
                    (
                        if mode == "snapshot" {
                            "ui_snapshot"
                        } else {
                            "screenshot"
                        },
                        args["app"].is_string(),
                    )
                });
                let permission = controller
                    .target
                    .input_permission(&action, observation)
                    .ok_or_else(|| ToolError::Failed("desktop control no longer allowed".into()))?;
                let stop = controller.acquire()?;
                let _cursor = CURSOR.lock().await;
                #[cfg(target_os = "macos")]
                if !args["app"].is_string() || action == "launch" {
                    let passive = |name: &str| matches!(name, "wait" | "cursor_position");
                    let passive_batch = args["actions"].as_array().is_some_and(|steps| {
                        steps.iter().all(|s| passive(&computer::action_of(s)))
                    });
                    if !passive(&action) && !passive_batch {
                        stop.focus.select(None);
                    }
                }
                // Resolve all overlay coordinates while the single-use binding still exists.
                // The native driver rechecks the live target after each preview.
                let preview = |mut step: serde_json::Value| {
                    if let Some(map) = step.as_object_mut() {
                        for key in ["app", "snapshot_id"] {
                            if let Some(value) = args.get(key) {
                                map.insert(key.into(), value.clone());
                            }
                        }
                    }
                    let name = computer::action_of(&step);
                    let direction = computer::scroll_dir_of(&step);
                    StepPreview {
                        pointer: OVERLAY
                            .get()
                            .and_then(|_| Preview::new(&step, &ctx, direction.is_some())),
                        keys: key_caps(&name, &step),
                        hold: name == "hold_key",
                        direction,
                    }
                };
                let steps = match args["actions"].as_array() {
                    Some(batch) => batch.iter().cloned().map(preview).collect(),
                    None => vec![preview(args.clone())],
                };
                let cancel = ctx.cancel.clone();
                let feedback = HostFeedback {
                    steps,
                    stop,
                    hide_for_capture: !cfg!(target_os = "macos") || !args["app"].is_string(),
                    shown: Default::default(),
                    hold: Mutex::default(),
                    allowed: Box::new(move || {
                        controller.target.input_permission(&action, observation) == Some(permission)
                            && !cancel.as_ref().is_some_and(|c| c.load(Ordering::Acquire))
                    }),
                };
                computer::execute(args, ctx, Some(Arc::new(feedback))).await
            }
            .boxed()
        });
        registry.register(guarded(spec));
        session
    }

    fn acquire(&self) -> Result<StopHandle, ToolError> {
        let mut lease = self.lease.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(current) = lease.as_ref() {
            return Ok(current.stop.clone());
        }
        let permit = INPUT
            .try_acquire()
            .map_err(|_| ToolError::Failed("another session is controlling the desktop".into()))?;
        let stop = StopHandle {
            control: Arc::new(Mutex::new(Some(self.target.clone()))),
            #[cfg(target_os = "macos")]
            focus: Arc::default(),
        };
        if let Some(send) = OVERLAY.get() {
            send(OverlayEvent::Show(stop.clone()));
        }
        *lease = Some(Lease {
            stop: stop.clone(),
            _permit: permit,
        });
        Ok(stop)
    }

    pub fn turn(self: &Arc<Self>) -> DesktopTurn {
        DesktopTurn(self.clone())
    }
}

/// Runs even if the session is removed and its event stream is detached.
pub(crate) struct DesktopTurn(Arc<DesktopSession>);
impl Drop for DesktopTurn {
    fn drop(&mut self) {
        self.0
            .lease
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use agent_capabilities::WorkspaceCtx;
    use agent_computer::{DesktopBackend, MouseButton, ScreenshotMeta, ScrollDir};
    use agent_kernel::{
        channels::UiSink, permissions::PermissionGate, tools::delegate::ChildOwner,
    };
    use anyhow::Result;
    use std::path::Path;
    use std::sync::{atomic::AtomicBool, RwLock};

    #[derive(Default)]
    struct Pointer(std::sync::atomic::AtomicUsize);

    #[async_trait::async_trait]
    impl DesktopBackend for Pointer {
        fn id(&self) -> &'static str {
            "test"
        }
        async fn foreground_window(&self) -> Result<(u32, u64)> {
            Ok((1, 2))
        }
        fn normalize(&self, at: [i32; 2]) -> Option<[f64; 2]> {
            Some([at[0] as f64 / 100., at[1] as f64 / 100.])
        }
        async fn screenshot(&self, _dest: &Path) -> Result<ScreenshotMeta> {
            anyhow::bail!("screenshot failed")
        }

        async fn click(&self, _button: MouseButton, at: [i32; 2]) -> Result<()> {
            self.0.fetch_add(1, Ordering::SeqCst);
            if at[0] == 0 {
                anyhow::bail!("click failed")
            }
            Ok(())
        }

        async fn double_click(&self, _at: [i32; 2]) -> Result<()> {
            unreachable!()
        }

        async fn move_to(&self, _at: [i32; 2]) -> Result<()> {
            Ok(())
        }

        async fn drag(&self, _from: [i32; 2], _to: [i32; 2]) -> Result<()> {
            unreachable!()
        }

        async fn type_text(&self, _text: &str) -> Result<()> {
            unreachable!()
        }

        async fn key(&self, combo: &str, hold_ms: Option<u64>) -> Result<()> {
            if let Some(ms) = hold_ms {
                tokio::time::sleep(Duration::from_millis(ms)).await;
            }
            anyhow::ensure!(combo == "PageDown");
            Ok(())
        }

        async fn scroll(&self, _dir: ScrollDir, _amount: i32, _at: Option<[i32; 2]>) -> Result<()> {
            Ok(())
        }

        async fn cursor_position(&self) -> Result<[i32; 2]> {
            unreachable!()
        }

        async fn launch_app(&self, _: &str) -> Result<()> {
            unreachable!()
        }
    }

    fn session(
        gate: Arc<RwLock<PermissionGate>>,
    ) -> (Arc<DesktopSession>, ToolRegistry, Arc<AtomicBool>) {
        let cancel = Arc::new(AtomicBool::new(false));
        let target = Controlled::new(ChildOwner::new(), cancel.clone(), gate, UiSink::channel().0);
        let mut registry = ToolRegistry::default();
        let control = DesktopSession::install(&mut registry, target);
        (control, registry, cancel)
    }

    #[test]
    fn only_key_actions_show_caps() {
        let caps = |action, text| key_caps(action, &serde_json::json!({"text": text}));
        assert_eq!(caps("key", "PageDown").unwrap(), ["Page Down"]);
        assert_eq!(caps("hold_key", "cmd+shift+t").unwrap(), ["⌘", "⇧", "T"]);
        assert_eq!(caps("key", "7").unwrap(), ["•"]);
        assert!(caps("type", "private").is_none());
        assert!(caps("set_value", "private").is_none());
    }

    #[tokio::test]
    async fn cursor_is_optional_and_stop_during_preview_prevents_delivery() {
        let (events, mut rx) = tokio::sync::mpsc::unbounded_channel();
        install_overlay(move |event| {
            let _ = events.send(event);
        });
        let gate = Arc::new(RwLock::new(PermissionGate::from_mode_str(
            "bypassPermissions",
        )));
        let (a, registry, cancel_a) = session(gate.clone());
        let (b, _, cancel_b) = session(Arc::new(RwLock::new(PermissionGate::from_mode_str(
            "default",
        ))));
        let turn = a.turn();
        let dir = tempfile::tempdir().unwrap();
        let ctx = Arc::new(
            ToolCtx::new()
                .with_workspace(dir.path())
                .with_desktop(Arc::new(agent_computer::NoneBackend::new(
                    "backend reached",
                ))),
        );
        let exec = registry.spec("computer").unwrap().exec.clone();
        let action = || {
            exec(
                serde_json::json!({"action":"wait","duration_ms":1}),
                ctx.clone(),
            )
        };
        let task = tokio::spawn(action());
        let Some(OverlayEvent::Show(old)) = rx.recv().await else {
            panic!()
        };
        assert!(b.acquire().is_err());
        assert!(task
            .await
            .unwrap()
            .unwrap_err()
            .to_string()
            .contains("backend reached"));
        drop(turn);
        assert!(matches!(rx.recv().await, Some(OverlayEvent::Close(_))));
        let next = a.turn();
        gate.write()
            .unwrap()
            .set_mode(agent_kernel::permissions::PermissionMode::Bypass);
        let fresh = a.acquire().unwrap();
        assert!(matches!(rx.recv().await, Some(OverlayEvent::Show(_))));
        #[cfg(target_os = "macos")]
        {
            assert!(!Arc::ptr_eq(&old.focus, &fresh.focus));
            assert!(Arc::ptr_eq(&fresh.focus, &a.acquire().unwrap().focus));
        }
        old.stop();
        assert!(!cancel_a.load(Ordering::Acquire));
        let pointer = Arc::new(Pointer::default());
        let shot = screenshot_spec().exec;
        let shot_ctx = Arc::new(
            ToolCtx::new()
                .with_workspace(dir.path())
                .with_desktop(pointer.clone()),
        );
        let capture = tokio::spawn(shot(serde_json::json!({}), shot_ctx.clone()));
        let Some(OverlayEvent::HideCursor(hidden)) = rx.recv().await else {
            panic!()
        };
        assert!(!capture.is_finished());
        hidden.send(Ok(())).unwrap();
        assert!(capture
            .await
            .unwrap()
            .unwrap_err()
            .to_string()
            .contains("screenshot failed"));
        assert!(matches!(rx.recv().await, Some(OverlayEvent::RestoreCursor)));
        let capture = tokio::spawn(shot(serde_json::json!({}), shot_ctx));
        let Some(OverlayEvent::HideCursor(_hidden)) = rx.recv().await else {
            panic!()
        };
        capture.abort();
        assert!(capture.await.unwrap_err().is_cancelled());
        assert!(matches!(rx.recv().await, Some(OverlayEvent::RestoreCursor)));
        for key in ["PageDown", "invalid"] {
            let result = exec(
                serde_json::json!({"action":"key", "text":key}),
                Arc::new(ToolCtx::new().with_desktop(pointer.clone())),
            )
            .await;
            if key == "PageDown" {
                result.unwrap();
                assert!(
                    matches!(rx.try_recv(), Ok(OverlayEvent::Keys(_, caps)) if caps == ["Page Down"])
                );
                assert!(matches!(rx.try_recv(), Ok(OverlayEvent::KeysUp(_))));
            } else {
                assert!(result.is_err() && rx.try_recv().is_err());
            }
        }
        let holding = tokio::spawn(exec(
            serde_json::json!({"action":"hold_key","text":"PageDown","duration_ms":3000}),
            Arc::new(ToolCtx::new().with_desktop(pointer.clone())),
        ));
        assert!(matches!(rx.recv().await, Some(OverlayEvent::Keys(_, _))));
        assert!(!holding.is_finished());
        holding.abort();
        assert!(holding.await.unwrap_err().is_cancelled());
        assert!(matches!(rx.try_recv(), Ok(OverlayEvent::KeysUp(_))));
        let scroll = tokio::spawn(exec(
            serde_json::json!({"action":"scroll","scroll_direction":"down"}),
            Arc::new(ToolCtx::new().with_desktop(pointer.clone())),
        ));
        let event = tokio::time::timeout(Duration::from_secs(1), rx.recv())
            .await
            .expect("missing scroll cursor");
        let Some(OverlayEvent::Move(_, CursorPoint::Desktop(None), Some(ack))) = event else {
            panic!()
        };
        ack.send(Ok(())).unwrap();
        scroll.await.unwrap().unwrap();
        assert!(matches!(
            rx.try_recv(),
            Ok(OverlayEvent::Scroll(_, ScrollDir::Down))
        ));
        let raw =
            serde_json::json!({"action":"scroll","scroll_direction":"down","coordinate":[80,60]});
        assert_eq!(
            Preview::new(&raw, &ctx, true).unwrap().point,
            CursorPoint::Desktop(Some([80, 60]))
        );
        let scoped = serde_json::json!({"action":"scroll","scroll_direction":"down","app":"Editor","snapshot_id":12,"element":2});
        assert!(Preview::new(&scoped, &ctx, true).is_none());
        let hover = tokio::spawn(exec(
            serde_json::json!({"action":"hover","coordinate":[40,20],"duration_ms":1}),
            Arc::new(ToolCtx::new().with_desktop(pointer.clone())),
        ));
        let Some(OverlayEvent::Move(_, at, Some(ack))) = rx.recv().await else {
            panic!()
        };
        assert_eq!(at, CursorPoint::Normalized([0.4, 0.2]));
        ack.send(Ok(())).unwrap();
        hover.await.unwrap().unwrap();
        assert!(matches!(rx.try_recv(), Ok(OverlayEvent::Hover(_))));
        assert!(rx.try_recv().is_err());
        let batch = tokio::spawn(exec(
            serde_json::json!({"actions":[
                {"action":"key","text":"PageDown"}, {"action":"hover","coordinate":[25,50],"duration_ms":1}
            ]}),
            Arc::new(ToolCtx::new().with_desktop(pointer.clone())),
        ));
        assert!(matches!(rx.recv().await, Some(OverlayEvent::Keys(_, _))));
        assert!(matches!(rx.recv().await, Some(OverlayEvent::KeysUp(_))));
        let Some(OverlayEvent::Move(_, at, Some(ack))) = rx.recv().await else {
            panic!()
        };
        assert_eq!(at, CursorPoint::Normalized([0.25, 0.5]));
        ack.send(Ok(())).unwrap();
        assert!(matches!(rx.recv().await, Some(OverlayEvent::Hover(_))));
        assert!(batch
            .await
            .unwrap()
            .unwrap()
            .content
            .contains("completedSteps"));
        let click = |x| {
            tokio::spawn(exec(
                serde_json::json!({"action":"left_click","coordinate":[x,25]}),
                Arc::new(ToolCtx::new().with_desktop(pointer.clone())),
            ))
        };
        for (x, ready) in [(50, false), (0, true), (50, true)] {
            let task = click(x);
            let Some(OverlayEvent::Move(_, at, Some(ack))) = rx.recv().await else {
                panic!()
            };
            assert_eq!(at, CursorPoint::Normalized([x as f64 / 100., 0.25]));
            ack.send(if ready {
                Ok(())
            } else {
                Err("cursor failed".into())
            })
            .unwrap();
            assert_eq!(task.await.unwrap().is_ok(), x != 0);
            if ready {
                assert!(matches!(rx.recv().await, Some(OverlayEvent::Hover(_))));
                if x != 0 {
                    assert!(matches!(rx.recv().await, Some(OverlayEvent::Click(_))));
                }
            }
            assert!(rx.try_recv().is_err());
        }
        assert_eq!(pointer.0.load(Ordering::SeqCst), 3);
        let task = click(50);
        let Some(OverlayEvent::Move(_, _, Some(ack))) = rx.recv().await else {
            panic!()
        };
        ack.send(Ok(())).unwrap();
        assert!(matches!(rx.recv().await, Some(OverlayEvent::Hover(_))));
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(!task.is_finished());
        fresh.stop();
        assert_eq!(
            task.await.unwrap().unwrap_err().to_string(),
            "desktop control stopped"
        );
        assert_eq!(pointer.0.load(Ordering::SeqCst), 3);
        assert!(cancel_a.load(Ordering::Acquire));
        assert!(!cancel_b.load(Ordering::Acquire));
        drop(next);
        assert!(b.acquire().is_ok());
    }
}
