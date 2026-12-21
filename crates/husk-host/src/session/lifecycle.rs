use std::sync::{Mutex, MutexGuard};

use tokio::sync::Notify;

use super::SessionActor;

#[derive(Default, PartialEq, Eq)]
enum Phase {
    #[default]
    Selected,
    Parked,
    Retired,
    Closing,
    Stopped,
}

#[derive(Default)]
pub(crate) struct Lifecycle {
    phase: Mutex<Phase>,
    busy: Mutex<bool>,
    conflict: Mutex<Option<Vec<agent_llm::ChatMessage>>>,
    instance: std::sync::OnceLock<u64>,
    pub(crate) settling: std::sync::atomic::AtomicBool,
    pub(crate) sequence: std::sync::atomic::AtomicU64,
    parked_at: Mutex<Option<std::time::Instant>>,
    pub(super) parked: Notify,
    pub(crate) detached: Notify,
}

impl Lifecycle {
    pub(crate) fn instance(&self) -> u64 {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        *self
            .instance
            .get_or_init(|| NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
    }

    pub(crate) fn conflict(&self, history: Vec<agent_llm::ChatMessage>) {
        *self.conflict.lock().unwrap() = Some(history);
    }

    pub(crate) fn conflicted(&self) -> bool {
        self.conflict.lock().unwrap().is_some()
    }

    pub(crate) fn local_history(&self) -> Option<Vec<agent_llm::ChatMessage>> {
        self.conflict.lock().unwrap().clone()
    }

    fn phase(&self) -> MutexGuard<'_, Phase> {
        self.phase.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(crate) fn park(&self) {
        let mut phase = self.phase();
        if *phase == Phase::Selected {
            *phase = Phase::Parked;
            *self.parked_at.lock().unwrap() = Some(std::time::Instant::now());
            self.parked.notify_one();
        }
    }

    pub(crate) fn select(&self) -> Option<bool> {
        let mut phase = self.phase();
        if matches!(*phase, Phase::Selected | Phase::Parked) {
            let parked = *phase == Phase::Parked;
            *phase = Phase::Selected;
            Some(parked)
        } else {
            None
        }
    }

    // The manager must not see an empty channel between dequeue and the
    // first running event. Only poll under the guard, never await input there.
    pub(super) async fn receive<T>(&self, rx: &mut tokio::sync::mpsc::Receiver<T>) -> Option<T> {
        std::future::poll_fn(|cx| {
            let mut busy = self.busy.lock().unwrap_or_else(|e| e.into_inner());
            let polled = rx.poll_recv(cx);
            if matches!(polled, std::task::Poll::Ready(Some(_))) {
                *busy = true;
            }
            polled
        })
        .await
    }

    pub(crate) fn idle(&self, empty: impl FnOnce() -> bool) -> bool {
        self.busy.lock().is_ok_and(|busy| !*busy && empty())
    }

    pub(crate) fn live(&self) -> bool {
        matches!(*self.phase(), Phase::Selected | Phase::Parked)
    }

    pub(crate) fn attached(&self) -> bool {
        !matches!(*self.phase(), Phase::Closing | Phase::Stopped)
    }

    pub(crate) fn close(&self) {
        let mut phase = self.phase();
        *phase = match *phase {
            Phase::Retired | Phase::Stopped => Phase::Stopped,
            _ => Phase::Closing,
        };
        self.detached.notify_one();
    }

    pub(crate) fn stopped(&self) {
        let mut phase = self.phase();
        *phase = match *phase {
            Phase::Closing | Phase::Stopped => Phase::Stopped,
            _ => Phase::Retired,
        };
    }

    pub(crate) fn closing(&self) -> bool {
        *self.phase() == Phase::Closing
    }

    pub(crate) fn while_live<T>(&self, f: impl FnOnce() -> T) -> Option<T> {
        let phase = self.phase();
        matches!(*phase, Phase::Selected | Phase::Parked).then(f)
    }
}

impl SessionActor {
    pub(super) async fn stop_background(&self) {
        use agent_tools_shell::{bg::BgJobState, services::ServiceRegistrySlot};

        self.background_cancel
            .store(true, std::sync::atomic::Ordering::Release);
        agent_kernel::tools::delegate::abort_children(self.child_owner());
        for job in self.bg_jobs.jobs() {
            if matches!(job.state, BgJobState::Running | BgJobState::Paused) {
                if let Err(error) = self.bg_jobs.kill(&job.id).await {
                    tracing::warn!(%error, job = job.id, "could not stop background job");
                }
            }
        }
        if let Some(registry) = self.ctx.ext.get::<ServiceRegistrySlot>() {
            for service in registry.0.services().await {
                if service.active {
                    if let Err(error) = registry.0.stop(&service.id).await {
                        tracing::warn!(%error, service = service.id, "could not stop service");
                    }
                }
            }
        }
    }

    async fn retained_by(&self) -> Option<&'static str> {
        use agent_kernel::tools::delegate::{active_children, pending_child_approvals};
        use agent_tools_shell::services::ServiceRegistrySlot;

        if self.lifecycle.conflicted() {
            return Some("history conflict");
        }
        if self.state.is_active() || self.turn_started_at.is_some() {
            return Some("turn");
        }
        if self.approvals().pending().is_some()
            || self.ask_channel.pending_question().is_some()
            || !pending_child_approvals(self.child_owner()).is_empty()
        {
            return Some("interaction");
        }
        if !active_children(self.child_owner()).is_empty() || !self.bg_jobs.jobs().is_empty() {
            return Some("background work");
        }
        if self
            .code_mode
            .as_ref()
            .is_some_and(|h| h.has_unresolved_view())
        {
            return Some("execution view");
        }
        if let Some(store) = &self.store {
            match store.execution_view_control(self.session_id) {
                Ok(None) => {}
                Ok(Some(view)) if view.phase == agent_store::ExecutionViewPhase::Closed => {}
                _ => return Some("stored execution view"),
            }
        }
        if let Some(registry) = self.ctx.ext.get::<ServiceRegistrySlot>() {
            if registry.0.services().await.iter().any(|s| s.active) {
                return Some("service");
            }
        }
        if !self
            .permissions_slot
            .read()
            .is_ok_and(|g| !g.has_session_grants())
        {
            return Some("temporary grants");
        }
        if self.dirty_history || !self.titles.is_empty() || self.hunks.lock().total_hunks() != 0 {
            return Some("unpublished state");
        }
        self.resident
    }

    pub(super) async fn retire_if_idle(&mut self) -> bool {
        *self
            .lifecycle
            .busy
            .lock()
            .unwrap_or_else(|e| e.into_inner()) =
            self.dirty_history || self.resident.is_some() || !self.titles.is_empty();
        if *self.lifecycle.phase() != Phase::Parked {
            return false;
        }
        let parked_ms = self
            .lifecycle
            .parked_at
            .lock()
            .unwrap()
            .map(|t| t.elapsed().as_millis() as u64);
        if let Some(reason) = self.retained_by().await {
            tracing::debug!(
                session = self.session_id,
                reason,
                parked_ms,
                "retaining parked actor"
            );
            return false;
        }
        // Only the actor can prove quiescence. Selection and retirement race
        // for this same transition; no database or async work under the guard.
        let mut phase = self.lifecycle.phase();
        if *phase != Phase::Parked
            || self.cmd_rx.capacity() != self.cmd_rx.max_capacity()
            || !self.io.steer_rx.is_empty()
            || !self.io.notice_rx.is_empty()
            || !self.wake_rx.is_empty()
            || !self.queued.lock().is_ok_and(|q| q.is_empty())
        {
            return false;
        }
        self.cmd_rx.close();
        *phase = Phase::Retired;
        tracing::debug!(session = self.session_id, parked_ms, "retired idle actor");
        true
    }
}
