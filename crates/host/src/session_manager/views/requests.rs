//! Admission and replay of work with a caller-issued identity.
use super::{SessionView, WorkspaceCore};
use crate::command::UiCommand;
use husk_store::{Receipt, RequestState};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::sync::atomic::Ordering;

fn validate(value: &str) -> Result<(), String> {
    if !(1..=128).contains(&value.len())
        || !value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-._:".contains(&b))
    {
        return Err("Invalid request identity".into());
    }
    Ok(())
}

fn result(row: Receipt, generation: &str, id: i64) -> Value {
    let mut state = row.state;
    if state == RequestState::Accepted && row.generation != generation {
        state = RequestState::Interrupted;
    }
    let mut reply = json!({"operation":row.operation,"client_id":row.client_id,"request_id":row.request_id,"session":id,"turn":row.turn,
        "generation":row.generation,"state":state});
    if state == RequestState::Interrupted {
        reply["input"] = json!(row.input);
    }
    reply
}

impl WorkspaceCore {
    pub fn receipt(
        &self,
        id: i64,
        client: &str,
        key: &str,
        generation: &str,
    ) -> Result<Value, String> {
        validate(client)?;
        validate(key)?;
        let store = self
            .manager
            .lock()
            .map_err(|e| e.to_string())?
            .store
            .clone();
        let row = store
            .receipt(id, client, key)
            .map_err(|e| e.to_string())?
            .ok_or("Unknown request")?;
        Ok(result(row, generation, id))
    }

    pub fn acknowledge_request(
        &self,
        id: i64,
        client: &str,
        key: &str,
        turn: &str,
    ) -> Result<(), String> {
        validate(client)?;
        validate(key)?;
        let store = self
            .manager
            .lock()
            .map_err(|e| e.to_string())?
            .store
            .clone();
        store
            .acknowledge_request(id, client, key, turn)
            .map_err(|e| e.to_string())?;
        self.changes.mark(id);
        Ok(())
    }

    pub fn interrupted(&self, id: i64, generation: &str) -> Result<Vec<Value>, String> {
        let store = self
            .manager
            .lock()
            .map_err(|e| e.to_string())?
            .store
            .clone();
        let rows = store.interrupted(id).map_err(|e| e.to_string())?;
        review_page(rows, generation, id).map_err(|e| e.to_string())
    }
}

// A fresh read of the journal index can return the same receipts in a
// different hash order. The GUI compares the turn sequence to decide whether
// to reload. Keep it stable and bound the review cards independently of the
// history page. Acknowledging a card makes room for the next full input.
fn review_page(
    mut pending: Vec<Receipt>,
    generation: &str,
    id: i64,
) -> std::io::Result<Vec<Value>> {
    const MAX_CARDS: usize = 3;
    const TARGET_BYTES: usize = 4 * 1024 * 1024;
    pending.sort_unstable_by(|a, b| a.turn.cmp(&b.turn));
    let total = pending.len();
    let mut page = Vec::new();
    let mut bytes = 0;
    for row in pending.into_iter().take(MAX_CARDS) {
        let item = result(row, generation, id);
        bytes += super::super::history::encoded_size(&item)?;
        if !page.is_empty() && bytes > TARGET_BYTES {
            break;
        }
        page.push(item);
    }
    let remaining = total - page.len();
    if remaining > 0 {
        page.last_mut().unwrap()["remaining"] = json!(remaining);
    }
    Ok(page)
}

enum Delivery {
    Session,
    Foreground,
    Child(u64),
    Queue {
        expected: Vec<String>,
        revision: Option<u64>,
        index: usize,
    },
}

impl SessionView {
    /// The managed window has one classification point for journalled work.
    /// Only non-delivery commands may take the ordinary dispatch path.
    pub fn window_command(
        &self,
        cmd: UiCommand,
        key: &str,
        generation: &str,
        caller: String,
    ) -> Result<Value, String> {
        let (op, text, delivery) = match cmd {
            UiCommand::Prompt { text } => ("prompt", text, Delivery::Session),
            UiCommand::Enqueue { text } => ("enqueue", text, Delivery::Session),
            UiCommand::Steer { text } => ("steer", text, Delivery::Session),
            UiCommand::SteerChild { child_id, text } => {
                ("steer_child", text, Delivery::Child(child_id))
            }
            UiCommand::PromoteQueued {
                expected,
                revision,
                index,
            } => {
                let text = expected.get(index).ok_or("无效的排队消息")?.clone();
                (
                    "promote",
                    text,
                    Delivery::Queue {
                        expected,
                        revision,
                        index,
                    },
                )
            }
            UiCommand::Retry => ("retry", String::new(), Delivery::Session),
            UiCommand::UndoLastTurn => ("undo", String::new(), Delivery::Session),
            other => {
                self.submit(other)?;
                return Ok(Value::Null);
            }
        };
        self.admit(
            op,
            text,
            "window",
            key,
            generation,
            Some(caller),
            delivery,
            |_| Err("请先允许本次操作。".into()),
        )
    }

    /// The active desktop window may offer native tools for an ordinary
    /// prompt. Use the normal receipt and retry identity even without devices.
    pub fn foreground_request(
        &self,
        cmd: UiCommand,
        key: &str,
        generation: &str,
        caller: String,
        authorize: impl FnOnce(&std::sync::Arc<crate::device::Link>) -> Result<(), String>,
    ) -> Result<Value, String> {
        let (op, text) = match cmd {
            UiCommand::Prompt { text } if crate::device::target(&text).is_none() => {
                ("prompt", text)
            }
            UiCommand::Retry => ("retry", String::new()),
            _ => return Err("无效的前台请求".into()),
        };
        self.admit(
            op,
            text,
            "window",
            key,
            generation,
            Some(caller),
            Delivery::Foreground,
            authorize,
        )
    }

    pub fn request(
        &self,
        op: &str,
        text: String,
        client: &str,
        request_id: &str,
        generation: &str,
    ) -> Result<Value, String> {
        self.request_from(op, text, client, request_id, generation, None)
    }

    pub fn request_from(
        &self,
        op: &str,
        text: String,
        client: &str,
        request_id: &str,
        generation: &str,
        caller: Option<String>,
    ) -> Result<Value, String> {
        self.checked_request(op, text, client, request_id, generation, caller, |_| {
            Err("请先允许本次操作。".into())
        })
    }

    /// A tightened device policy cannot allow a new request, but must not
    /// hide the durable receipt for an already admitted request either.
    pub fn checked_request(
        &self,
        op: &str,
        text: String,
        client: &str,
        request_id: &str,
        generation: &str,
        caller: Option<String>,
        authorize: impl FnOnce(&std::sync::Arc<crate::device::Link>) -> Result<(), String>,
    ) -> Result<Value, String> {
        self.admit(
            op,
            text,
            client,
            request_id,
            generation,
            caller,
            Delivery::Session,
            authorize,
        )
    }

    fn admit(
        &self,
        op: &str,
        text: String,
        client: &str,
        request_id: &str,
        generation: &str,
        caller: Option<String>,
        delivery: Delivery,
        authorize: impl FnOnce(&std::sync::Arc<crate::device::Link>) -> Result<(), String>,
    ) -> Result<Value, String> {
        validate(client)?;
        validate(request_id)?;
        if !matches!(op, "retry" | "undo") && text.trim().is_empty() {
            return Err("Empty prompt".into());
        }
        let id = self.id();
        let mut hash = Sha256::new();
        hash.update(format!("{op}\0{text}").as_bytes());
        match &delivery {
            Delivery::Session | Delivery::Foreground => {}
            Delivery::Child(id) => hash.update(id.to_le_bytes()),
            Delivery::Queue {
                expected,
                revision,
                index,
            } => {
                hash.update(
                    serde_json::to_vec(&(expected, revision, index)).map_err(|e| e.to_string())?,
                );
            }
        }
        let fingerprint = hash
            .finalize()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>();
        let (store, lifecycle) = {
            let mgr = self.checked()?;
            (mgr.store.clone(), mgr.handles[&id].lifecycle.clone())
        };
        let _one = lifecycle.admissions.lock().map_err(|e| e.to_string())?;
        if let Some(row) = store
            .receipt(id, client, request_id)
            .map_err(|e| e.to_string())?
        {
            if row.fingerprint != fingerprint {
                return Err("Request ID already used with different input".into());
            }
            return Ok(result(row, generation, id));
        }
        if matches!(op, "retry" | "device_retry") {
            let previous = store
                .last_prompt(id)
                .map_err(|e| e.to_string())?
                .ok_or("没有可重试的消息")?;
            let prompt = crate::commands::original_device_prompt(&previous);
            match (crate::device::target(&prompt), op) {
                (Some(_), "retry") => {
                    return Err("重试设备任务需要当前窗口重新授权，原回复已保留".into())
                }
                (Some(_), "device_retry") if prompt == text => {}
                (_, "device_retry") => return Err("设备任务已变化，请刷新会话".into()),
                _ => {}
            }
        }
        // Only a fresh prompt can wait for a terminal commit or renderer
        // probe. Return duplicates immediately and never replay a submission.
        let mgr = if client == "window" && matches!(op, "prompt" | "device_prompt") {
            self.after_window_updates()?
        } else {
            self.checked()?
        };
        let h = &mgr.handles[&id];
        if h.lifecycle.conflicted() || h.cmd_tx.is_closed() {
            return Err("Reopen the session before submitting work".into());
        }
        let enqueue = op == "enqueue";
        let busy = h.busy_for_turn();
        let child = matches!(delivery, Delivery::Child(_));
        let promote = matches!(delivery, Delivery::Queue { .. });
        let live_steer = busy && (op == "steer" || promote);
        if promote && !busy {
            return Err("当前回合已结束，请刷新队列".into());
        }
        if (op == "steer" || child || promote)
            && !crate::commands::CommandRegistry::can_steer(&text)
        {
            return Err("指令不能插入当前回合".into());
        }
        if !enqueue && !live_steer && !child && busy {
            return Err("session busy".into());
        }
        let link = match op {
            "device_prompt" | "device_retry" => {
                if *h.agent_mode.read().map_err(|e| e.to_string())? == "plan" {
                    return Err("计划模式不允许设备操作".into());
                }
                Some(h.lifecycle.devices.prepare(&text)?)
            }
            "prompt" | "retry" if matches!(delivery, Delivery::Foreground) => {
                let mode = h.agent_mode.read().map_err(|e| e.to_string())?;
                (*mode != "plan").then(|| h.lifecycle.devices.prepare_auto())
            }
            "prompt" | "enqueue" | "retry" | "undo" | "steer" => None,
            _ if promote || child => None,
            _ => return Err("Invalid request".into()),
        };
        let mut turn = [0; 16];
        getrandom::fill(&mut turn).map_err(|e| e.to_string())?;
        let receipt = Receipt {
            client_id: client.into(),
            request_id: request_id.into(),
            operation: op.into(),
            fingerprint,
            generation: generation.into(),
            turn: format!("{:032x}", u128::from_le_bytes(turn)),
            state: if enqueue {
                RequestState::Queued
            } else {
                RequestState::Accepted
            },
            input: (!enqueue && !text.is_empty()).then(|| text.clone()),
        };
        if let Delivery::Child(child_id) = delivery {
            let owner = h.child_owner;
            let _pending = h
                .cmd_tx
                .clone()
                .try_reserve_owned()
                .map_err(|e| e.to_string())?;
            drop(mgr);
            let _lease = store
                .admit_request(id, receipt.clone())
                .map_err(|e| e.to_string())?;
            let sent = agent_kernel::tools::delegate::steer_child(owner, child_id, text);
            let delivered = receipt.finish(if sent.is_ok() {
                RequestState::Dispatched
            } else {
                RequestState::Cancelled
            });
            store
                .record_control_result(id, delivered.clone())
                .map_err(|e| format!("Child steer result unknown: {e}"))?;
            sent?;
            return Ok(result(delivered, generation, id));
        }
        if live_steer {
            let permit = h
                .steer_tx
                .clone()
                .try_reserve_owned()
                .map_err(|e| e.to_string())?;
            let queue = h.queue.clone();
            let ui = h.ui.clone();
            drop(mgr);
            let _lease = if let Delivery::Queue {
                expected,
                revision,
                index,
            } = delivery
            {
                let mut items = expected.clone();
                items.remove(index);
                let lease = store
                    .reserve_request(id, &receipt)
                    .map_err(|e| e.to_string())?;
                crate::session::commit_queue(
                    &queue,
                    Some(&store),
                    id,
                    &ui,
                    husk_store::QueueEdit::Replace {
                        expected,
                        revision,
                        items,
                    },
                    Some(receipt.clone()),
                )?;
                lease
            } else {
                store
                    .admit_request(id, receipt.clone())
                    .map_err(|e| e.to_string())?
            };
            permit.send(text);
            let delivered = receipt.finish(RequestState::Dispatched);
            store
                .record_control_result(id, delivered.clone())
                .map_err(|e| format!("Steer result unknown: {e}"))?;
            return Ok(result(delivered, generation, id));
        }
        // A reserved channel slot keeps this exact actor busy through the
        // commit, without holding the manager across journal I/O.
        let permit = h
            .cmd_tx
            .clone()
            .try_reserve_owned()
            .map_err(|e| e.to_string())?;
        if enqueue {
            let queue = h.queue.clone();
            let ui = h.ui.clone();
            drop(mgr);
            crate::session::commit_queue(
                &queue,
                Some(&store),
                id,
                &ui,
                husk_store::QueueEdit::Append(text),
                Some(receipt.clone()),
            )?;
            permit.send(UiCommand::Internal(crate::command::Internal::DrainQueue));
        } else {
            // A Cancel or a permission change while fsync is pending must
            // apply to this admission. Never clear it after releasing the lock.
            h.cancel.store(false, Ordering::Release);
            if let Some(link) = &link {
                lifecycle.devices.bind(link.clone());
            }
            drop(mgr);
            let persisted = link.as_ref().map_or(Ok(()), authorize).and_then(|_| {
                store
                    .admit_request(id, receipt.clone())
                    .map_err(|e| e.to_string())
            });
            let lease = persisted.inspect_err(|_| {
                if let Some(link) = &link {
                    link.close();
                }
            })?;
            permit.send(UiCommand::Internal(crate::command::Internal::Admitted {
                caller,
                request: receipt.clone(),
                lease,
                link: link.clone(),
            }));
        }
        if link.is_some() {
            *self.device.lock().unwrap() = link;
        }
        // Any durable admission rules out retiring this session, even if
        // the user later undoes the turn. Avoid scanning its index on exit.
        if let Ok(mut fresh) = self.core.reservations.lock() {
            fresh.remove(&id);
        }
        self.core.changes.mark(id);
        Ok(result(receipt, generation, id))
    }
}
