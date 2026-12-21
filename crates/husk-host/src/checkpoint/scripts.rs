//! Capture actual UI events, including parallel calls in start order. Never
//! execute or parse a script to infer which operations ran.
use agent_ipc::UiEvent;
use agent_kernel::code_mode::SCRIPT_TOOL_NAME;
use agent_llm::types::{now_ms, ChatMessage};
use agent_store::{ScriptCall, ScriptReplay, SessionStore};
use std::sync::Arc;

#[derive(Default)]
pub(super) struct Scripts {
    running: Option<(String, ScriptReplay)>,
    children: std::collections::HashSet<u64>,
    completed: Vec<Completed>,
}

struct Completed {
    id: String,
    result: String,
    replay: Arc<ScriptReplay>,
    saved: Option<ChatMessage>,
}

impl Scripts {
    pub(super) fn observe(&mut self, event: &UiEvent) {
        match event {
            UiEvent::ToolCallStarted {
                name,
                call_id,
                args_preview,
                parent: None,
                child_id: None,
            } if matches!(
                name.as_str(),
                SCRIPT_TOOL_NAME | "batch_execute" | "delegate"
            ) =>
            {
                self.children.clear();
                self.running = Some((
                    call_id.clone(),
                    ScriptReplay {
                        tool: name.clone(),
                        source: args_preview.clone(),
                        calls: vec![],
                    },
                ));
            }
            UiEvent::ToolCallStarted {
                name,
                call_id,
                args_preview,
                parent: Some(parent),
                child_id,
            }
            | UiEvent::ToolCallQueued {
                name,
                call_id,
                args_preview,
                parent: Some(parent),
                child_id,
            } => {
                let Some((id, replay)) = &mut self.running else {
                    return;
                };
                if let Some(child) = child_id {
                    if replay.tool != "delegate" {
                        return;
                    }
                    if parent == "delegate" {
                        self.children.insert(*child);
                        return;
                    }
                    if !self.children.contains(child) {
                        return;
                    }
                }
                let belongs = id == parent
                    || replay
                        .calls
                        .iter()
                        .any(|c| c.id == *parent && c.child_id == *child_id);
                if !belongs && !(replay.tool == "delegate" && child_id.is_some()) {
                    return;
                }
                if let Some(existing) = replay
                    .calls
                    .iter_mut()
                    .rev()
                    .find(|c| c.id == *call_id && c.child_id == *child_id && c.ts.is_none())
                {
                    existing.args = args_preview.clone();
                    existing.started_at = now_ms();
                    return;
                }
                replay.calls.push(ScriptCall {
                    id: call_id.clone(),
                    parent_id: Some(parent.clone()),
                    child_id: *child_id,
                    name: name.clone(),
                    args: args_preview.clone(),
                    started_at: now_ms(),
                    ..Default::default()
                });
            }
            UiEvent::ToolCallFinished {
                call_id,
                name,
                content,
                ok,
                ui_type,
                parent: Some(parent),
                child_id,
            } => {
                let Some((_, replay)) = &mut self.running else {
                    return;
                };
                if let Some(call) = replay.calls.iter_mut().rev().find(|c| {
                    c.id == *call_id
                        && c.name == *name
                        && c.child_id == *child_id
                        && c.parent_id.as_ref() == Some(parent)
                        && c.ts.is_none()
                }) {
                    call.ts = Some(now_ms());
                    call.ok = *ok;
                    call.ui_type = ui_type.clone();
                    call.content = content.clone();
                }
            }
            UiEvent::ToolCallFinished {
                call_id,
                name,
                content,
                parent: None,
                child_id: None,
                ..
            } => {
                if !self
                    .running
                    .as_ref()
                    .is_some_and(|(id, r)| id == call_id && r.tool == *name)
                {
                    return;
                }
                let (id, replay) = self.running.take().unwrap();
                if name == SCRIPT_TOOL_NAME
                    && !(content.starts_with("Script completed\nWall time:")
                        || content.starts_with("Script failed\nWall time:"))
                {
                    return;
                }
                self.completed.push(Completed {
                    id,
                    result: content.clone(),
                    replay: Arc::new(replay),
                    saved: None,
                });
            }
            _ => {}
        }
    }

    // The checkpoint result and the engine's committed result may have
    // different timestamps. Bind each artifact to the actual persisted row.
    pub(super) fn pending(
        &mut self,
        history: &[ChatMessage],
    ) -> Vec<(ChatMessage, Arc<ScriptReplay>)> {
        let mut writes = Vec::new();
        // Never attach a retry to a prior turn with the same provider id.
        let mut rows = history
            .iter()
            .rev()
            .take_while(|m| !agent_store::counts_as_turn(m));
        for script in self.completed.iter_mut().rev() {
            let Some(row) = rows.find(|m| {
                m.tool_call_id.as_ref() == Some(&script.id)
                    && (m.content.as_ref() == Some(&script.result)
                        || script
                            .result
                            .strip_suffix("\n[output truncated]")
                            .is_some_and(|prefix| {
                                m.content.as_ref().is_some_and(|s| s.starts_with(prefix))
                            }))
            }) else {
                break;
            };
            if script.saved.as_ref() != Some(row) {
                script.saved = Some(row.clone());
                writes.push((row.clone(), script.replay.clone()));
            }
        }
        writes
    }
}

pub(super) fn save(store: &SessionStore, id: i64, writes: Vec<(ChatMessage, Arc<ScriptReplay>)>) {
    for (row, replay) in writes {
        if let Err(error) = store.save_script_replay(id, &row, &replay) {
            tracing::warn!(%error, id, "could not save tool display record");
        }
    }
}
