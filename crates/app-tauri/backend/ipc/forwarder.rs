//! Forward instance-checked events in the shell's `{ root, session, event }` envelope.

use std::sync::atomic::{AtomicU64, Ordering};

use std::sync::{Arc, Mutex};

use tauri::{AppHandle, Emitter};

use husk_host::session_manager::SessionManager;

pub(super) static EMIT_RETRIES: AtomicU64 = AtomicU64::new(0);
pub(super) static EMIT_LOST: AtomicU64 = AtomicU64::new(0);

pub fn spawn(
    app: AppHandle,
    mut rx: husk_host::session_manager::SessionEvents,
    mgr: Arc<Mutex<SessionManager>>,
) {
    std::thread::Builder::new()
        .name("tauri-event-fwd".into())
        .spawn(move || {
            let mut sequence = 0u64;
            while let Some(message) = rx.blocking_recv() {
                if !message.apply(&mgr) {
                    continue;
                }
                let Some((instance, session_seq)) = message.next_cursor() else {
                    continue;
                };
                let (root, session_id, ev) = (message.root, message.id, message.event);
                // Small envelope so the frontend routes by workspace +
                // session without re-parsing the payload.
                sequence += 1;
                let envelope = serde_json::json!({
                    "seq": sequence,
                    "instance":instance, "session_seq":session_seq,
                    "root": root,
                    "session": session_id,
                    "event": ev,
                });
                if let Err(err) = app.emit("agent://event", &envelope) {
                    let failed_emits = EMIT_RETRIES.fetch_add(1, Ordering::Relaxed) + 1;
                    tracing::warn!(session_id, failed_emits, %err, "UI event delivery failed");
                    // Retry before advancing the ordered stream. Persisted
                    // history and pending-card snapshots remain recoverable.
                    std::thread::sleep(std::time::Duration::from_millis(10));
                    if let Err(err) = app.emit("agent://event", &envelope) {
                        let lost = EMIT_LOST.fetch_add(1, Ordering::Relaxed) + 1;
                        tracing::error!(session_id, lost, %err, "UI event retry failed");
                    }
                }
            }
        })
        .expect("spawn tauri event forwarder");
}
