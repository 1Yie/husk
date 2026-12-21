//! Desktop input is exclusive across actors. A turn acquires it only after
//! approval, immediately before its first action, including in full access.
use crate::session_manager::Controlled;
use agent_kernel::tools::{registry::ToolError, ToolCtx, ToolRegistry};
use futures::FutureExt;
use std::sync::{atomic::Ordering, Arc, Mutex, OnceLock};
use tokio::sync::{oneshot, Semaphore, SemaphorePermit};

static INPUT: Semaphore = Semaphore::const_new(1);
static OVERLAY: OnceLock<Box<dyn Fn(OverlayEvent) + Send + Sync>> = OnceLock::new();

/// Shell integration is optional for non-graphical hosts. The Tauri shell
/// acknowledges the HUD on its main thread before an input can be delivered.
pub fn install_overlay(show: impl Fn(OverlayEvent) + Send + Sync + 'static) {
    assert!(
        OVERLAY.set(Box::new(show)).is_ok(),
        "desktop overlay installed twice"
    );
}

pub enum OverlayEvent {
    Show(StopHandle, String, oneshot::Sender<Result<(), String>>),
    Idle(StopHandle),
    Close(StopHandle),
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
                if let Some(send) = OVERLAY.get() {
                    let (tx, rx) = oneshot::channel();
                    send(OverlayEvent::Show(stop.clone(), action.clone(), tx));
                    tokio::time::timeout(std::time::Duration::from_secs(5), rx)
                        .await
                        .map_err(|_| ToolError::Failed("desktop HUD timed out".into()))?
                        .map_err(|_| ToolError::Failed("desktop HUD unavailable".into()))?
                        .map_err(ToolError::Failed)?;
                }
                if controller.target.input_permission(&action) != Some(permission)
                    || !stop.active()
                    || ctx
                        .cancel
                        .as_ref()
                        .is_some_and(|c| c.load(Ordering::Acquire))
                {
                    return Err(ToolError::Failed("desktop control stopped".into()));
                }
                let result = exec(args, ctx).await;
                if let Some(send) = OVERLAY.get() {
                    send(OverlayEvent::Idle(stop));
                }
                result
            }
            .boxed()
        });
        registry.register(spec);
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
    use agent_capabilities::{DesktopCtx, WorkspaceCtx};
    use agent_kernel::{
        channels::UiSink, permissions::PermissionGate, tools::delegate::ChildOwner,
    };
    use std::sync::{atomic::AtomicBool, RwLock};

    fn session(
        gate: Arc<RwLock<PermissionGate>>,
    ) -> (Arc<DesktopSession>, ToolRegistry, Arc<AtomicBool>) {
        let cancel = Arc::new(AtomicBool::new(false));
        let target = Controlled::new(ChildOwner::new(), cancel.clone(), gate, UiSink::channel().0);
        let mut registry = ToolRegistry::default();
        let control = DesktopSession::install(&mut registry, target);
        (control, registry, cancel)
    }

    #[tokio::test]
    async fn desktop_is_exclusive_until_turn_end_and_waits_for_a_working_hud() {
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
        let Some(OverlayEvent::Show(old, action_name, ack)) = rx.recv().await else {
            panic!()
        };
        assert_eq!(action_name, "wait");
        assert!(!task.is_finished());
        assert!(b.acquire().is_err());
        ack.send(Err("HUD failed".into())).unwrap();
        assert_eq!(task.await.unwrap().unwrap_err().to_string(), "HUD failed");
        let task = tokio::spawn(action());
        let Some(OverlayEvent::Show(same, _, ack)) = rx.recv().await else {
            panic!()
        };
        assert!(same.same(&old));
        ack.send(Ok(())).unwrap();
        assert!(task
            .await
            .unwrap()
            .unwrap_err()
            .to_string()
            .contains("backend reached"));
        assert!(matches!(rx.recv().await, Some(OverlayEvent::Idle(_))));
        let task = tokio::spawn(action());
        let Some(OverlayEvent::Show(_, _, ack)) = rx.recv().await else {
            panic!()
        };
        gate.write()
            .unwrap()
            .set_mode(agent_kernel::permissions::PermissionMode::DontAsk);
        ack.send(Ok(())).unwrap();
        assert_eq!(
            task.await.unwrap().unwrap_err().to_string(),
            "desktop control stopped"
        );
        drop(turn);
        assert!(matches!(rx.recv().await, Some(OverlayEvent::Close(_))));
        let next = a.turn();
        let fresh = a.acquire().unwrap();
        old.stop();
        assert!(!cancel_a.load(Ordering::Acquire));
        fresh.stop();
        assert!(cancel_a.load(Ordering::Acquire));
        assert!(!cancel_b.load(Ordering::Acquire));
        drop(next);
        assert!(b.acquire().is_ok());
    }
}
