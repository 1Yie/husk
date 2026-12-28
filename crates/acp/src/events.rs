use super::*;
use agent_ipc::UiEvent;
use agent_kernel::{approval::ApprovalInbox, tools::registry::ToolVerdict};
use std::time::Duration;
use tokio::sync::watch;

pub struct Stream {
    cx: ConnectionTo<Client>,
    id: SessionId,
    inbox: Arc<ApprovalInbox>,
    cancel: watch::Receiver<()>,
    streamed: bool,
}
fn text(t: String) -> ContentBlock {
    ContentBlock::Text(TextContent::new(t))
}
impl Stream {
    pub fn new(
        cx: ConnectionTo<Client>,
        id: SessionId,
        inbox: Arc<ApprovalInbox>,
        cancel: watch::Receiver<()>,
    ) -> Self {
        Self {
            cx,
            id,
            inbox,
            cancel,
            streamed: false,
        }
    }
    fn update(&self, u: SessionUpdate) -> acp::Result<()> {
        self.cx
            .send_notification(SessionNotification::new(self.id.clone(), u))
    }
    pub fn finish(&self, t: String) -> acp::Result<()> {
        if !self.streamed && !t.is_empty() {
            self.update(SessionUpdate::AgentMessageChunk(ContentChunk::new(text(t))))?
        }
        Ok(())
    }
    pub fn send(&mut self, event: UiEvent) -> acp::Result<()> {
        match event {
            UiEvent::TextDelta {
                text: t,
                parent: None,
                ..
            } => {
                self.streamed = true;
                self.update(SessionUpdate::AgentMessageChunk(ContentChunk::new(text(t))))
            }
            UiEvent::ToolCallQueued {
                call_id,
                name,
                args_preview,
                ..
            } => {
                let kind = match name.as_str() {
                    "smart_read" | "list_dir" => ToolKind::Read,
                    "smart_grep" => ToolKind::Search,
                    "apply_patch" | "fuzzy_patch" => ToolKind::Edit,
                    "bash" => ToolKind::Execute,
                    _ => ToolKind::Other,
                };
                self.update(SessionUpdate::ToolCall(
                    ToolCall::new(call_id, format!("{name} {args_preview}"))
                        .kind(kind)
                        .status(ToolCallStatus::Pending),
                ))
            }
            UiEvent::ToolCallStarted { call_id, .. } => {
                self.update(SessionUpdate::ToolCallUpdate(ToolCallUpdate::new(
                    call_id,
                    ToolCallUpdateFields::new().status(ToolCallStatus::InProgress),
                )))
            }
            UiEvent::ToolCallFinished {
                call_id,
                ok,
                content,
                ..
            } => {
                self.streamed = false;
                self.update(SessionUpdate::ToolCallUpdate(ToolCallUpdate::new(
                    call_id,
                    ToolCallUpdateFields::new()
                        .status(if ok {
                            ToolCallStatus::Completed
                        } else {
                            ToolCallStatus::Failed
                        })
                        .content(vec![text(content).into()]),
                )))
            }
            UiEvent::ApprovalRequested {
                call_id,
                request_id,
                tool_name,
                diff,
                actions,
                ..
            } => {
                let inbox = self.inbox.clone();
                let cx = self.cx.clone();
                let mut cancel = self.cancel.clone();
                let request = RequestPermissionRequest::new(
                    self.id.clone(),
                    ToolCallUpdate::new(
                        call_id.unwrap_or_else(|| format!("approval-{request_id}")),
                        ToolCallUpdateFields::new()
                            .title(tool_name)
                            .content(vec![text(diff).into()]),
                    ),
                    vec![
                        PermissionOption::new(
                            "allow",
                            "Allow once",
                            PermissionOptionKind::AllowOnce,
                        ),
                        PermissionOption::new("deny", "Reject", PermissionOptionKind::RejectOnce),
                    ],
                );
                self.cx.spawn(async move {
                    let approved = actions.is_empty() && tokio::select! {
                        biased;
                        _ = cancel.changed() => false,
                        reply = tokio::time::timeout(
                            Duration::from_secs(110), cx.send_request(request).block_task()
                        ) => matches!(reply, Ok(Ok(resp))
                            if matches!(&resp.outcome, RequestPermissionOutcome::Selected(choice)
                                if choice.option_id.0.as_ref() == "allow")),
                    };
                    // Delivery waits for the engine's acknowledgement. Keep polling
                    // the turn and the ACP connection while that happens.
                    tokio::task::spawn_blocking(move || {
                        let verdict = ToolVerdict { approved, action: None };
                        let _ = inbox.deliver(request_id, verdict, None);
                    });
                    Ok(())
                })
            }
            _ => Ok(()),
        }
    }
}
