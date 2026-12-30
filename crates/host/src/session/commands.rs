//! Handle slash commands, plugin invocations and incoming actor commands.
use super::*;

impl SessionActor {
    /// Execute a `ControlOp` from a slash command — session state changes
    /// with no LLM round-trip.
    async fn run_control(&mut self, op: ControlOp) {
        match op {
            ControlOp::ClearHistory => {
                if self.store.is_none() {
                    let _ = self.io.ui_tx.send(UiEvent::SystemMessage(
                        "会话存储不可用，无法清空历史".into(),
                    ));
                    return;
                }
                let tail = self.history.split_off(self.history.len().min(1));
                let old = self.store.as_ref().and_then(|s| s.meta(self.session_id));
                let usage = self.session_usage(old.as_ref());
                if let Some(checkpoint) = &self.checkpoint {
                    let cost = match &usage {
                        Some(reading) => reading.session_cost,
                        None if old.as_ref().and_then(|m| m.runs).unwrap_or_default() == 0 => {
                            Some(Default::default())
                        }
                        None => None,
                    };
                    checkpoint.reset_usage(Some(husk_store::SessionUsage {
                        session_cost: cost,
                        context_window: self.engine.context_window() as u32,
                        ..Default::default()
                    }));
                }
                if self.persist_or_preserve("已清空历史", &tail).is_err() {
                    self.history.extend(tail);
                    if let Some(checkpoint) = &self.checkpoint {
                        checkpoint.reset_usage(usage);
                    }
                    return;
                }
                self.forget_after(1);
                self.warming.cancel();
                let _ = self.io.ui_tx.send(UiEvent::Custom {
                    kind: "husk:history_cleared".into(),
                    payload: serde_json::json!({}),
                });
                let _ = self
                    .io
                    .ui_tx
                    .send(UiEvent::SystemMessage("会话历史已清空".into()));
            }
            ControlOp::Compact => {
                if self.request.is_none() {
                    self.cancel
                        .store(false, std::sync::atomic::Ordering::Release);
                }
                if let Some(checkpoint) = &self.checkpoint {
                    let old = self.store.as_ref().and_then(|s| s.meta(self.session_id));
                    checkpoint.set_cost_config(self.orch.app().cloned());
                    checkpoint.reset_usage(self.session_usage(old.as_ref()));
                }
                let _ = self
                    .io
                    .ui_tx
                    .send(UiEvent::StateChanged(AgentState::Compacting));
                // The new boundary invalidates the warmed request prefix.
                self.warming.cancel();
                let result = self
                    .engine
                    .compact_now(&mut self.io, &mut self.history)
                    .await;
                if let Some(checkpoint) = &self.checkpoint {
                    checkpoint.drain().await;
                }
                // Once the kernel applies a boundary a later stop during I/O cannot
                // turn that committed summary into a cancelled request.
                use husk_store::RequestState;
                self.state = AgentState::Idle;
                let receipt = match result {
                    Ok(agent_kernel::engine::CompactOutcome::Compacted(_)) => {
                        self.observations.clear();
                        RequestState::Completed
                    }
                    Ok(agent_kernel::engine::CompactOutcome::Cancelled) => RequestState::Cancelled,
                    Ok(agent_kernel::engine::CompactOutcome::NothingToDo) => {
                        // Not a failure: the history already fits the
                        // verbatim suffix budget. Report it neutrally so a
                        // second `/compact` doesn't read as an error.
                        let line = "当前上下文已足够小，无需压缩".to_string();
                        let _ = self.io.ui_tx.send(UiEvent::SystemMessage(line.clone()));
                        self.history.push(ChatMessage::notice(line));
                        RequestState::Completed
                    }
                    Err(e) => {
                        let line = format!("上下文压缩失败: {e}");
                        let _ = self.io.ui_tx.send(UiEvent::SystemMessage(line.clone()));
                        self.history.push(ChatMessage::notice(line));
                        RequestState::Failed
                    }
                };
                // Commit once, including any billed attempts, before settling the control.
                // Replaying the previous turn's terminal state would notify twice.
                let _ = self.persist_result("/compact", &[], receipt);
                let _ = self.io.ui_tx.send(UiEvent::StateChanged(AgentState::Idle));
            }
            ControlOp::UndoLastTurn => self.undo_last_turn().await,
            ControlOp::SetModel { provider, model } => {
                if let Err(reason) = self.switch_model(&provider, &model, true) {
                    let _ = self
                        .io
                        .ui_tx
                        .send(UiEvent::SystemMessage(format!("切换模型失败：{reason}")));
                    return;
                }
                info!(%provider, %model, "slash hot-swap");
                self.persist_settings();
                let _ = self.io.ui_tx.send(UiEvent::Custom {
                    kind: "husk:model_changed".into(),
                    payload: serde_json::json!({ "provider": provider, "model": model }),
                });
                let line = format!("已切换模型至: {model} ({provider}) — 下一轮生效");
                let _ = self.io.ui_tx.send(UiEvent::SystemMessage(line.clone()));
                self.history.push(ChatMessage::notice(line));
            }
        }
    }

    /// `/x` → plugin `tool:<name>` — dispatch through the live plugin
    /// router. The slash remainder is typed text, not JSON: a bare word
    /// becomes `{"text": args}` (the common one-arg-tool convention), a
    /// JSON object is used verbatim, and empty means `{}`.
    async fn run_plugin_command(&mut self, tool: &str, name: &str, args: &str) {
        if crate::mode::AgentMode::from_str(&self.engine.agent_mode())
            == crate::mode::AgentMode::Plan
        {
            let line = format!("`/{name}` 已拒绝：计划模式下禁用插件命令");
            let _ = self.io.ui_tx.send(UiEvent::SystemMessage(line.clone()));
            self.history.push(ChatMessage::notice(line));
            return;
        }
        use agent_kernel::permissions::{CallRisk, Decision};
        let permission = || {
            self.permissions_slot
                .read()
                .ok()
                .map(|gate| gate.decide(tool, None, false, CallRisk::Unknown, name))
        };
        let denied = match permission() {
            Some(Decision::Allow) => None,
            Some(Decision::Deny { reason }) => Some(reason),
            Some(Decision::Ask { .. })
                if self.managed_binding.is_some() && self.request.is_some() =>
            {
                let accepted = self
                    .lifecycle
                    .plugin_approval
                    .request(
                        &self.io.ui_tx,
                        tool,
                        format!("/{name} {}", self.live_context.scrub(args)),
                        self.plugin_approval_timeout,
                        || {
                            self.lifecycle.live()
                                && !self.cancel.load(std::sync::atomic::Ordering::Acquire)
                                && matches!(
                                    permission(),
                                    Some(Decision::Allow | Decision::Ask { .. })
                                )
                        },
                    )
                    .await;
                let _ = self
                    .io
                    .ui_tx
                    .send(UiEvent::StateChanged(self.state.clone()));
                if accepted
                    && self.lifecycle.live()
                    && matches!(permission(), Some(Decision::Allow | Decision::Ask { .. }))
                    && !self.cancel.load(std::sync::atomic::Ordering::Acquire)
                {
                    None
                } else {
                    Some("未获本次批准".into())
                }
            }
            Some(Decision::Ask { .. }) if self.managed_binding.is_none() => None,
            _ => Some("插件命令需要确认".into()),
        };
        if let Some(reason) = denied {
            let line = format!("`/{name}` 已拒绝：{reason}");
            let _ = self.io.ui_tx.send(UiEvent::SystemMessage(line.clone()));
            self.history.push(ChatMessage::notice(line));
            return;
        }
        let trimmed = args.trim();
        let parsed: serde_json::Value = if trimmed.is_empty() {
            serde_json::json!({})
        } else {
            serde_json::from_str(trimmed).unwrap_or_else(|_| serde_json::json!({ "text": trimmed }))
        };
        let result = if let Some(binding) = &self.managed_binding {
            if self.request.is_none() {
                Err("插件命令必须由已受理的用户请求触发".into())
            } else {
                binding.slash(tool, parsed).await
            }
        } else if let Some(mgr) = self
            .plugins
            .as_ref()
            .and_then(|h| h.read().ok().and_then(|g| g.clone()))
        {
            mgr.dispatch_tool_call(tool, parsed).await
        } else {
            Err("plugin router unavailable — no plugins loaded".into())
        };
        let line = match result {
            // Frame the result — a bare SystemMessage that echoes the args
            // reads as "nothing happened" (e.g. a slugifier whose output
            // equals its input). `/{name}` attributes it to the command.
            // An empty result still gets labelled — `→ ` alone looks like a
            // render bug instead of "the tool returned nothing".
            Ok(out) if out.trim().is_empty() => format!("`/{name}` → (空输出)"),
            Ok(out) => format!("`/{name}` → {out}"),
            Err(e) => format!("`/{name}` plugin call failed: {e}"),
        };
        let _ = self.io.ui_tx.send(UiEvent::SystemMessage(line.clone()));
        self.history.push(ChatMessage::notice(line));
    }

    pub(super) async fn handle_prompt(&mut self, text: String) {
        self.submit_prompt(text, false).await;
    }

    /// History contains an expanded snapshot. Re-run input checks and hooks
    /// but never reinterpret an attachment or plugin reply as a new command.
    async fn submit_prompt(&mut self, text: String, replay: bool) {
        if self.lifecycle.conflicted() {
            return;
        }
        // Polling can refresh an ACP transcript without replacing the live
        // desktop actor. Never run tools against the actor's older history.
        let expected = self
            .checkpoint
            .as_ref()
            .map_or(self.history_revision, |checkpoint| checkpoint.revision());
        if self
            .store
            .as_ref()
            .and_then(|store| crate::external::editor_history_revision(store, self.session_id))
            .is_some_and(|revision| revision != expected)
        {
            self.report_conflict(self.history.clone());
            return;
        }
        self.sync_memory_preferences();
        if !self.lifecycle.live() {
            return;
        }
        self.dirty_history = true;
        self.sync_fast_mode();
        if self
            .store
            .as_ref()
            .is_some_and(|s| s.is_deleted(self.session_id))
        {
            return;
        }
        if text.split_whitespace().next() == Some("/browser")
            && (self.engine.agent_mode() == "plan" || self.session_id <= 0)
        {
            let message = "请在支持网页操作的非计划模式对话中使用 /browser。".to_string();
            let _ = self.io.ui_tx.send(UiEvent::SystemMessage(message.clone()));
            self.history.push(ChatMessage::notice(message));
            return;
        }
        if replay {
            let original = crate::commands::original_device_prompt(&text);
            let target = crate::control::requested(&original);
            return self.run_checked_input(text, target).await;
        }
        let target = crate::control::requested(&text);
        // `/x` slash commands intercept before the ReAct loop — zero
        // tokens. Unknown `/x` falls through as a prompt.
        let workspace_root = self.workspace_root.clone();
        // Snapshot the enabled plugins' declared commands — the live handle
        // is shared, so a mid-session `reload_plugins` reaches `/x` dispatch.
        let plugin_commands = if let Some(binding) = &self.managed_binding {
            if let Some(id) = binding.missing_plugin(&text) {
                let message = format!("插件 {id} 不可用，请检查连接和授权。");
                let _ = self.io.ui_tx.send(UiEvent::SystemMessage(message.clone()));
                self.history.push(ChatMessage::notice(message));
                return;
            }
            binding.commands()
        } else {
            self.plugins
                .as_ref()
                .and_then(|h| h.read().ok().and_then(|g| g.clone()))
                .map(|m| m.commands())
                .unwrap_or_default()
        };

        let cmd_result = {
            let linked = self.linked_roots.snapshot();
            let current_permission_mode = self.current_permission_mode();
            let mut ctx = CommandCtx {
                history: &mut self.history,
                permission_mode: &current_permission_mode,
                workspace_root: &workspace_root,
                linked_roots: &linked,
                memory: self.memory.as_deref(),
                plugin_commands: &plugin_commands,
                ui_tx: &self.io.ui_tx,
            };
            match text
                .split_whitespace()
                .next()
                .filter(|_| crate::profile::headless())
            {
                Some("/browser") if self.lifecycle.devices.get("browser_open").is_some() => {
                    Some(CommandResult::FeedToAgent(text.clone()))
                }
                Some("/computer" | "/电脑控制")
                    if self.lifecycle.devices.get("computer").is_some() =>
                {
                    Some(CommandResult::FeedToAgent(text.clone()))
                }
                Some("/browser" | "/computer" | "/电脑控制") => Some(CommandResult::Reply(
                    "设备连接不可用。请在当前桌面窗口中单独发送设备指令。".into(),
                )),
                _ => CommandRegistry::try_run(&text, &mut ctx).await,
            }
        }; // ctx dropped here — the history/ui_tx borrows end
        let input = match cmd_result {
            Some(CommandResult::Reply(r)) => {
                let _ = self.io.ui_tx.send(UiEvent::SystemMessage(r.clone()));
                self.history.push(ChatMessage::notice(r));
                return;
            }
            Some(CommandResult::Control(op)) => {
                return self.run_control(op).await;
            }
            Some(CommandResult::PluginTool { tool, name, args }) => {
                return self.run_plugin_command(&tool, &name, &args).await;
            }
            Some(CommandResult::FeedToAgent(expanded)) => expanded,
            None => text,
        };
        self.run_checked_input(input, target).await;
    }

    async fn run_checked_input(&mut self, input: String, target: husk_device::control::Target) {
        match self.hooks.run_on_user_input(&input).await {
            agent_kernel::hooks::HookAction::BlockTurn(reason) => {
                let _ = self.io.ui_tx.send(UiEvent::SystemMessage(reason.clone()));
                self.history.push(ChatMessage::notice(reason));
                return;
            }
            agent_kernel::hooks::HookAction::InjectSystemNote(note) => {
                self.live_context
                    .plugin_data
                    .write()
                    .unwrap()
                    .push_str(&note);
            }
            agent_kernel::hooks::HookAction::MutateMessages(msgs) => {
                self.history = msgs;
                self.forget_after(self.history.len());
            }
            agent_kernel::hooks::HookAction::Continue => {}
        }
        self.ctx
            .ext
            .get::<husk_device::control::ControlScope>()
            .expect("session control scope")
            .begin(target);
        if let Some(binding) = &self.managed_binding {
            let data = binding.context().await;
            self.live_context
                .plugin_data
                .write()
                .unwrap()
                .push_str(&data);
        }
        self.run_prompt(input).await;
        self.live_context.plugin_data.write().unwrap().clear();
    }

    /// Consume a `UiCommand`. `Prompt` runs a turn to completion; `Steer`
    /// lands mid-turn via the engine's drain; the rest are no-ops until their
    /// owning stages land.
    pub async fn handle(&mut self, cmd: UiCommand) {
        if let Some(checkpoint) = &self.checkpoint {
            checkpoint.start();
        }
        let local_edit = matches!(
            cmd,
            UiCommand::Retry | UiCommand::UndoLastTurn | UiCommand::Cancel
        );
        self.handle_command(cmd).await;
        if local_edit
            && self.managed_binding.is_some()
            && self.dirty_history
            && !self.lifecycle.conflicted()
        {
            let _ = self.persist_turn("");
        }
        if let Some(checkpoint) = &self.checkpoint {
            checkpoint.drain().await;
        }
    }

    pub(super) fn request_state(&self) -> husk_store::RequestState {
        use husk_store::RequestState;
        if self.cancel.load(std::sync::atomic::Ordering::Acquire) {
            RequestState::Cancelled
        } else if self.lifecycle.conflicted() || matches!(self.state, AgentState::Failed(_)) {
            RequestState::Failed
        } else {
            RequestState::Completed
        }
    }

    async fn retry_last_prompt(&mut self) {
        // Replay the exact snapshot, including across session restores.
        if self.state.is_active() {
            return;
        }
        let idx = self.history.iter().rposition(|m| {
            // Same rule the store counts turns by: a hidden recall row
            // and a mid-turn steer are the turn's furniture, not its
            // opening prompt, so neither can be the rewind target.
            husk_store::counts_as_turn(m)
        });
        if let Some(idx) = idx {
            let text = self.history[idx].content.clone().unwrap_or_default();

            if text.is_empty() {
                return;
            }
            info!(history_idx = idx, "retry — rewinding to last user prompt");
            // The prompt's recall row goes with it — the resend
            // recalls afresh, and two rows would both reach the model.
            let idx = if idx > 0 && is_memory_context(&self.history[idx - 1]) {
                idx - 1
            } else {
                idx
            };
            self.history.truncate(idx);
            self.forget_after(idx);
            self.warming.cancel();
            let _ = self.io.ui_tx.send(UiEvent::TurnRetry);
            self.submit_prompt(text, true).await;
        }
    }

    async fn handle_command(&mut self, cmd: UiCommand) {
        if self.lifecycle.conflicted()
            && matches!(
                &cmd,
                UiCommand::Internal(crate::command::Internal::DevicePrompt { .. })
            )
        {
            self.lifecycle.devices.revoke();
        }
        if self.lifecycle.conflicted()
            && matches!(
                cmd,
                UiCommand::Retry
                    | UiCommand::UndoLastTurn
                    | UiCommand::Steer { .. }
                    | UiCommand::Internal(crate::command::Internal::DevicePrompt { .. })
                    | UiCommand::Prompt { .. }
            )
        {
            let _ = self.io.ui_tx.send(UiEvent::SystemMessage(
                "历史已变更，请保留本地副本或重新加载会话".into(),
            ));
            return;
        }
        if matches!(
            cmd,
            UiCommand::Cancel | UiCommand::Retry | UiCommand::UndoLastTurn
        ) {
            self.dirty_history = true;
        }
        match cmd {
            // Only run() can acknowledge readiness between commands.
            UiCommand::Internal(crate::command::Internal::SettingsApplied(_)) => {}
            UiCommand::Internal(crate::command::Internal::Freeze(reply)) => {
                let _ = reply.send(Err("actor not at a checkpoint".into()));
            }
            UiCommand::Internal(crate::command::Internal::HostExecution(request)) => {
                let result = self
                    .handle_execution_request(&request)
                    .await
                    .map_err(|e| e.to_string());
                request.complete(result);
            }
            UiCommand::Internal(crate::command::Internal::Admitted {
                request,
                link,
                caller,
                lease,
            }) => {
                let owner = self.managed_binding.as_ref().map(|b| b.enter(caller));
                let text = request.input.clone().unwrap_or_default();
                let operation = request.operation.clone();
                self.request = Some(request);
                // A completed local command must not inherit an earlier turn's failure.
                if matches!(self.state, AgentState::Failed(_)) {
                    self.state = AgentState::Idle;
                }
                // Losing optional native capabilities must never discard an
                // ordinary chat prompt or make a plan-mode turn executable.
                let allowed = link.as_ref().is_none_or(|device| {
                    if self.engine.agent_mode() == "plan" {
                        device.close();
                    }
                    device.explicit_target().is_none() || device.poll(None).is_ok()
                });
                // An intervening queue claim or a revoked lease must never rewind
                // another prompt after admission. Recheck on the actor itself.
                let retry_matches = if matches!(operation.as_str(), "retry" | "device_retry") {
                    self.history
                        .iter()
                        .rfind(|m| husk_store::counts_as_turn(m))
                        .and_then(|m| m.content.as_deref())
                        .map(crate::commands::original_device_prompt)
                        .is_some_and(|last| match crate::device::target(&last) {
                            Some(browser) => {
                                last == text
                                    && link
                                        .as_ref()
                                        .is_some_and(|l| l.explicit_target() == Some(browser))
                            }
                            None => link.as_ref().is_none_or(|l| l.explicit_target().is_none()),
                        })
                } else {
                    true
                };
                let cancelled = !allowed
                    || !retry_matches
                    || self.cancel.load(std::sync::atomic::Ordering::Acquire);
                if !cancelled && !self.lifecycle.conflicted() {
                    if let Some(link) = &link {
                        link.start();
                    }
                    match operation.as_str() {
                        "retry" | "device_retry" => {
                            self.dirty_history = true;
                            self.retry_last_prompt().await;
                        }
                        "undo" => {
                            self.dirty_history = true;
                            self.undo_last_turn().await;
                        }
                        _ => self.handle_prompt(text.clone()).await,
                    }
                    // A command, hook veto or early error can produce history
                    // without ever starting an engine turn. Publish it with the
                    // receipt before clearing busy or draining a queued prompt.
                    if self.dirty_history && self.request.is_some() && !self.lifecycle.conflicted()
                    {
                        let _ = self.persist_turn(&text);
                    }
                }
                if let Some(link) = link {
                    self.lifecycle.devices.revoke();
                    link.close();
                }
                drop(owner);
                // Never replace a failed history commit with a standalone
                // terminal receipt. Keep the original input for review even
                // when there is room left for a small metadata-only write.
                let pending = self.request.take().filter(|_| cancelled);
                if let (Some(store), Some(request)) = (&self.store, pending) {
                    if let Err(error) = store.record_control_result(
                        self.session_id,
                        request.finish(husk_store::RequestState::Cancelled),
                    ) {
                        self.report_conflict(self.history.clone());
                        let _ = self
                            .io
                            .ui_tx
                            .send(UiEvent::SystemMessage(format!("保存请求结果失败: {error}")));
                    }
                }
                drop(lease);
                if !self.lifecycle.conflicted() {
                    self.drain_queue().await;
                }
            }
            UiCommand::Internal(crate::command::Internal::DevicePrompt { text, link }) => {
                if link.poll(None).is_ok() && self.engine.agent_mode() != "plan" {
                    link.start();
                    self.handle_prompt(text).await;
                    self.lifecycle.devices.revoke();
                    self.drain_queue().await;
                }
                link.close();
            }
            UiCommand::Prompt { text } => {
                self.handle_prompt(text).await;
                self.drain_queue().await;
            }
            // Routed around this pump by the IPC layer, the same as `Steer`. Queued
            // here it would wait behind the turn it is meant to interrupt, so it is
            // never handled on this path.
            UiCommand::StopChild { .. }
            | UiCommand::StopChildren
            | UiCommand::PromoteQueued { .. }
            | UiCommand::SteerChild { .. }
            | UiCommand::ChildDecision { .. } => {}
            UiCommand::Retry => {
                self.retry_last_prompt().await;
                self.drain_queue().await;
            }
            UiCommand::Steer { text } => {
                info!(len = text.len(), "steer command");
                if !CommandRegistry::can_steer(&text) {
                    let _ = self
                        .io
                        .ui_tx
                        .send(UiEvent::SystemMessage("指令不能插入当前回合".into()));
                    return;
                }
                if self.state.is_active() {
                    // Mid-turn: forward into the engine's steer channel —
                    // drain_steering picks it up between tool calls.
                    let _ = self.steer_tx.try_send(text);
                } else {
                    // Between turns a Steer is a fresh Prompt.
                    self.handle_prompt(text).await;
                    self.drain_queue().await;
                }
            }
            UiCommand::SetQueuedAt {
                expected,
                items,
                revision,
            } => {
                let _ = self.change_queue(QueueChange::Replace {
                    expected,
                    items,
                    revision: Some(revision),
                });
            }
            UiCommand::SetQueued { expected, items } => {
                let _ = self.change_queue(QueueChange::Replace {
                    expected,
                    items,
                    revision: None,
                });
            }
            UiCommand::SetCompactAt { fraction } => {
                // Workspace-wide default change from the settings page —
                // applied to the live engine so the new trigger takes effect
                // on the next round instead of waiting for a respawn.
                info!(fraction, "compaction ratio change requested");
                self.engine.set_compact_at(fraction);
            }
            UiCommand::SetTimeouts {
                approval_secs,
                question_secs,
            } => {
                // Same live-apply rule as the compaction ratio: a running
                // session must not keep the bounds it was born with.
                info!(approval_secs, question_secs, "timeout change requested");
                self.plugin_approval_timeout = std::time::Duration::from_secs(approval_secs);
                self.engine
                    .set_approval_timeout(self.plugin_approval_timeout);
                self.ask_channel
                    .set_timeout(std::time::Duration::from_secs(question_secs));
            }
            UiCommand::Enqueue { text } => {
                if self.change_queue(QueueChange::Append(text)).is_ok() {
                    self.drain_queue().await;
                }
            }
            UiCommand::Internal(crate::command::Internal::DrainQueue) => {
                // The deque already changed via the shared endpoint — this
                // only schedules the drain for when the pump is free.
                self.drain_queue().await;
            }
            UiCommand::SetModel { provider, model } => {
                info!(%provider, %model, "hot-swap requested");
                let result = self.switch_model(&provider, &model, true);
                if result.is_ok() {
                    self.persist_settings();
                }
                let _ = self.io.ui_tx.send(UiEvent::Custom {
                    kind: "husk:model_changed".into(),
                    payload: serde_json::json!({ "provider": self.provider_name, "model": self.model, "error": result.err() }),
                });
            }
            UiCommand::Internal(crate::command::Internal::SetFastMode) => {
                // Manager already durably accepted this shared preference. Read
                // the latest value so rapid queued toggles cannot resurrect an old one.
                self.sync_fast_mode();
            }
            UiCommand::ReloadModel => {
                // A config write re-reads `config.toml` into every live actor,
                // so an edited model takes effect on the next turn instead of
                // on the next launch. The session reloads ITS OWN pair —
                // carrying the manager's mirror once re-pointed every actor
                // at the active session's model. Silent: no history notice.
                let (provider, model) = (self.provider_name.clone(), self.model.clone());
                // Stored placeholder model ids resolve against current
                // configuration before the provider reloads.
                let (provider, model) =
                    if model.is_empty() || model == crate::session_manager::UNCONFIGURED_MODEL {
                        match husk_llm::AppConfig::load(
                            crate::profile::model_dir(&self.paths.config_dir),
                            None,
                        ) {
                            Ok(cfg) => match crate::session_manager::model_for(&cfg, &provider) {
                                Some(resolved)
                                    if resolved != crate::session_manager::UNCONFIGURED_MODEL =>
                                {
                                    (provider, resolved)
                                }
                                _ => (provider, model),
                            },
                            Err(_) => (provider, model),
                        }
                    } else {
                        (provider, model)
                    };
                info!(%provider, %model, "model config reload");
                self.apply_model_switch(&provider, &model);
                self.persist_settings();
            }
            UiCommand::SetSubagentModel { provider, model } => {
                let pair = (!provider.is_empty() && !model.is_empty()).then_some((provider, model));
                self.set_subagent_model(pair);
            }
            UiCommand::SetSubagentThinking { level } => {
                self.set_subagent_thinking(Some(level));
            }
            UiCommand::SetThinkingLevel { level } => {
                info!(%level, "thinking level change requested");
                self.engine.set_model_thinking_level(if level.is_empty() {
                    None
                } else {
                    Some(level.clone())
                });
                // Update the inherited tier without rebuilding providers or
                // changing the route snapshot of children already running.
                self.child_base.thinking_level = self.engine.thinking_level();
                if self
                    .subagent_thinking
                    .as_deref()
                    .is_none_or(|s| s.trim().is_empty())
                {
                    self.child_route
                        .write()
                        .expect("child route lock poisoned")
                        .thinking_level = self.child_base.thinking_level.clone();
                }
                self.persist_settings();
            }
            UiCommand::Internal(crate::command::Internal::PersistPermissionMode) => {
                self.persist_settings()
            }
            UiCommand::SetPermissionMode { mode } => {
                let Ok(parsed) = crate::prefs::parse_permission_mode(&mode) else {
                    let _ = self
                        .io
                        .ui_tx
                        .send(UiEvent::Error("不支持的权限模式".into()));
                    return;
                };
                let slot = self.engine.permissions_writer();
                if let Ok(mut gate) = slot.write() {
                    if gate.mode() != parsed && gate.revoke_grants("computer") {
                        let _ = self.io.ui_tx.send(UiEvent::SessionToolWhitelisted {
                            tool_name: "computer".into(),
                            stopped: true,
                        });
                    }
                    gate.set_mode(parsed);
                }
                self.persist_settings();
            }
            UiCommand::SetAgentMode { mode } => {
                let new = crate::mode::AgentMode::from_str(&mode);
                if crate::office::is_office_root(&self.workspace_root)
                    && new != crate::mode::AgentMode::Office
                {
                    let _ = self
                        .io
                        .ui_tx
                        .send(UiEvent::Error("工作模式不支持切换代理模式".into()));
                    return;
                }
                if new.as_str() != self.engine.agent_mode()
                    && self
                        .code_mode
                        .as_ref()
                        .is_some_and(|h| h.has_unresolved_view())
                {
                    let _ = self.io.ui_tx.send(UiEvent::Error(
                        "请先处理待发布的工作区变更，再切换模式。".into(),
                    ));
                    return;
                }
                self.engine.set_agent_mode(new.as_str());
                self.refresh_script_tool();
                self.persist_settings();
                if let Ok(payload) = self.execution_status().await {
                    let _ = self.io.ui_tx.send(UiEvent::Custom {
                        kind: "execution_strategy.changed".into(),
                        payload,
                    });
                }
            }
            UiCommand::Cancel => {
                // P0-C4: set the shared flag the engine polls between chunks
                // and before each tool dispatch. This pump path covers the
                // between-turns case; mid-turn cancels arrive via
                // `cancel_writer()`, which isn't queued behind `run_turn`.
                self.cancel
                    .store(true, std::sync::atomic::Ordering::Relaxed);
                // Background children run on the session's own flag, not this
                // one, so the same action has to end them here.
                self.background_cancel
                    .store(true, std::sync::atomic::Ordering::Relaxed);
                let stopped = agent_kernel::tools::delegate::abort_children(self.child_owner());
                if stopped > 0 {
                    let _ = self.io.ui_tx.send(UiEvent::SystemMessage(format!(
                        "已停止 {stopped} 个后台子代理"
                    )));
                }
                // Wake a parked ask_question too — its exec polls the flag,
                // but dropping the oneshot fails it fast either way.
                self.ask_channel.clear();
                self.state = AgentState::Finished;
                self.hooks.observe(&self.ctx, &self.state).await;
                let _ = self
                    .io
                    .ui_tx
                    .send(UiEvent::SystemMessage("已被用户中断".into()));
                self.history.push(ChatMessage::notice("已被用户中断"));
            }
            UiCommand::AnswerQuestion { request_id, answer } => {
                // Fallback path — commands.rs normally resolves the channel
                // directly; this arm covers test-driven actors.
                self.ask_channel.answer(request_id, answer);
            }
            // These must go through approvals() mid-turn. The serial pump
            // can only see a command after the request is no longer live.
            UiCommand::ToolDecision { .. } | UiCommand::ApproveSessionTool { .. } => {
                let _ = self.io.ui_tx.send(UiEvent::Error("审批请求已失效".into()));
            }
            UiCommand::RevokeSessionTool { tool_name } => {
                // Revocation applies to future calls. Cancellation is handled separately.
                if let Ok(mut gate) = self.permissions_slot.write() {
                    gate.revoke_grants(&tool_name);
                }
                let _ = self.io.ui_tx.send(UiEvent::SessionToolWhitelisted {
                    tool_name,
                    stopped: true,
                });
            }
            UiCommand::UndoLastTurn => {
                self.undo_last_turn().await;
            }
            UiCommand::SetMemory { enabled, distill } => {
                if self.managed_memory {
                    self.sync_memory_preferences();
                } else {
                    self.apply_memory(enabled, distill);
                }
            }
        }
    }
}
