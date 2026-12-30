//! Desktop input is exclusive across actors. A turn acquires it only after
//! approval, immediately before its first action, including in full access.
use crate::control::guarded;
use agent_capabilities::{DesktopCtx, UiCtx};
pub use agent_computer::{ui::ScreenPoint, ScrollDir};
use agent_tool::{ToolContext, ToolError, ToolSpec};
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

/// Embedded actors may run without an interactive GUI. Only a window
/// that installed the live stop control can offer desktop input in Auto.
pub fn has_window_controls() -> bool {
    OVERLAY.get().is_some()
}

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
    #[cfg(target_os = "macos")]
    BeforeClick(StopHandle, u32, Ack),
    #[cfg(target_os = "macos")]
    AfterClick(StopHandle),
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

async fn cursor_ack(rx: oneshot::Receiver<Result<(), String>>) -> bool {
    match tokio::time::timeout(Duration::from_millis(500), rx).await {
        Ok(Ok(Ok(()))) => true,
        result => {
            tracing::warn!(?result, "desktop cursor unavailable");
            false
        }
    }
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

pub fn screenshot_spec<C: ToolContext>() -> ToolSpec<C> {
    let mut spec = agent_tools_computer::screenshot::spec::<C>();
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
    fn new(args: &serde_json::Value, ctx: &impl ToolContext, scroll: bool) -> Option<Self> {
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

    fn show(&self, stop: &StopHandle) -> bool {
        let Some(send) = OVERLAY.get() else {
            return false;
        };
        // Movement is visual feedback only. The permission and window
        // checks at dispatch are independent of when the webview paints.
        send(OverlayEvent::Move(stop.clone(), self.point, None));
        if self.hover {
            send(OverlayEvent::Hover(stop.clone()));
        }
        true
    }
}

/// An observation requested by a computer call is subject to the same
/// independent deny rules as a direct screenshot or UI snapshot.
pub fn observation_of(args: &serde_json::Value) -> Option<(&'static str, bool)> {
    agent_tools_computer::computer::observe_of(args).map(|mode| {
        (
            if mode == "snapshot" {
                "ui_snapshot"
            } else {
                "screenshot"
            },
            args["app"].is_string(),
        )
    })
}

/// An input lease can be revoked by the window or the session actor.
/// Every step must still have the permission under which dispatch began.
pub trait InputControl: Clone + Send + Sync + 'static {
    type Permission: Eq + Send + Sync + 'static;
    fn input_permission(
        &self,
        action: &str,
        observation: Option<(&str, bool)>,
    ) -> Option<Self::Permission>;
    fn automatic_observation(&self) -> bool {
        false
    }
    fn requires_keyframe(&self, _staged: usize) -> bool {
        false
    }
    fn stop(self);
}

type Stop = Box<dyn FnOnce() + Send>;

/// A delayed UI callback may never cancel the same actor's next turn.
#[derive(Clone)]
pub struct StopHandle {
    control: Arc<Mutex<Option<Stop>>>,
    observer: Arc<Mutex<Option<std::sync::Weak<dyn agent_computer::ui::UiBackend>>>>,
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

    fn stop_observing(&self) {
        if let Some(backend) = self
            .observer
            .lock()
            .unwrap()
            .take()
            .and_then(|w| w.upgrade())
        {
            backend.stop_observing();
        }
    }

    pub fn stop(&self) {
        let target = self
            .control
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        if let Some(target) = target {
            self.stop_observing();
            target();
            #[cfg(target_os = "macos")]
            self.focus.finish();
        }
    }
}

// Embedded and managed windows can run in separate GUI processes.
fn lock_input_at(dir: &std::path::Path) -> std::io::Result<std::fs::File> {
    husk_private_fs::private_dir(dir).map_err(std::io::Error::other)?;
    let mut options = std::fs::OpenOptions::new();
    options.create(true).truncate(false).read(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(0x00200000); // FILE_FLAG_OPEN_REPARSE_POINT
    }
    let file = options.open(dir.join("desktop-input.lock"))?;
    husk_private_fs::check_file(&file).map_err(std::io::Error::other)?;
    file.try_lock().map_err(std::io::Error::other)?;
    Ok(file)
}

struct Lease {
    _process: std::fs::File,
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
        self.stop.stop_observing();
        if let Some(send) = OVERLAY.get() {
            send(OverlayEvent::Close(self.stop.clone()));
        }
    }
}

/// A screen-only grant does not acquire the exclusive input lease.
struct ScreenAccess<T>(T);

#[async_trait::async_trait]
impl<T: InputControl> agent_computer::ui::Feedback for ScreenAccess<T> {
    fn automatic_observation(&self) -> bool {
        settings().enabled && self.0.automatic_observation()
    }
    fn check_observe(&self) -> anyhow::Result<()> {
        anyhow::ensure!(self.automatic_observation(), "screen observation stopped");
        Ok(())
    }
    async fn before(&self, _: usize) -> anyhow::Result<()> {
        anyhow::bail!("screen observation cannot authorize input")
    }
    fn after(&self, _: usize, _: bool) {}
    async fn before_observe(&self, _: bool) -> anyhow::Result<Box<dyn Send>> {
        self.check_observe()?;
        Ok(Box::new(()))
    }
}

#[derive(Default)]
pub(crate) struct ForceKeyframe(pub std::sync::atomic::AtomicBool);

pub struct DesktopSession<T> {
    observer: Mutex<Option<std::sync::Weak<dyn agent_computer::ui::UiBackend>>>,
    target: T,
    lease: Mutex<Option<Lease>>,
}

struct StepPreview {
    pointer: OnceLock<Preview>,
    #[cfg(target_os = "macos")]
    shield_chat: bool,
    direction: Option<ScrollDir>,
    keys: Option<Vec<String>>,
    hold: bool,
}

impl StepPreview {
    fn new(step: &serde_json::Value, ctx: &impl ToolContext) -> Self {
        use agent_tools_computer::computer;
        let name = computer::action_of(step);
        let direction = computer::scroll_dir_of(step);
        Self {
            pointer: OVERLAY
                .get()
                .and_then(|_| Preview::new(step, ctx, direction.is_some()))
                .map(OnceLock::from)
                .unwrap_or_default(),
            // Chromium input is window-directed. Leave the chat at its
            // current level so the user can freely switch foreground apps.
            #[cfg(target_os = "macos")]
            shield_chat: step["app"]
                .as_str()
                .is_some_and(|app| !agent_computer::ui::is_chromium_browser(app)),
            keys: key_caps(&name, step),
            hold: name == "hold_key",
            direction,
        }
    }

    #[cfg(target_os = "macos")]
    fn shield_target(&self) -> Option<u32> {
        if !self.shield_chat {
            return None;
        }
        let Preview {
            point: CursorPoint::Screen(at),
            click: true,
            ..
        } = self.pointer.get()?
        else {
            return None;
        };
        u32::try_from(at.window?).ok().filter(|id| *id != 0)
    }
}

// A single managed claim can be revoked in a different window. Clone the
// callback with that claim only; never look up a newer request at dispatch.
pub(crate) struct DispatchCheck(pub Box<dyn Fn() -> bool + Send + Sync>);

struct HostFeedback {
    dispatch: Option<Arc<DispatchCheck>>,
    force_keyframe: bool,
    automatic: bool,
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
    fn check_input(&self) -> anyhow::Result<()> {
        self.check()?;
        if let Some(check) = &self.dispatch {
            anyhow::ensure!((check.0)(), "desktop control stopped");
            // Local stop can race the round trip to the session owner.
            self.check()?;
        }
        Ok(())
    }

    fn force_keyframe(&self) -> bool {
        self.force_keyframe
    }

    fn automatic_observation(&self) -> bool {
        self.automatic
    }

    #[cfg(target_os = "macos")]
    fn background_focus(&self) -> Option<Arc<agent_computer::ui::BackgroundFocus>> {
        Some(self.stop.focus.clone())
    }

    async fn before_resolved(&self, index: usize, point: ScreenPoint) -> anyhow::Result<()> {
        self.steps[index]
            .pointer
            .set(Preview {
                point: CursorPoint::Screen(point),
                end: None,
                click: true,
                hover: false,
            })
            .map_err(|_| anyhow::anyhow!("duplicate pointer target"))?;
        self.before(index).await
    }

    async fn before(&self, index: usize) -> anyhow::Result<()> {
        self.check()?;
        let step = &self.steps[index];
        let Some(send) = OVERLAY.get() else {
            return Ok(());
        };
        let shown = match step.pointer.get() {
            Some(p) if settings().show_cursor => p.show(&self.stop),
            _ => false,
        };
        self.check()?;
        // Protect the chat independently of the cursor animation.
        // This is independent of both cursor and click feedback preferences.
        #[cfg(target_os = "macos")]
        if let Some(id) = step.shield_target() {
            let (tx, rx) = oneshot::channel();
            send(OverlayEvent::BeforeClick(self.stop.clone(), id, tx));
            let _ = tokio::time::timeout(Duration::from_millis(150), rx).await;
            self.check()?;
        }
        self.shown.store(shown, Ordering::Release);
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
        // A failed verification can still follow a delivered mouse-down.
        #[cfg(target_os = "macos")]
        if let (Some(send), Some(_)) = (OVERLAY.get(), self.steps[index].shield_target()) {
            send(OverlayEvent::AfterClick(self.stop.clone()));
        }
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
        } else if self.shown.load(Ordering::Acquire) {
            if let Some(end) = step.pointer.get().and_then(|p| p.end) {
                send(OverlayEvent::Move(self.stop.clone(), end, None));
            }
            if let Some(dir) = step.direction {
                send(OverlayEvent::Scroll(self.stop.clone(), dir));
            }
            if settings().click_feedback && step.pointer.get().is_some_and(|p| p.click) {
                send(OverlayEvent::Click(self.stop.clone()));
            }
        }
    }

    fn check_observe(&self) -> anyhow::Result<()> {
        self.check()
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

impl<T: InputControl> DesktopSession<T> {
    pub fn install_observation<C: ToolContext>(&self, ctx: &mut C) {
        if let Ok(backend) = ctx.ui_backend() {
            *self.observer.lock().unwrap() = Some(Arc::downgrade(&backend));
            ctx.extensions_mut().insert(Arc::new(
                agent_tools_computer::screenshot::WindowObserver(Arc::new(ScreenAccess(
                    self.target.clone(),
                ))),
            ));
        }
    }

    pub fn install<C: ToolContext>(register: impl FnOnce(ToolSpec<C>), target: T) -> Arc<Self> {
        let session = Arc::new(Self {
            target,
            observer: Mutex::default(),
            lease: Mutex::default(),
        });
        if crate::profile::headless() {
            return session;
        }
        let mut spec = agent_tools_computer::computer::spec::<C>();
        let controller = session.clone();
        spec.exec = Arc::new(move |args, ctx| {
            let controller = controller.clone();
            async move {
                use agent_tools_computer::computer;
                let action = computer::action_of(&args);
                let observation = observation_of(&args);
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
                    StepPreview::new(&step, ctx.as_ref())
                };
                let steps = match args["actions"].as_array() {
                    Some(batch) => batch.iter().cloned().map(preview).collect(),
                    None => vec![preview(args.clone())],
                };
                let cancel = ctx.cancel_flag();
                let target = controller.target.clone();
                let automatic = (computer::automatic_output(&args).is_some()
                    || observation == Some(("screenshot", true)))
                    && target.automatic_observation();
                #[cfg(target_os = "macos")]
                let automatic = automatic && agent_computer::macos::screen_capture_access().is_ok();
                if let Ok(backend) = ctx.ui_backend() {
                    *stop.observer.lock().unwrap() = Some(Arc::downgrade(&backend));
                }
                let feedback = HostFeedback {
                    dispatch: ctx.service::<DispatchCheck>(),
                    force_keyframe: ctx.service::<ForceKeyframe>().map_or_else(
                        || {
                            ctx.service::<agent_tools_computer::screenshot::ScreenshotFiles>()
                                .is_some_and(|files| target.requires_keyframe(files.staged_count()))
                        },
                        |flag| flag.0.load(Ordering::Acquire),
                    ),
                    automatic,
                    steps,
                    stop,
                    hide_for_capture: !cfg!(target_os = "macos") || !args["app"].is_string(),
                    shown: Default::default(),
                    hold: Mutex::default(),
                    allowed: Box::new(move || {
                        (!automatic || target.automatic_observation())
                            && target.input_permission(&action, observation).as_ref()
                                == Some(&permission)
                            && !cancel.as_ref().is_some_and(|c| c.load(Ordering::Acquire))
                    }),
                };
                computer::execute(args, ctx, Some(Arc::new(feedback))).await
            }
            .boxed()
        });
        register(guarded(spec));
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
        #[cfg(test)]
        let base = tempfile::tempdir().map_err(|e| ToolError::Failed(e.to_string()))?;
        #[cfg(test)]
        let base = base.path().join(".husk");
        #[cfg(not(test))]
        let base = husk_private_fs::prepare_home()
            .map_err(|_| ToolError::Failed("No private desktop lock directory".into()))?;
        let process = lock_input_at(&base)
            .map_err(|_| ToolError::Failed("Cannot acquire exclusive desktop input".into()))?;
        let target = self.target.clone();
        let stop = StopHandle {
            observer: Default::default(),
            control: Arc::new(Mutex::new(Some(Box::new(move || target.stop())))),
            #[cfg(target_os = "macos")]
            focus: Arc::default(),
        };
        if let Some(send) = OVERLAY.get() {
            send(OverlayEvent::Show(stop.clone()));
        }
        *lease = Some(Lease {
            stop: stop.clone(),
            _process: process,
            _permit: permit,
        });
        Ok(stop)
    }

    pub fn turn(self: &Arc<Self>) -> DesktopTurn<T> {
        DesktopTurn(self.clone())
    }
}

/// Runs even if the session is removed and its event stream is detached.
pub struct DesktopTurn<T>(Arc<DesktopSession<T>>);
impl<T> Drop for DesktopTurn<T> {
    fn drop(&mut self) {
        if let Some(backend) = self
            .0
            .observer
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .and_then(std::sync::Weak::upgrade)
        {
            backend.stop_observing();
        }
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
        permissions::{PermissionGate, PermissionMode},
        tools::{ToolCtx, ToolRegistry},
    };
    use anyhow::Result;
    use std::path::Path;
    use std::sync::{atomic::AtomicBool, RwLock};

    #[cfg(target_os = "macos")]
    #[tokio::test]
    #[ignore = "requires an existing application with an open file panel"]
    async fn live_file_panel_observation() -> Result<()> {
        let app = std::env::var("HUSK_TEST_PANEL_APP")?;
        let parent = std::env::var("HUSK_TEST_PARENT_ID")?.parse()?;
        let panel = std::env::var("HUSK_TEST_PANEL_ID")?.parse()?;
        let ui = agent_computer::ui::detect_backend();
        let observed = ui.observation_window(&app, parent, None).await?;
        assert_eq!(observed, panel);
        assert_eq!(ui.observation_window(&app, panel, None).await?, panel);
        println!("Observed panel {panel} above window {parent}");
        if std::env::var_os("HUSK_TEST_PANEL_CAPTURE").is_some() {
            let shot = ui.screenshot(&app, Some(observed)).await?;
            assert_eq!(shot.window_id, Some(panel));
            assert_eq!(ui.screenshot(&app, None).await?.window_id, Some(panel));
        }
        Ok(())
    }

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
            anyhow::bail!("pointer cannot be read")
        }

        async fn launch_app(&self, _: &str) -> Result<()> {
            unreachable!()
        }
    }

    #[derive(Clone)]
    struct TestControl(Arc<AtomicBool>, Arc<RwLock<PermissionGate>>);
    impl InputControl for TestControl {
        type Permission = PermissionMode;
        fn input_permission(&self, _: &str, _: Option<(&str, bool)>) -> Option<PermissionMode> {
            (!self.0.load(Ordering::Acquire)).then(|| self.1.read().unwrap().mode())
        }
        fn stop(self) {
            self.0.store(true, Ordering::Release);
        }
    }
    fn session(
        gate: Arc<RwLock<PermissionGate>>,
    ) -> (
        Arc<DesktopSession<TestControl>>,
        ToolRegistry,
        Arc<AtomicBool>,
    ) {
        let cancel = Arc::new(AtomicBool::new(false));
        let target = TestControl(cancel.clone(), gate);
        let mut registry = ToolRegistry::default();
        let control = DesktopSession::install(|spec| registry.register(spec), target);
        (control, registry, cancel)
    }

    #[test]
    fn local_stop_during_core_confirmation_cannot_authorize_a_new_input() {
        use agent_computer::ui::Feedback;
        let stop = StopHandle {
            control: Arc::new(Mutex::new(Some(Box::new(|| {})))),
            observer: Default::default(),
            #[cfg(target_os = "macos")]
            focus: Arc::default(),
        };
        let local = stop.clone();
        let feedback = HostFeedback {
            dispatch: Some(Arc::new(DispatchCheck(Box::new(move || {
                local.stop();
                true
            })))),
            force_keyframe: false,
            automatic: false,
            stop,
            allowed: Box::new(|| true),
            steps: Vec::new(),
            hide_for_capture: false,
            shown: Default::default(),
            hold: Mutex::default(),
        };
        assert!(feedback.check_input().is_err());
        assert!(!feedback.stop.active());
    }

    #[test]
    fn input_lock_excludes_a_second_owner_and_releases_on_drop() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join(".husk");
        let owner = lock_input_at(&dir).unwrap();
        assert!(lock_input_at(&dir).is_err());
        drop(owner);
        assert!(lock_input_at(&dir).is_ok());
        std::fs::hard_link(dir.join("desktop-input.lock"), tmp.path().join("alias")).unwrap();
        assert!(lock_input_at(&dir).is_err());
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

    // Share the process-wide overlay installed by the cursor test below.
    #[cfg(target_os = "macos")]
    async fn check_scoped_click_feedback(
        stop: &StopHandle,
        rx: &mut tokio::sync::mpsc::UnboundedReceiver<OverlayEvent>,
    ) {
        use agent_computer::ui::Feedback;
        let point = ScreenPoint {
            position: [60., 40.],
            window: Some(89),
            bounds: [0., 0., 800., 600.],
            active: false,
        };
        for (app, shield) in [("Google Chrome", false), ("Editor", true)] {
            for named in [false, true] {
                let mut args = serde_json::json!({
                    "app": app, "snapshot_id": 1, "action": "left_click"
                });
                if named {
                    args["target"] = serde_json::json!({"text": "Test tab"});
                } else {
                    args["element"] = serde_json::json!(92);
                }
                let step = StepPreview::new(&args, &ToolCtx::new());
                if !named {
                    assert!(step
                        .pointer
                        .set(Preview {
                            point: CursorPoint::Screen(point),
                            end: None,
                            click: true,
                            hover: false,
                        })
                        .is_ok());
                }
                let feedback = HostFeedback {
                    dispatch: None,
                    force_keyframe: false,
                    automatic: false,
                    stop: stop.clone(),
                    allowed: Box::new(|| true),
                    steps: vec![step],
                    hide_for_capture: false,
                    shown: Default::default(),
                    hold: Mutex::default(),
                };
                let before = async {
                    feedback.before(0).await.unwrap();
                    if named {
                        feedback.before_resolved(0, point).await.unwrap();
                    }
                };
                let preview = async {
                    let Some(OverlayEvent::Move(owner, CursorPoint::Screen(at), None)) =
                        rx.recv().await
                    else {
                        panic!("missing cursor preview")
                    };
                    assert_eq!(at, point);
                    assert!(owner.same(stop));
                    if shield {
                        let Some(OverlayEvent::BeforeClick(_, 89, ack)) = rx.recv().await else {
                            panic!("missing chat protection")
                        };
                        ack.send(Ok(())).unwrap();
                    }
                };
                tokio::time::timeout(Duration::from_secs(2), async {
                    tokio::join!(before, preview);
                })
                .await
                .unwrap();
                feedback.after(0, true);
                if shield {
                    assert!(matches!(rx.try_recv(), Ok(OverlayEvent::AfterClick(_))));
                }
                assert!(matches!(rx.try_recv(), Ok(OverlayEvent::Click(_))));
                assert!(rx.try_recv().is_err());
            }
        }
    }

    #[tokio::test]
    async fn cursor_is_optional_and_stop_during_preview_prevents_delivery() {
        let (events, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let stop_on_move = Arc::new(AtomicBool::new(false));
        let cancel_preview = stop_on_move.clone();
        install_overlay(move |event| {
            if let OverlayEvent::Move(owner, _, _) = &event {
                if cancel_preview.swap(false, Ordering::AcqRel) {
                    owner.stop();
                }
            }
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
            check_scoped_click_feedback(&fresh, &mut rx).await;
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
        let Some(OverlayEvent::Move(_, CursorPoint::Desktop(None), None)) = event else {
            panic!()
        };
        scroll.await.unwrap().unwrap();
        assert!(matches!(
            rx.try_recv(),
            Ok(OverlayEvent::Scroll(_, ScrollDir::Down))
        ));
        let raw =
            serde_json::json!({"action":"scroll","scroll_direction":"down","coordinate":[80,60]});
        assert_eq!(
            Preview::new(&raw, ctx.as_ref(), true).unwrap().point,
            CursorPoint::Desktop(Some([80, 60]))
        );
        let scoped = serde_json::json!({"action":"scroll","scroll_direction":"down","app":"Editor","snapshot_id":12,"element":2});
        assert!(Preview::new(&scoped, ctx.as_ref(), true).is_none());
        let hover = tokio::spawn(exec(
            serde_json::json!({"action":"hover","coordinate":[40,20],"duration_ms":1}),
            Arc::new(ToolCtx::new().with_desktop(pointer.clone())),
        ));
        let Some(OverlayEvent::Move(_, at, None)) = rx.recv().await else {
            panic!()
        };
        assert_eq!(at, CursorPoint::Normalized([0.4, 0.2]));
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
        let Some(OverlayEvent::Move(_, at, None)) = rx.recv().await else {
            panic!()
        };
        assert_eq!(at, CursorPoint::Normalized([0.25, 0.5]));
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
        for x in [50, 0, 50] {
            // No renderer or paint ACK: even the first click completes.
            let done = tokio::time::timeout(Duration::from_millis(500), click(x))
                .await
                .expect("input waited for cursor paint")
                .unwrap();
            let Some(OverlayEvent::Move(_, at, None)) = rx.recv().await else {
                panic!()
            };
            assert_eq!(at, CursorPoint::Normalized([x as f64 / 100., 0.25]));
            assert_eq!(done.is_ok(), x != 0);
            if x != 0 {
                assert!(matches!(rx.try_recv(), Ok(OverlayEvent::Click(_))));
            }
            assert!(rx.try_recv().is_err());
        }
        assert_eq!(pointer.0.load(Ordering::SeqCst), 3);
        // An independent Core can revoke after step one while the local
        // stop flag still reads active. No watchdog tick is needed here.
        let checks = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let issued = checks.clone();
        let isolated = Arc::new(Pointer::default());
        let mut checked = ToolCtx::new().with_desktop(isolated.clone());
        checked.ext.insert(Arc::new(DispatchCheck(Box::new(move || {
            issued.fetch_add(1, Ordering::SeqCst) == 0
        }))));
        let result = exec(
            serde_json::json!({"observe":"none","actions":[
                {"action":"left_click","coordinate":[10,10]},
                {"action":"left_click","coordinate":[20,10]},
                {"action":"left_click","coordinate":[30,10]}
            ]}),
            Arc::new(checked),
        )
        .await
        .unwrap();
        let report: serde_json::Value = serde_json::from_str(&result.content).unwrap();
        assert_eq!(report["completedSteps"], 1);
        assert_eq!(report["discardedSteps"], 2);
        assert_eq!(report["steps"][1]["status"], "failed");
        assert_eq!(report["steps"][2]["status"], "skipped");
        assert_eq!(checks.load(Ordering::SeqCst), 2);
        assert_eq!(isolated.0.load(Ordering::SeqCst), 1);
        assert!(fresh.active());
        assert!(matches!(rx.try_recv(), Ok(OverlayEvent::Move(_, _, None))));
        assert!(matches!(rx.try_recv(), Ok(OverlayEvent::Click(_))));
        assert!(matches!(rx.try_recv(), Ok(OverlayEvent::Move(_, _, None))));
        assert!(rx.try_recv().is_err());
        // A stop at the move enqueue boundary must still prevent the click.
        stop_on_move.store(true, Ordering::Release);
        let task = click(50);
        assert!(matches!(
            rx.recv().await,
            Some(OverlayEvent::Move(_, _, None))
        ));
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
