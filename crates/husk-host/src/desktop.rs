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
        let (at, end, click) = match action {
            PointerAction::Move(at) => (at, None, false),
            PointerAction::Click(at) => (at, None, true),
            PointerAction::Drag(from, to) => (from, Some(normalize(to)?), false),
            PointerAction::Application {
                app,
                id,
                at,
                end,
                click,
            } => {
                let ui = ctx.ui_backend().ok()?;
                let point = CursorPoint::Screen(ui.screen_point(&app, id, at)?);
                let end = end
                    .and_then(|to| ui.screen_point(&app, id, to))
                    .map(CursorPoint::Screen);
                return Some(Self { point, end, click });
            }
        };
        Some(Self {
            point: normalize(at)?,
            end,
            click,
        })
    }

    async fn show(&self, stop: &StopHandle) -> bool {
        let Some(send) = OVERLAY.get() else {
            return false;
        };
        let (tx, rx) = oneshot::channel();
        send(OverlayEvent::Move(stop.clone(), self.point, Some(tx)));
        if !cursor_ack(rx).await {
            return false;
        }
        if settings().smooth {
            tokio::time::sleep(Duration::from_millis(450)).await;
        }
        true
    }
}

/// A delayed UI callback may never cancel the same actor's next turn.
#[derive(Clone)]
pub struct StopHandle(Arc<Mutex<Option<Controlled>>>);

impl StopHandle {
    pub fn same(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }

    pub fn active(&self) -> bool {
        self.0.lock().is_ok_and(|control| control.is_some())
    }

    pub fn stop(&self) {
        let mut control = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(target) = control.take() {
            target.stop();
        }
    }
}

struct Lease {
    stop: StopHandle,
    _permit: SemaphorePermit<'static>,
}

impl Drop for Lease {
    fn drop(&mut self) {
        self.stop.0.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(send) = OVERLAY.get() {
            send(OverlayEvent::Close(self.stop.clone()));
        }
    }
}

pub(crate) struct DesktopSession {
    target: Controlled,
    lease: Mutex<Option<Lease>>,
}

impl DesktopSession {
    pub fn install(registry: &mut ToolRegistry, target: Controlled) -> Arc<Self> {
        let session = Arc::new(Self {
            target,
            lease: Mutex::default(),
        });
        let mut spec = agent_tools_computer::computer::spec::<ToolCtx>();
        let exec = spec.exec;
        let controller = session.clone();
        spec.exec = Arc::new(move |args, ctx| {
            let controller = controller.clone();
            let exec = exec.clone();
            async move {
                let action = agent_tools_computer::computer::action_of(&args);
                let permission = controller
                    .target
                    .input_permission(&action)
                    .ok_or_else(|| ToolError::Failed("desktop control no longer allowed".into()))?;
                let stop = controller.acquire()?;
                let direction = if action == "scroll" {
                    match args["scroll_direction"].as_str().map(str::trim) {
                        Some("down") => Some(ScrollDir::Down),
                        Some("up") => Some(ScrollDir::Up),
                        Some("left") => Some(ScrollDir::Left),
                        Some("right") => Some(ScrollDir::Right),
                        _ => None,
                    }
                } else {
                    None
                };
                let pointer = OVERLAY
                    .get()
                    .filter(|_| settings().show_cursor)
                    .and_then(|_| Preview::new(&args, &ctx, direction.is_some()));
                let mut keys = OVERLAY
                    .get()
                    .filter(|_| settings().show_cursor)
                    .and_then(|_| key_caps(&action, &args));
                let _cursor = if pointer.is_some() || keys.is_some() {
                    Some(CURSOR.lock().await)
                } else {
                    None
                };
                let preview = match pointer {
                    Some(p) if p.show(&stop).await => Some(p),
                    _ => None,
                };
                if controller.target.input_permission(&action) != Some(permission)
                    || !settings().enabled
                    || !stop.active()
                    || ctx
                        .cancel
                        .as_ref()
                        .is_some_and(|c| c.load(Ordering::Acquire))
                {
                    return Err(ToolError::Failed("desktop control stopped".into()));
                }
                if let (Some(send), Some(end)) =
                    (OVERLAY.get(), preview.as_ref().and_then(|p| p.end))
                {
                    send(OverlayEvent::Move(stop.clone(), end, None));
                }
                if let (Some(send), Some(dir), Some(_)) = (OVERLAY.get(), direction, &preview) {
                    send(OverlayEvent::Scroll(stop.clone(), dir));
                }
                // Hold feedback spans the backend call. A short key tap is
                // animated only after the backend accepts the shortcut.
                let _hold = if action == "hold_key" {
                    keys.take().zip(OVERLAY.get()).map(|(caps, send)| {
                        send(OverlayEvent::Keys(stop.clone(), caps));
                        ReleaseKeys(stop.clone())
                    })
                } else {
                    None
                };
                let result = exec(args, ctx).await;
                if let Some(send) = OVERLAY.get() {
                    if result.is_ok() && stop.active() {
                        if let Some(caps) = keys {
                            send(OverlayEvent::Keys(stop.clone(), caps));
                            send(OverlayEvent::KeysUp(stop.clone()));
                        } else if preview.is_some_and(|p| p.click) {
                            send(OverlayEvent::Click(stop.clone()));
                        }
                    }
                }
                result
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
        let stop = StopHandle(Arc::new(Mutex::new(Some(self.target.clone()))));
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
            unreachable!()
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
            if ready && x != 0 {
                assert!(matches!(rx.recv().await, Some(OverlayEvent::Click(_))));
            }
            assert!(rx.try_recv().is_err());
        }
        assert_eq!(pointer.0.load(Ordering::SeqCst), 3);
        let task = click(50);
        let Some(OverlayEvent::Move(_, _, Some(ack))) = rx.recv().await else {
            panic!()
        };
        ack.send(Ok(())).unwrap();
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
