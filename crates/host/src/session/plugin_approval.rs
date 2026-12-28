//! Managed slash commands bypass the model loop. Give them the same typed
//! approval flow, without interpreting question answers as tool decisions.
use agent_ipc::{AgentState, UiEvent};
use agent_kernel::channels::UiSink;
use std::{
    sync::{
        atomic::{AtomicU64, Ordering},
        Mutex,
    },
    time::Duration,
};
use tokio::{sync::oneshot, time::Instant};

// Keep host IDs separate from kernel counters and exact in JSON/JS clients.
const FIRST_HOST_ID: u64 = 1 << 52;
static NEXT: AtomicU64 = AtomicU64::new(FIRST_HOST_ID);

struct Card {
    id: u64,
    event: UiEvent,
    reply: oneshot::Sender<bool>,
    deadline: Option<Instant>,
}

#[derive(Default)]
pub(crate) struct PluginApproval(Mutex<Option<Card>>);

struct Registration<'a> {
    slot: &'a Mutex<Option<Card>>,
    id: u64,
}
impl Drop for Registration<'_> {
    fn drop(&mut self) {
        self.slot
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take_if(|card| card.id == self.id);
    }
}

impl PluginApproval {
    pub(crate) fn pending(&self) -> Option<UiEvent> {
        self.0.lock().ok()?.as_ref().map(|card| card.event.clone())
    }

    pub(crate) fn decide(
        &self,
        id: u64,
        approved: bool,
        action: Option<&str>,
    ) -> Option<Result<(), String>> {
        if id < FIRST_HOST_ID {
            return None;
        }
        let stale = || format!("审批 #{id} 已失效或已提交");
        if action.is_some() {
            return Some(Err(format!("审批 #{id} 不支持该操作")));
        }
        let card =
            self.0.lock().ok()?.take_if(|card| {
                card.id == id && card.deadline.is_none_or(|end| Instant::now() < end)
            });
        Some(
            card.ok_or_else(stale)
                .and_then(|card| card.reply.send(approved).map_err(|_| stale())),
        )
    }

    pub(super) async fn request(
        &self,
        ui: &UiSink,
        tool: &str,
        diff: String,
        timeout: Duration,
        active: impl Fn() -> bool,
    ) -> bool {
        if !active() {
            return false;
        }
        let request_id = NEXT.fetch_add(1, Ordering::Relaxed);
        let event = UiEvent::ApprovalRequested {
            reason: Some("plugin".into()),
            call_id: None,
            request_id,
            tool_name: tool.into(),
            diff: diff.clone(),
            fuzzy: false,
            actions: vec![],
            child_id: None,
        };
        let (reply, mut decision) = oneshot::channel();
        let deadline = (!timeout.is_zero())
            .then(|| Instant::now().checked_add(timeout))
            .flatten();
        {
            let Ok(mut pending) = self.0.lock() else {
                return false;
            };
            if pending.is_some() {
                return false;
            }
            *pending = Some(Card {
                id: request_id,
                event: event.clone(),
                reply,
                deadline,
            });
        }
        let _registration = Registration {
            slot: &self.0,
            id: request_id,
        };
        let _ = ui.send(UiEvent::StateChanged(
            AgentState::AwaitingToolConfirmation {
                tool_name: tool.into(),
                diff_summary: diff,
            },
        ));
        if ui.send(event).is_err() {
            return false;
        }
        loop {
            if !active() {
                return false;
            }
            let now = Instant::now();
            if deadline.is_some_and(|end| now >= end) {
                let _ = ui.send(UiEvent::ApprovalTimedOut {
                    request_id,
                    child_id: None,
                });
                return false;
            }
            let check = now + Duration::from_millis(50);
            tokio::select! {
                result = &mut decision => return result.unwrap_or(false) && active(),
                _ = tokio::time::sleep_until(deadline.map_or(check, |end| end.min(check))) => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use agent_kernel::channels::ui_channels;
    use std::sync::atomic::AtomicBool;

    #[tokio::test(start_paused = true)]
    async fn only_a_live_one_time_decision_can_approve_a_plugin() {
        let inbox = PluginApproval::default();
        let ui = ui_channels::<()>();
        let live = AtomicBool::new(true);
        let request = |timeout| {
            inbox.request(
                &ui.event_tx,
                "plugin.echo",
                "checked".into(),
                timeout,
                || live.load(Ordering::Acquire),
            )
        };
        let id = || match inbox.pending().unwrap() {
            UiEvent::ApprovalRequested { request_id, .. } => request_id,
            _ => panic!("expected approval"),
        };
        for approve in [true, false] {
            let (outcome, previous) = tokio::join!(request(Duration::ZERO), async {
                tokio::task::yield_now().await;
                let key = id();
                assert!(inbox.decide(key + 1, true, None).unwrap().is_err());
                assert!(inbox.decide(key, true, Some("workspace")).unwrap().is_err());
                inbox.decide(key, approve, None).unwrap().unwrap();
                key
            });
            assert_eq!(outcome, approve);
            assert!(inbox.decide(previous, true, None).unwrap().is_err());
            assert!(inbox.pending().is_none());
        }
        assert!(!request(Duration::from_millis(5)).await);
        assert!(inbox.pending().is_none());
        let (cancelled, ()) = tokio::join!(request(Duration::ZERO), async {
            tokio::task::yield_now().await;
            live.store(false, Ordering::Release);
        });
        assert!(!cancelled);
        assert!(inbox.pending().is_none());
        assert!(inbox.decide(7, true, None).is_none());
    }
}
