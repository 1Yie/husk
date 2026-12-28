//! Durable turns, conflict preservation, queue changes and session settings.
use super::*;

impl SessionActor {
    pub(super) fn session_usage(
        &self,
        old: Option<&husk_store::SessionMeta>,
    ) -> Option<husk_store::SessionUsage> {
        self.checkpoint
            .as_ref()
            .and_then(|c| c.latest_usage())
            .or_else(|| old.and_then(|m| m.usage.clone()))
    }

    /// Return a title source only after an automatically named turn is committed.
    pub(super) fn persist_turn(
        &mut self,
        last_task: &str,
    ) -> Result<Option<husk_store::TitleSource>, ()> {
        self.persist_or_preserve(last_task, &[])
    }

    pub(super) fn persist_or_preserve(
        &mut self,
        last_task: &str,
        rollback: &[ChatMessage],
    ) -> Result<Option<husk_store::TitleSource>, ()> {
        self.persist_result(last_task, rollback, self.request_state())
    }

    pub(super) fn persist_result(
        &mut self,
        last_task: &str,
        rollback: &[ChatMessage],
        result: husk_store::RequestState,
    ) -> Result<Option<husk_store::TitleSource>, ()> {
        let store = self.store.as_ref().ok_or(())?;
        let sanitized: Vec<ChatMessage> = self
            .history
            .iter()
            .map(|m| {
                if m.role == husk_llm::types::Role::Assistant {
                    let mut m = m.clone();
                    crate::checkpoint::archive_message(&mut m);
                    m
                } else {
                    m.clone()
                }
            })
            .collect();

        let meta = self.session_meta(last_task).ok_or(())?;
        let expected = self
            .checkpoint
            .as_ref()
            .map_or(self.history_revision, |c| c.revision());
        let receipt = self.request.as_ref().map(|r| r.finish(result));
        match store.commit_turn_with_request(&sanitized, meta, expected, receipt) {
            Ok((revision, source)) => {
                self.request = None;
                self.dirty_history = false;
                self.history_revision = revision;
                if let Some(checkpoint) = &self.checkpoint {
                    checkpoint.set_revision(revision);
                }
                self.emit_counts();
                Ok(source)
            }
            Err(error) => {
                // Queued work, a late steer and a background wake have no
                // foreground receipt. A failed save still leaves local history
                // that must be reviewable before the managed actor can retire.
                if self.managed_binding.is_some()
                    || self.request.is_some()
                    || husk_store::is_stale_revision(&error)
                {
                    let mut local = sanitized;
                    local.extend_from_slice(rollback);
                    self.report_conflict(local);
                }
                let _ = self
                    .io
                    .ui_tx
                    .send(UiEvent::SystemMessage(format!("保存会话失败: {error}")));
                Err(())
            }
        }
    }

    pub(super) fn report_conflict(&self, history: Vec<ChatMessage>) {
        self.lifecycle.conflict(history);
        let _ = self.io.ui_tx.send(UiEvent::Custom {
            kind: "husk:history_conflict".into(),
            payload: serde_json::json!({}),
        });
    }

    pub(super) fn session_meta(&self, last_task: &str) -> Option<husk_store::SessionMeta> {
        let store = self.store.as_ref()?;
        let id = self.session_id;
        let old = store.meta(id);
        let first = self.history.iter().find(|m| husk_store::counts_as_turn(m));
        let title = old
            .as_ref()
            .filter(|m| {
                m.renamed
                    || (first.is_some()
                        && m.runs != Some(0)
                        && !matches!(m.title.as_str(), "" | "新会话" | "new session"))
            })
            .map(|m| m.title.clone())
            .unwrap_or_else(|| {
                let raw = first
                    .and_then(|m| m.content.as_deref())
                    .unwrap_or(last_task);
                let cleaned = crate::commands::user_intent_text(raw);
                let display = if cleaned.is_empty() {
                    raw.trim()
                } else {
                    &cleaned
                };
                display.chars().take(40).collect()
            });

        let running = self.state.is_active();
        let preview = if running {
            "⟳ running…".to_string()
        } else {
            self.history
                .iter()
                .rev()
                .find(|m| m.role == husk_llm::types::Role::Assistant)
                .and_then(|m| m.content.clone())
                .map(|c| c.chars().take(60).collect())
                .unwrap_or_else(|| "(no reply)".into())
        };
        // A turn's whole life carries one stamp — its submission — so the
        // sidebar order a turn sets never shifts while it streams or when it
        // settles. Outside a turn (`/clear`, `/compact`) the write itself is
        // the activity.
        let updated_at = self.turn_started_at.unwrap_or_else(unix_now);
        // A cold actor keeps the durable reading until the first metered request.
        let usage = self.session_usage(old.as_ref());
        // The existing meta's pin flag — a turn-boundary upsert must not
        // clobber a pin the user set mid-turn.
        let pinned = old.as_ref().map(|m| m.pinned).unwrap_or(false);
        let (runs, tasks) = history_counts(&self.history);
        // Stamp the live composer settings alongside the usage — the model a
        // turn ran under is the spend's attribution, and the same fields are
        // what `spawn_actor` restores on reopen. These come from the engine's
        // live slots (updated by `apply_model_switch` mid-session), not the
        // spawn-time snapshot.
        let (model, provider) = (self.model.clone(), self.provider_name.clone());
        Some(husk_store::SessionMeta {
            id,
            title,
            preview,
            updated_at,
            pinned,
            usage,
            model: (!model.is_empty()).then_some(model),
            provider: (!provider.is_empty()).then_some(provider),
            permission_mode: Some(self.current_permission_mode()),
            execution_strategy: Some(
                crate::code_mode::ExecutionStrategy::from_script_tool(self.script_tool_requested)
                    .as_str()
                    .into(),
            ),
            agent_mode: Some(self.engine.agent_mode()),
            thinking_level: self.engine.thinking_level(),
            queued_prompts: self.queued.lock().unwrap().iter().cloned().collect(),
            runs: Some(runs),
            tasks: Some(tasks),
            ..Default::default()
        })
    }

    /// The permission mode the engine is currently dispatching under —
    /// `model_info` labels and `SessionMeta` share this canonical string.
    pub(super) fn current_permission_mode(&self) -> String {
        self.permissions_slot
            .read()
            .map(|g| g.mode().as_str().to_string())
            .unwrap_or_else(|_| "default".into())
    }

    /// Broadcast the persisted counts, including any reduction after clear or retry.
    fn emit_counts(&self) {
        let (runs, tasks) = history_counts(&self.history);
        // The turn count rides along: it is the one figure the view cannot
        // derive from live events, since a prompt echo and a steer echo look
        // the same on the wire.
        let turns = self
            .history
            .iter()
            .filter(|m| husk_store::counts_as_turn(m))
            .count();
        let _ = self.io.ui_tx.send(UiEvent::Custom {
            kind: SESSION_COUNTS.into(),
            payload: serde_json::json!({ "runs": runs, "tasks": tasks, "turns": turns,
                "revision":format!("{:016x}",self.history_revision) }),
        });
    }

    pub(super) fn change_queue(
        &self,
        change: QueueChange,
    ) -> Result<Option<husk_store::QueueLease>, ()> {
        commit_queue(
            &self.queued,
            self.store.as_deref(),
            self.session_id,
            &self.io.ui_tx,
            change,
            None,
        )
        .map_err(|error| {
            let _ = self.io.ui_tx.send(UiEvent::SystemMessage(error));
        })
    }

    /// Send parked follow-ups — each pops off the front and runs as a
    /// normal prompt (slash intercept included), one turn at a time, for
    /// as long as the session is idle. Called after any path that can end
    /// a turn; a mid-turn call is a no-op (`is_active` guard).
    ///
    /// A steer that outlived its turn — it landed while the last round was
    /// already sampling, so the engine's between-round drain never saw it —
    /// is still in the channel here and goes first: the user typed it before
    /// anything parked behind it. Left there it would sit until the next
    /// prompt's turn, which is what made 插队 look like it did nothing.
    pub(super) async fn drain_queue(&mut self) {
        while self.lifecycle.live() && !self.lifecycle.conflicted() && !self.state.is_active() {
            if self
                .store
                .as_ref()
                .is_some_and(|s| s.is_deleted(self.session_id))
            {
                break;
            }
            if let Ok(text) = self.io.steer_rx.try_recv() {
                self.handle_prompt(text).await;
                continue;
            }
            let history = self
                .checkpoint
                .as_ref()
                .map_or(self.history_revision, |c| c.revision());
            let lease = match self
                .lifecycle
                .while_live(|| self.change_queue(QueueChange::Claim { history }))
            {
                Some(Ok(Some(lease))) => lease,
                Some(Err(())) => {
                    if self.store.as_ref().is_some_and(|s| {
                        s.current_revision(self.session_id)
                            .is_ok_and(|v| v != history)
                    }) {
                        self.report_conflict(self.history.clone());
                    }
                    break;
                }
                _ => break,
            };
            if CommandRegistry::requires_confirmation(&lease.claim.text) {
                let _ = self.io.ui_tx.send(UiEvent::SystemMessage(
                    "清空和撤销不能排队，请在回合结束后重新确认".into(),
                ));
            } else {
                self.handle_prompt(lease.claim.text.clone()).await;
                if self.lifecycle.conflicted() || !self.lifecycle.live() {
                    break;
                }
                // Local commands can finish without an engine checkpoint.
                if self.dirty_history && self.persist_turn(&lease.claim.text).is_err() {
                    break;
                }
            }
            if let Some(store) = &self.store {
                if let Err(error) = store.finish_queue(lease) {
                    let _ = self
                        .io
                        .ui_tx
                        .send(UiEvent::SystemMessage(format!("队列任务确认失败：{error}")));
                    break;
                }
            }
        }
    }

    /// Persist ONLY this session's composer settings to its own meta row —
    /// called the moment a `SetModel`/`SetPermissionMode`/`SetAgentMode`/
    /// `SetThinkingLevel` lands, so a reopened session restores the choice even
    /// if no turn has run yet (the turn-boundary `persist_turn` also writes
    /// them, but that only fires after a prompt). Other meta fields are read
    /// back and preserved untouched.
    pub(super) fn persist_settings(&mut self) {
        let Some(store) = &self.store else { return };
        let id = self.session_id;
        let old = store.meta(id);
        // A settings change is not conversation activity: a config reload
        // reaches every live actor at once, and stamping them all "now" would
        // reshuffle the sidebar by whichever actor wrote last.
        let now = old.as_ref().map(|m| m.updated_at).unwrap_or_else(unix_now);
        let (model, provider) = (self.model.clone(), self.provider_name.clone());
        let result = store.update_settings(husk_store::SessionMeta {
            id,
            title: old
                .as_ref()
                .map(|m| m.title.clone())
                .unwrap_or_else(|| "新会话".into()),
            preview: old.as_ref().map(|m| m.preview.clone()).unwrap_or_default(),
            updated_at: now,
            pinned: old.as_ref().map(|m| m.pinned).unwrap_or(false),
            // Same rule as a turn-boundary write: the actor's own reading wins
            // once a turn has produced one — a model switch trims its cache
            // half — while a resumed actor that has not run yet keeps the
            // stored value.
            usage: self.session_usage(old.as_ref()),
            model: (!model.is_empty()).then_some(model),
            provider: (!provider.is_empty()).then_some(provider),
            permission_mode: Some(self.current_permission_mode()),
            execution_strategy: Some(
                crate::code_mode::ExecutionStrategy::from_script_tool(self.script_tool_requested)
                    .as_str()
                    .into(),
            ),
            agent_mode: Some(self.engine.agent_mode()),
            thinking_level: self.engine.thinking_level(),
            queued_prompts: self.queued.lock().unwrap().iter().cloned().collect(),
            runs: old.as_ref().and_then(|m| m.runs),
            tasks: old.as_ref().and_then(|m| m.tasks),
            ..Default::default()
        });
        if let Err(error) = result {
            use std::time::Duration;
            let delay = match self.settings_retry {
                Some(previous) => (previous.delay * 2).min(Duration::from_secs(15)),
                None => {
                    let _ = self.io.ui_tx.send(UiEvent::SystemMessage(format!(
                        "保存会话设置失败，将自动重试：{error}"
                    )));
                    Duration::from_secs(1)
                }
            };
            self.settings_retry = Some(SettingsRetry {
                at: tokio::time::Instant::now() + delay,
                delay,
            });
        } else if self.settings_retry.take().is_some() {
            let _ = self
                .io
                .ui_tx
                .send(UiEvent::SystemMessage("会话设置已保存".into()));
        }
    }
}
