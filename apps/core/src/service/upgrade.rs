//! A bounded, renewable-by-retry upgrade drain. Only the window that began
//! the drain may commit it. A lost initiator or a missed deadline resumes work.
use super::*;
use husk_host::session_manager::Frozen;
use std::{sync::Mutex, time::Instant};

struct Lease {
    owner: String,
    ticket: String,
    deadline: Instant,
}
pub(super) struct Upgrade {
    lease: Mutex<Option<Lease>>,
    stop: tokio::sync::watch::Sender<bool>,
}
impl Default for Upgrade {
    fn default() -> Self {
        Self {
            lease: Mutex::default(),
            stop: tokio::sync::watch::channel(false).0,
        }
    }
}
impl Upgrade {
    pub fn stopping(&self) -> bool {
        *self.stop.borrow()
    }
    pub async fn closed(&self) {
        let mut rx = self.stop.subscribe();
        if !*rx.borrow_and_update() {
            let _ = rx.changed().await;
        }
    }
    pub fn active(&self) -> bool {
        self.lease.try_lock().map(|l| l.is_some()).unwrap_or(true)
    }
}

impl Service {
    pub(super) fn workspaces(&self) -> Result<Vec<(PathBuf, Arc<Core>)>, String> {
        let slots = self
            .projects
            .lock()
            .map_err(|e| e.to_string())?
            .iter()
            .map(|(path, slot)| (path.clone(), slot.clone()))
            .collect::<Vec<_>>();
        let mut projects = Vec::new();
        for (root, slot) in slots {
            let guard = slot.try_lock().map_err(|_| "Workspace is starting")?;
            if let Some(core) = guard.as_ref() {
                projects.push((root, core.clone()));
            }
        }
        Ok(projects)
    }

    fn pending_work(&self) -> Vec<Value> {
        let mut blockers = Vec::new();
        if husk_context::memory::semantic::loading() {
            blockers.push(json!({"reason":"semantic model load"}));
        }
        let (_, jobs) = self.gate.status();
        if jobs != 0 {
            blockers.push(json!({"reason":"active request","count":jobs}));
        }
        match self.workspaces() {
            Ok(projects) => {
                for (root, p) in projects {
                    for (session, reason) in p.host.blockers() {
                        blockers.push(json!({"root":root,"session":session,"reason":reason}));
                    }
                }
            }
            Err(reason) => blockers.push(json!({"reason":reason})),
        }
        blockers
    }

    pub(super) fn phase(&self, phase: &str) {
        self.windows.events.send(Arc::new(json!({"control":phase})));
    }

    pub(super) fn expire(&self, closed: Option<&str>) {
        if self.upgrade.stopping() {
            return;
        }
        let mut lease = if closed.is_some() {
            self.upgrade.lease.lock().ok()
        } else {
            self.upgrade.lease.try_lock().ok()
        };
        let Some(lease) = lease.as_deref_mut() else {
            return;
        };
        if lease
            .as_ref()
            .is_some_and(|l| l.deadline <= Instant::now() || closed == Some(l.owner.as_str()))
            && !self.upgrade.stopping()
        {
            *lease = None;
            if self.gate.resume() {
                self.phase("resumed");
            }
        }
    }

    pub(super) fn freeze(&self, deadline: Instant) -> Result<Vec<Frozen>, String> {
        if !self.gate.seal() {
            return Err("Existing requests are still finishing".into());
        }
        let result = (|| {
            if husk_context::memory::semantic::loading() {
                return Err("请先等待语义模型加载完成或取消下载".into());
            }
            let mut fences = Vec::new();
            for (root, project) in self.workspaces()? {
                fences.push(
                    project
                        .host
                        .freeze(deadline)
                        .map_err(|e| format!("{} · {e}", root.display()))?,
                );
            }
            if Instant::now() >= deadline {
                return Err("Upgrade timed out".into());
            }
            Ok(fences)
        })();
        if result.is_err() {
            self.gate.unseal();
        }
        result
    }

    // No outstanding admission and all participants acknowledged the durable
    // checkpoint. Close subscriptions only after the decision is irrevocable.
    pub(super) fn finish_stop(&self, frozen: Vec<Frozen>) {
        if let Ok(projects) = self.workspaces() {
            for (_, project) in projects {
                project.host.prepare_retirement();
            }
        }
        for fence in frozen {
            fence.commit();
        }
        self.upgrade.stop.send_replace(true);
    }

    pub(super) fn upgrade(&self, window: &str, op: &str, args: &Value) -> Result<Value, String> {
        self.expire(None);
        let mut lease = self.upgrade.lease.lock().map_err(|e| e.to_string())?;
        if self.upgrade.stopping() {
            return Err("Core is stopping".into());
        }
        if op == "upgrade_status" {
            return Ok(
                json!({"phase":if self.gate.status().0 {"draining"}else{"ready"},
                "shutdown_requested":self.gate.shutdown_requested(),
                "remaining_ms":lease.as_ref().map(|l|l.deadline.saturating_duration_since(Instant::now()).as_millis()),
                "blockers":self.pending_work()}),
            );
        }
        if op == "upgrade_begin" {
            let timeout = args["timeout_ms"]
                .as_u64()
                .unwrap_or(30_000)
                .clamp(250, 300_000);
            let ticket = shell::identity().map_err(|e| e.to_string())?;
            if lease.is_some() || !self.gate.drain() {
                return Err("Another shutdown is in progress".into());
            }
            *lease = Some(Lease {
                owner: window.to_string(),
                ticket: ticket.clone(),
                deadline: Instant::now() + Duration::from_millis(timeout),
            });
            self.phase("draining");
            return Ok(
                json!({"phase":"draining","ticket":ticket,"timeout_ms":timeout,"blockers":self.pending_work()}),
            );
        }
        let current = lease.as_ref().ok_or("Expired upgrade")?;
        if current.owner != window || args["ticket"] != current.ticket {
            return Err("Stale upgrade coordinator".into());
        }
        match op {
            "upgrade_abort" => {
                *lease = None;
                if self.gate.resume() {
                    self.phase("resumed");
                    Ok(json!({"phase":"ready"}))
                } else {
                    Ok(json!({"phase":"draining"}))
                }
            }
            "upgrade_commit" => {
                let deadline = current
                    .deadline
                    .min(Instant::now() + Duration::from_secs(5));
                let frozen = self.freeze(deadline)?;
                // Disconnect removes the window before waiting on this lease.
                // Recheck after the blocking checkpoints, at the commit boundary.
                if !self.windows.connected(window) || Instant::now() >= deadline {
                    drop(frozen);
                    self.gate.unseal();
                    *lease = None;
                    if self.gate.resume() {
                        self.phase("resumed");
                    }
                    return Err("Upgrade coordinator disconnected or expired".into());
                }
                self.finish_stop(frozen);
                Ok(json!({"phase":"stopping"}))
            }
            _ => Err("Unknown upgrade request".into()),
        }
    }
}
