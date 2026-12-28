//! Run user turns and background wake-ups through the engine.
use super::*;

impl SessionActor {
    fn orch_ready(&mut self) -> bool {
        if self.orch.ready() {
            return true;
        }
        self.state = AgentState::Failed(crate::orch::NEED_MODELS.into());
        let _ = self
            .io
            .ui_tx
            .send(UiEvent::Error(crate::orch::NEED_MODELS.into()));
        let _ = self
            .io
            .ui_tx
            .send(UiEvent::StateChanged(self.state.clone()));
        false
    }

    /// Shared Prompt/Steer-between-turns path — extracted so `Steer` doesn't
    /// need a recursive `handle` call (async recursion requires boxing).
    pub(super) async fn run_prompt(&mut self, text: String) {
        self.sync_fast_mode();
        if !self.orch_ready() {
            return;
        }
        info!("user prompt ({} chars)", text.len());
        // The user is back: the wake-up budget starts over.
        self.wakes_in_row = 0;
        // A question that timed out in an earlier turn is spent — a fresh user
        // prompt must not keep hearing about it.
        self.ask_channel.reset_timed_out();
        let Some(turn) = self.begin_turn().await else {
            return;
        };
        let _ = self.io.ui_tx.send(UiEvent::UserPrompt(text.clone()));

        self.run_engine_turn(TurnInput::Prompt(text), turn).await;
    }

    /// A background job finished while the session sat idle: wake the model on
    /// the completion notices rather than holding them until the next prompt.
    /// Nothing happens when a running turn already drained them, or when the
    /// session was deleted meanwhile.
    pub(super) async fn run_notice_wake(&mut self) {
        if self.lifecycle.conflicted() {
            return;
        }
        self.sync_memory_preferences();
        if self.state.is_active() {
            return;
        }
        if self
            .store
            .as_ref()
            .is_some_and(|s| s.is_deleted(self.session_id))
        {
            return;
        }
        if !self.orch_ready() {
            return;
        }
        // Past the cap the notices stay on the channel — the next prompt's
        // turn drains them — so a job chain the model keeps restarting
        // cannot run on unattended. Said once, when the cap is reached.
        if self.wakes_in_row >= MAX_WAKES_IN_ROW {
            if self.wakes_in_row == MAX_WAKES_IN_ROW {
                self.wakes_in_row += 1;
                let _ = self.io.ui_tx.send(UiEvent::SystemMessage(
                    "后台任务已连续唤醒模型多次，后续结果将在你下次发言时送达".into(),
                ));
            }
            return;
        }
        // The notifier sends the notice before the wake, so whatever is queued
        // here belongs to this wake-up. Drained here rather than in the engine
        // so an empty set means "a turn already took it" and starts nothing.
        let mut notices = Vec::new();
        while let Ok(text) = self.io.notice_rx.try_recv() {
            notices.push(text);
        }
        if notices.is_empty() {
            return;
        }
        info!(notices = notices.len(), "waking on background notices");
        self.wakes_in_row += 1;
        let Some(turn) = self.begin_turn().await else {
            return;
        };
        self.run_engine_turn(TurnInput::Notices(notices), turn)
            .await;
    }

    /// Everything a turn does before the model is asked: the cancel reset, the
    /// opening state, the prompt blocks that may have changed since the last
    /// turn, and the write tracker's turn mark. Returns that mark.
    pub(super) async fn begin_turn(&mut self) -> Option<u32> {
        // Clear the cancel flag so a stale Cancel from a previous turn can't
        // abort this one before it starts.
        self.lifecycle.while_live(|| {
            if self.request.is_none() {
                self.cancel
                    .store(false, std::sync::atomic::Ordering::Relaxed);
            }
            // The background flag only has to outlive the children it stopped: with
            // none left, a later child must not start already cancelled.
            if agent_kernel::tools::delegate::active_children(self.child_owner()).is_empty() {
                self.background_cancel
                    .store(false, std::sync::atomic::Ordering::Relaxed);
            }
        })?;
        self.dirty_history = true;
        self.state = AgentState::ScanningWorkspace;
        // The session's own writes feed the same transition slot the engine
        // emits into, so a state both sides announce is one hook event.
        self.hooks.observe(&self.ctx, &self.state).await;
        let turn = self.hunks.lock().begin_turn();

        crate::tool_loading::reset(&self.ctx);
        if let Some(c) = &self.checkpoint {
            c.breakdown_observer().begin_turn(
                &self.live_context,
                self.script_tool_requested,
                self.engine.script_tool_enabled(),
            );
        }
        self.refresh_prompt();
        Some(turn)
    }

    /// Run the model and settle the turn — shared by a user prompt and a
    /// background wake-up.
    async fn run_engine_turn(&mut self, input: TurnInput, turn: u32) {
        // Hook rewrites and the refreshable catalogs can change the prompt
        // between turns. Track its complete identity solely to distinguish a
        // session sample from the kernel's independent compaction request.
        self.lifecycle
            .settling
            .store(true, std::sync::atomic::Ordering::Release);
        if matches!(&input, TurnInput::Notices(_)) {
            self.ctx
                .ext
                .get::<husk_device::control::ControlScope>()
                .expect("session control scope")
                .begin(husk_device::control::Target::Inactive);
        }
        let desktop_turn = self.desktop.turn();
        let browser_enabled = self.engine.agent_mode() != "plan"
            && self
                .ctx
                .ext
                .get::<husk_device::control::ControlScope>()
                .is_some_and(|scope| scope.check("browser_open", false).is_ok());
        let browser_task = match &input {
            TurnInput::Prompt(_) if browser_enabled => crate::browser::begin_page_task(
                self.ctx.as_ref(),
                &self.workspace_root,
                self.session_id,
            ),
            _ => None,
        };
        self.live_context.set_prompt(self.history.first());
        // A wake-up carries no user intent: it is not a task the distiller
        // can learn a correction from, so only a prompt is distilled.
        let user_turn = matches!(&input, TurnInput::Prompt(_));
        let outcome_text = match &input {
            TurnInput::Prompt(text) => text.clone(),
            // Nothing was typed: the notices are the turn's subject, so the
            // checkpoint names them.
            TurnInput::Notices(notices) => notices.first().cloned().unwrap_or_default(),
        };
        self.live_context.set_memory_task(if user_turn {
            Some(outcome_text.clone())
        } else {
            None
        });
        self.turn_started_at = Some(unix_now());
        let prior = self
            .history
            .iter()
            .filter(|m| m.notice == Some(NoticeKind::Compacted))
            .count();
        let window = self.engine.context_window() as u32;
        if let (Some(checkpoint), Some(meta)) = (&self.checkpoint, self.session_meta(&outcome_text))
        {
            checkpoint.set_cost_config(self.orch.app().cloned());
            checkpoint.begin(&self.history, &outcome_text, meta, prior, window);
        }
        if self.orch.active() {
            self.warming.cancel();
        }
        let router = self.orch.start(
            self.io.ui_tx.clone(),
            self.usage_observer.clone(),
            &self.conversation,
            self.live_context.clone(),
            self.checkpoint.clone(),
            self.store.clone().map(|store| (store, self.session_id)),
            turn,
        );
        let routed = router.is_some();
        if !routed && self.checkpoint.is_none() {
            let _ = self.io.ui_tx.send(UiEvent::Custom {
                kind: "usage.deployment".into(),
                payload: serde_json::json!({"provider": self.provider_name, "model": self.model}),
            });
        }
        self.engine.set_round_router(router);
        let result = match input {
            TurnInput::Prompt(text) => {
                self.engine
                    .run_turn(&mut self.io, &mut self.history, text)
                    .await
            }
            TurnInput::Notices(notices) => {
                self.engine
                    .run_notice_turn(&mut self.io, &mut self.history, notices)
                    .await
            }
        };
        drop(browser_task);
        self.engine.set_round_router(None);
        if self.engine.compacted_this_turn().is_some() {
            stamp_compactions(&mut self.history, prior, window);
            self.observations.clear();
        }
        if routed {
            self.orch.finish_history(&self.history);
        }
        let route = routed.then(|| self.orch.last_route()).flatten();
        let mut title_reply = None;
        self.warming.settle();
        if self
            .code_mode
            .as_ref()
            .is_some_and(|h| h.has_unresolved_view())
        {
            if let Ok(status) = self.execution_status().await {
                let _ = self.io.ui_tx.send(UiEvent::Custom {
                    kind: "code_mode.publication".into(),
                    payload: status,
                });
            }
        }
        match result {
            // `run_turn` already emitted the terminal `StateChanged` on every
            // exit path (Finished at the assistant-message boundary, Failed at
            // each early return) — re-emitting here doubles the event and the
            // frontend's turn-end notification.
            Ok(outcome) => {
                // Read observations are recomputable. Lifecycle retains actual grants,
                // undo state, unpublished changes and live background resources.
                self.state = AgentState::Finished;
                self.hooks.observe(&self.ctx, &self.state).await;
                info!(tool_calls = outcome.tool_calls_run, turn, "turn finished");
                if user_turn {
                    title_reply = Some(outcome.text);
                    let turn_files = self.turn_files(turn);
                    let reply = self.last_reply();
                    self.queue_distill(TurnRecord {
                        task: outcome_text.clone(),
                        outcome: if self.engine.agent_mode() == husk_coding::MODE_GOAL {
                            self.ctx
                                .ext
                                .get::<husk_coding::goal::GoalController>()
                                .map_or("goal_undeclared", |g| g.outcome())
                        } else {
                            "success"
                        }
                        .into(),
                        files: turn_files,
                        correction: denied_tools(&outcome.denials),
                        steered_with: steered_with(&outcome.steers),
                        reply,
                    });
                }
            }
            Err(e) => {
                self.state = AgentState::Failed(e.clone());
                self.hooks.observe(&self.ctx, &self.state).await;
                warn!("turn failed: {e}");
                // `run_turn` emits its own display line before every Err —
                // a SystemMessage for cancel, an Error for transport and
                // in-stream failures — plus the terminal `StateChanged(Failed)`.
                // Re-emitting here prints the reminder twice (the cancelled-
                // turn double-line bug).
                if user_turn {
                    let turn_files = self.turn_files(turn);
                    self.queue_distill(TurnRecord {
                        task: outcome_text.clone(),
                        outcome: "failed".into(),
                        files: turn_files,
                        correction: denied_tools(self.engine.denials_this_turn()),
                        // The engine keeps the turn's steer record across the error
                        // return — a steer followed by a cancel is exactly the
                        // evidence the model pass reads the next time it runs.
                        steered_with: steered_with(self.engine.steers_this_turn()),
                        // The turn produced no answer worth reading back.
                        reply: None,
                    });
                }
            }
        }
        drop(desktop_turn);
        if let Ok(ui) = self.ctx.ui_backend() {
            ui.clear();
        }
        // Retain only the newest frames that compaction still replays so a
        // follow-up turn does not turn turn-1 screenshots into `(image unavailable)`
        // while keeping disk usage bounded. Remaining files drop with the session.
        if let Some(files) = self
            .ctx
            .ext
            .get::<agent_tools_computer::screenshot::ScreenshotFiles>()
        {
            files.retain(agent_kernel::compaction::KEEP_TOOL_IMAGES);
        }

        // A `computer` grant covers the task it was given for. Ending it here —
        // in the shared host session — means
        // the Tauri overlay, the TUI and the CLI all see the same lifecycle,
        // and a grant can never carry into an unrelated next prompt.
        let had_grant = self
            .permissions_slot
            .write()
            .map(|mut g| g.revoke_grants("computer"))
            .unwrap_or(false);
        if had_grant {
            let _ = self.io.ui_tx.send(UiEvent::SessionToolWhitelisted {
                tool_name: "computer".into(),
                stopped: true,
            });
        }

        if let Some(checkpoint) = &self.checkpoint {
            checkpoint.drain().await;
            checkpoint.end(&self.history).await;
        }
        // Commit the engine's authoritative final history over the recovery
        // copy, replacing interrupted-tool placeholders and streamed drafts.
        let source = self.persist_turn(&outcome_text).ok().flatten();
        self.lifecycle
            .settling
            .store(false, std::sync::atomic::Ordering::Release);
        if let (Some(source), Some(reply)) = (source, title_reply) {
            self.queue_title(
                source,
                &outcome_text,
                &reply,
                route.map(|(target, _)| target),
            );
        }
        self.turn_started_at = None;
    }
}
