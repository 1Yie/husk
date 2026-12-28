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

// A failed save keeps the actor resident. A user may explicitly resolve its
// unsaved history, but must never displace a command still being processed.
#[derive(Default, PartialEq, Eq)]
enum Activity {
    #[default]
    Idle,
    Processing,
    // The renderer received the terminal event, but the actor still owns
    // the history commit, request receipt and device lease.
    Finishing,
    UnsavedHistory,
    UnsavedSettings,
}

#[derive(Default)]
struct Progress {
    activity: Activity,
    pending_status: usize,
}

#[derive(Default)]
pub(crate) struct Lifecycle {
    // Serialize durable admission per actor. Never wait for this lock while
    // holding the workspace manager needed by cancellation and approvals.
    pub(crate) admissions: Mutex<()>,
    pub(crate) devices: std::sync::Arc<crate::device::Slot>,
    pub(crate) plugin_approval: super::plugin_approval::PluginApproval,
    phase: Mutex<Phase>,
    progress: Mutex<Progress>,
    settled: std::sync::Condvar,
    conflict: Mutex<Option<std::sync::Arc<[husk_llm::ChatMessage]>>>,
    instance: std::sync::OnceLock<u64>,
    // A title task retains the actor for shutdown but is independent of
    // foreground admission. Its compare-and-set cannot overwrite a rename.
    pub(crate) titling: std::sync::atomic::AtomicBool,
    pub(crate) compacting: std::sync::atomic::AtomicBool,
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

    pub(crate) fn conflict(&self, history: Vec<husk_llm::ChatMessage>) {
        *self.conflict.lock().unwrap() = Some(history.into());
    }

    pub(crate) fn conflicted(&self) -> bool {
        self.conflict.lock().unwrap().is_some()
    }

    pub(crate) fn local_history(&self) -> Option<std::sync::Arc<[husk_llm::ChatMessage]>> {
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
            let mut progress = self.progress.lock().unwrap_or_else(|e| e.into_inner());
            let polled = rx.poll_recv(cx);
            if matches!(polled, std::task::Poll::Ready(Some(_))) {
                progress.activity = Activity::Processing;
            }
            polled
        })
        .await
    }

    pub(crate) fn idle(&self, empty: impl FnOnce() -> bool) -> bool {
        self.progress
            .lock()
            .is_ok_and(|p| p.activity == Activity::Idle && empty())
    }

    pub(crate) fn terminal_event(&self) {
        let mut progress = self.progress.lock().unwrap_or_else(|e| e.into_inner());
        if progress.activity == Activity::Processing {
            progress.activity = Activity::Finishing;
        }
    }

    pub(crate) fn queue_status(&self) {
        self.progress
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .pending_status += 1;
    }

    pub(super) fn finish_status(&self) {
        self.progress
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .pending_status -= 1;
        self.settled.notify_all();
    }

    /// A read-only execution probe may already be queued when the previous
    /// reply reaches the renderer. Wait for both, without bypassing admission.
    pub(crate) fn wait_for_window(&self) {
        let progress = self.progress.lock().unwrap_or_else(|e| e.into_inner());
        drop(
            self.settled
                .wait_timeout_while(progress, std::time::Duration::from_secs(1), |p| {
                    p.activity == Activity::Finishing || p.pending_status != 0
                }),
        );
    }

    pub(crate) fn can_resolve_history(&self, empty: impl FnOnce() -> bool) -> bool {
        // Admission locks the lifecycle before rechecking its handle in the
        // manager. Never wait for it in the reverse order.
        let Ok(_admission) = self.admissions.try_lock() else {
            return false;
        };
        self.progress.lock().is_ok_and(|p| {
            matches!(p.activity, Activity::Idle | Activity::UnsavedHistory) && empty()
        })
    }

    pub(crate) fn settings_pending(&self) -> bool {
        self.progress
            .lock()
            .is_ok_and(|p| p.activity == Activity::UnsavedSettings)
    }

    pub(crate) fn live(&self) -> bool {
        matches!(*self.phase(), Phase::Selected | Phase::Parked)
    }

    pub(crate) fn attached(&self) -> bool {
        !matches!(*self.phase(), Phase::Closing | Phase::Stopped)
    }

    pub(crate) fn close(&self) {
        self.devices.revoke();
        let mut phase = self.phase();
        *phase = match *phase {
            Phase::Retired | Phase::Stopped => Phase::Stopped,
            _ => Phase::Closing,
        };
        self.detached.notify_one();
    }

    pub(crate) fn stopped(&self) {
        self.devices.revoke();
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

    /// A freeze runs in the actor's own command pump. Temporary grants and
    /// undo buffers expire on shutdown. Unpublished or failed writes must not.
    pub(super) async fn freeze_ready(&mut self) -> Result<(), String> {
        use agent_kernel::tools::delegate::{active_children, pending_child_approvals};
        use agent_tools_shell::{bg::BgJobState, services::ServiceRegistrySlot};
        if let Some(checkpoint) = &self.checkpoint {
            checkpoint.drain().await;
        }
        if self.lifecycle.conflicted() || self.dirty_history || self.request.is_some() {
            return Err("unsaved history".into());
        }
        if self.settings_retry.is_some() {
            self.persist_settings();
        }
        if self.settings_retry.is_some() {
            return Err("unsaved settings".into());
        }
        if self.state.is_active()
            || self.turn_started_at.is_some()
            || !self.titles.is_empty()
            || self.cmd_rx.capacity() != self.cmd_rx.max_capacity()
            || !self.io.steer_rx.is_empty()
            || !self.wake_rx.is_empty()
            || !self.queued.lock().is_ok_and(|q| q.is_empty())
        {
            return Err("pending work".into());
        }
        if self.lifecycle.plugin_approval.pending().is_some()
            || self.approvals().pending().is_some()
            || self.ask_channel.pending_question().is_some()
            || !pending_child_approvals(self.child_owner()).is_empty()
            || !active_children(self.child_owner()).is_empty()
        {
            return Err("approval or delegate".into());
        }
        if self
            .bg_jobs
            .jobs()
            .iter()
            .any(|j| matches!(j.state, BgJobState::Running | BgJobState::Paused))
        {
            return Err("background job".into());
        }
        if let Some(registry) = self.ctx.ext.get::<ServiceRegistrySlot>() {
            if registry.0.services().await.iter().any(|s| s.active) {
                return Err("service".into());
            }
        }
        if self
            .code_mode
            .as_ref()
            .is_some_and(|h| h.has_unresolved_view())
        {
            return Err("execution view".into());
        }
        if let Some(store) = &self.store {
            if store
                .execution_view_control(self.session_id)
                .map_err(|e| e.to_string())?
                .is_some_and(|v| v.phase != husk_store::ExecutionViewPhase::Closed)
            {
                return Err("stored execution view".into());
            }
            if !self.bg_jobs.jobs().is_empty() {
                store
                    .save_bg_jobs(
                        self.session_id,
                        &super::bg_record(&self.bg_restored, &self.bg_jobs),
                    )
                    .map_err(|e| e.to_string())?;
            }
        }
        Ok(())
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
        if self.lifecycle.plugin_approval.pending().is_some()
            || self.approvals().pending().is_some()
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
                Ok(Some(view)) if view.phase == husk_store::ExecutionViewPhase::Closed => {}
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
        self.settings_retry.map(|_| "unsaved settings")
    }

    pub(super) async fn retire_if_idle(&mut self) -> bool {
        self.lifecycle.titling.store(
            !self.titles.is_empty(),
            std::sync::atomic::Ordering::Release,
        );
        let state = if self.settings_retry.is_some() {
            Activity::UnsavedSettings
        } else if self.dirty_history {
            Activity::UnsavedHistory
        } else {
            Activity::Idle
        };
        self.lifecycle
            .progress
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .activity = state;
        self.lifecycle.settled.notify_all();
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
            || self.io.steer_rx.capacity() != self.io.steer_rx.max_capacity()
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
