//! Inspect shared state, then fence each idle actor at a durable boundary.
//! Dropping a partial barrier releases every participant without closing it.
use super::WorkspaceCore;
use crate::command::UiCommand;
use agent_kernel::tools::delegate::{active_children, pending_child_approvals};
use agent_tools_shell::bg::BgJobState;
use std::{sync::atomic::Ordering, time::Instant};

pub(super) fn blocker(h: &super::super::SessionHandle) -> Option<&'static str> {
    check(h, h.running)
}

/// After the runtime has exited, the manager's last published "running"
/// flag can be stale. All other save, queue and resource checks still apply.
pub(super) fn safely_retired(h: &super::super::SessionHandle) -> bool {
    !h.lifecycle.live() && h.cmd_tx.is_closed() && check(h, false).is_none()
}

fn check(h: &super::super::SessionHandle, running: bool) -> Option<&'static str> {
    if h.lifecycle.settings_pending() {
        return Some("unsaved settings");
    }
    if h.lifecycle.conflicted() {
        return Some("history conflict");
    }
    if !h.queue.try_lock().is_ok_and(|q| q.is_empty()) {
        return Some("pending queue");
    }
    if let Some(reason) = work(h, running) {
        return Some(reason);
    }
    if !h.lifecycle.idle(|| {
        h.cmd_tx.capacity() == h.cmd_tx.max_capacity()
            && h.steer_tx.capacity() == h.steer_tx.max_capacity()
    }) {
        return Some("pending command or save");
    }
    None
}

// A conflict intentionally retains dirty history and a parked queue. Neither
// may mask another live resource when replacing the actor after user review.
pub(super) fn active_work(h: &super::super::SessionHandle) -> Option<&'static str> {
    work(h, h.running)
}

fn work(h: &super::super::SessionHandle, running: bool) -> Option<&'static str> {
    if h.parent_approval().is_some() || !pending_child_approvals(h.child_owner).is_empty() {
        return Some("approval");
    }
    if h.ask.pending_question().is_some() {
        return Some("question");
    }
    if !active_children(h.child_owner).is_empty() {
        return Some("delegate");
    }
    if h.bg_jobs
        .jobs()
        .iter()
        .any(|j| matches!(j.state, BgJobState::Running | BgJobState::Paused))
    {
        return Some("background job");
    }
    if h.code_mode
        .as_ref()
        .is_some_and(|c| c.has_unresolved_view())
    {
        return Some("execution view");
    }
    if running {
        return Some("turn");
    }
    if h.lifecycle.settling.load(Ordering::Acquire) {
        return Some("saving turn");
    }
    if h.lifecycle.titling.load(Ordering::Acquire) {
        return Some("saving title");
    }
    None
}

#[derive(Default)]
pub struct Frozen(Vec<tokio::sync::oneshot::Sender<()>>);
impl Frozen {
    pub fn commit(self) {
        for actor in self.0 {
            let _ = actor.send(());
        }
    }
}
impl WorkspaceCore {
    pub fn blockers(&self) -> Vec<(i64, &'static str)> {
        match self.manager.try_lock() {
            Ok(manager) => manager
                .handles
                .iter()
                .filter_map(|(&id, h)| blocker(h).map(|r| (id, r)))
                .collect(),
            Err(std::sync::TryLockError::WouldBlock) => vec![(0, "workspace busy")],
            Err(_) => vec![(0, "workspace unavailable")],
        }
    }

    pub fn freeze(&self, deadline: Instant) -> Result<Frozen, String> {
        let participants = {
            // The manager can be writing to disk. Never let it pin the
            // upgrade lease indefinitely or miss the actor freeze deadline.
            let manager = loop {
                match self.manager.try_lock() {
                    Ok(manager) => break manager,
                    Err(std::sync::TryLockError::WouldBlock) if Instant::now() < deadline => {
                        std::thread::sleep(std::time::Duration::from_millis(5));
                    }
                    Err(_) => return Err("Workspace unavailable during freeze".into()),
                }
            };
            let mut pending = Vec::new();
            for (&id, h) in &manager.handles {
                if let Some(reason) = blocker(h) {
                    return Err(format!("Session #{id} · {reason}"));
                }
                if !h.lifecycle.live() {
                    continue;
                }
                let (reply, ready) = std::sync::mpsc::sync_channel(1);
                h.cmd_tx
                    .try_send(UiCommand::Internal(crate::command::Internal::Freeze(reply)))
                    .map_err(|_| format!("Session #{id} unavailable"))?;
                pending.push((id, ready));
            }
            pending
        };
        let mut frozen = Frozen::default();
        for (id, ready) in participants {
            let actor = ready
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .map_err(|_| format!("Session #{id} did not reach a checkpoint"))?
                .map_err(|reason| format!("Session #{id} · {reason}"))?;
            frozen.0.push(actor);
        }
        Ok(frozen)
    }
}
