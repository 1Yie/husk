//! Captured construction inputs keep provider setup, Git and history reads off the control lock.
use super::*;

pub(super) struct Assembly {
    // Register before spawning. A closing or already retired actor may no
    // longer be in the handle map while it is still finishing writes.
    pub(super) runtime_lifetime: Option<Arc<()>>,
    pub(super) managed_plugins: Option<Arc<super::Connectors>>,
    pub(super) code_mode_runtime: Option<crate::code_mode::HostCodeModeConfig>,
    pub(super) paths: AppPaths,
    pub(super) store: Arc<SessionStore>,
    pub(super) provider_cfg: AppConfig,
    pub(super) event_tx: tokio::sync::mpsc::Sender<SessionEvent>,
    pub(super) plugins: Option<Arc<WorkspacePlugins>>,
    pub(super) provider_name: String,
    pub(super) model_name: String,
    pub(super) active_thinking_level: Option<String>,
    pub(super) permission_mode: String,
    pub(super) agent_mode: String,
    pub(super) compact_at: f32,
    pub(super) approval_timeout_secs: u64,
    pub(super) question_timeout_secs: u64,
    pub(super) memory_enabled: bool,
    pub(super) memory_distill: bool,
    pub(super) workspace_root: std::path::PathBuf,
}

impl Assembly {
    pub(super) fn capture(mgr: &SessionManager) -> Self {
        Self {
            code_mode_runtime: mgr.code_mode_runtime.clone(),
            paths: mgr.paths.clone(),
            store: mgr.store.clone(),
            provider_cfg: mgr.provider_cfg.clone(),
            event_tx: mgr.event_tx.clone(),
            plugins: mgr.plugins.clone(),
            managed_plugins: None,
            runtime_lifetime: None,
            provider_name: mgr.provider_name.clone(),
            model_name: mgr.model_name.clone(),
            active_thinking_level: mgr.active_thinking_level.clone(),
            permission_mode: mgr.permission_mode.clone(),
            agent_mode: mgr.agent_mode.clone(),
            compact_at: mgr.compact_at,
            approval_timeout_secs: mgr.approval_timeout_secs,
            question_timeout_secs: mgr.question_timeout_secs,
            memory_enabled: mgr.memory_enabled,
            memory_distill: mgr.memory_distill,
            workspace_root: mgr.workspace_root.clone(),
        }
    }

    pub(super) fn resolve_defaults(&mut self) {
        let prefs = workspace_layer(&self.workspace_root, &self.store.load_prefs());
        let defaults = crate::prefs::try_load_default_preferences();
        if let Some(prefs) = &defaults {
            self.memory_enabled = prefs.memory_enabled;
            self.memory_distill = prefs.memory_distill;
            self.compact_at = prefs.compact_at;
            self.approval_timeout_secs = prefs.approval_timeout_secs;
            self.question_timeout_secs = prefs.question_timeout_secs;
        }
        let (_p, default_model, default_pname) = resolve_provider(&self.provider_cfg);
        // Same three-layer chain as spawn_at/switch_workspace — the previous
        // hand-rolled match skipped the Agent 偏好 layer entirely, so a
        // settings-pane default could never reach a *new* session (only the
        // boot path honored it).
        let (provider_name, model_name) = resolve_model_pair(
            &prefs.provider,
            &prefs.model,
            defaults.as_ref(),
            &self.provider_cfg.providers,
            (default_pname, default_model),
        );
        self.provider_name = provider_name;
        self.model_name = model_name;
        self.permission_mode = prefs
            .permission_mode
            .or_else(|| defaults.as_ref().map(|d| d.permission_mode.clone()))
            .unwrap_or_else(|| crate::prefs::DEFAULT_PERMISSION_MODE.into());
        self.agent_mode = resolve_agent_mode(
            &self.workspace_root,
            &prefs.agent_mode,
            defaults.as_ref().map(|d| &d.agent_mode),
        );
        self.active_thinking_level = prefs
            .thinking_level
            .or_else(|| defaults.and_then(|d| d.thinking_level));
    }

    pub(super) fn prepare(
        &self,
        id: i64,
        meta: Option<SessionMeta>,
        history: Option<ResumeHistory>,
    ) -> Box<dyn FnOnce() -> SessionHandle> {
        // Per-session overrides — present only after the session itself made a
        // choice (or ran a turn that stamped them). Absent → workspace default.
        let sess_provider = meta
            .as_ref()
            .and_then(|m| m.provider.clone())
            .unwrap_or_else(|| self.provider_name.clone());
        let sess_model = meta
            .as_ref()
            .and_then(|m| m.model.clone())
            .unwrap_or_else(|| self.model_name.clone());
        let orch_mode = crate::orch::read(&self.store, id);
        let sess_permission = meta
            .as_ref()
            .and_then(|m| m.permission_mode.clone())
            .unwrap_or_else(|| self.permission_mode.clone());
        // Office sessions are always office mode — and regular projects never
        // inherit a stale or injected `office` per-session mode value.
        let sess_agent_mode = if crate::office::is_office_root(&self.workspace_root) {
            "office".to_string()
        } else {
            meta.as_ref()
                .and_then(|m| m.agent_mode.as_deref())
                .filter(|m| *m != "office")
                .map(str::to_string)
                .unwrap_or_else(|| self.agent_mode.clone())
        };
        // `thinking_level` is itself an Option: `and_then` flattens
        // `Option<Option<String>>` so a session that never set one (meta
        // present, field None) still falls back to the workspace default —
        // a `.map` here would unwrap to `Some(None)` and drop the fallback.
        let sess_thinking = meta
            .as_ref()
            .and_then(|m| m.thinking_level.clone())
            .or_else(|| self.active_thinking_level.clone());

        // Per-session cache-write accounting. The provider publishes
        // Anthropic's cache_creation tokens here; the checkpoint relay and the
        // turn-end persistence read the same counter.
        let usage_observer = Arc::new(husk_llm::UsageObserver::default());
        // One identity for this conversation, shared by the session provider,
        // the fallback chain and every rebuild the actor does later.
        let conversation = crate::session::conversation_key(id, &self.workspace_root);
        // Never substitute another vendor here: an unbuildable session provider
        // fails its turns with the reason instead (see `choose_session_provider`).
        let requested = crate::session::read_fast_mode(&self.store, id);
        let fast_mode = crate::session::effective_fast_mode(
            &self.provider_cfg,
            &sess_provider,
            &sess_model,
            requested,
        );
        let store = self.store.clone();
        let (provider, unavailable) = choose_session_provider(
            &self.provider_cfg,
            &sess_provider,
            Some(&usage_observer),
            Some(&conversation),
            fast_mode,
        );
        let model = sess_model.clone();
        let mentry = self
            .provider_cfg
            .providers
            .get(&sess_provider)
            .and_then(|p| p.find_model(&model));
        // Resolved with `modelOverrides` folded in — the model the user picked
        // is what `model_info` lists, so an override must apply here rather
        // than only to a bare config entry.
        let resolved = mentry.is_some().then(|| {
            self.provider_cfg
                .providers
                .get(&sess_provider)
                .map(|p| p.model_opts(&model))
                .unwrap_or_default()
        });
        let model_params = resolved
            .as_ref()
            .map(ProviderFactory::model_params_from)
            .unwrap_or_default();
        let thinking_level_map = resolved.as_ref().and_then(|d| d.thinking_level_map.clone());
        let model_input = resolved
            .as_ref()
            .map(|d| d.input.clone())
            .unwrap_or_default();
        let context_window = resolved.as_ref().and_then(|d| d.context_window);

        let cfg = SessionConfig {
            paths: self.paths.clone(),
            workspace_root: self.workspace_root.clone(),
            plugins: self.plugins.as_ref().map(|p| p.router.clone()),
            provider,
            provider_name: sess_provider.clone(),
            model,
            temperature: 1.0,
            permission_mode: sess_permission.clone(),
            agent_mode: sess_agent_mode.clone(),
            track_dirty: true,
            thinking_level: sess_thinking.clone(),
            thinking_level_map,
            context_window,
            model_input,
            compact_at: Some(self.compact_at),
            approval_timeout: Some(std::time::Duration::from_secs(self.approval_timeout_secs)),
            question_timeout: Some(std::time::Duration::from_secs(self.question_timeout_secs)),
            memory_enabled: self.memory_enabled,
            memory_distill: self.memory_distill,
            model_params: Some(model_params),
            // Restored queue — prompts parked mid-turn persist like history.
            queued_prompts: meta
                .as_ref()
                .map(|m| m.queued_prompts.clone())
                .unwrap_or_default(),
        };

        let office_cli = crate::office::officecli_available();
        let (mut actor, channels) = SessionActor::spawn_inner(cfg, history, id, office_cli);
        if let Some(router) = &self.managed_plugins {
            actor.set_managed_plugins(router.clone());
        }
        if let Some(config) = &self.code_mode_runtime {
            actor.initialize_code_mode(config.clone());
        }
        actor.follow_memory_preferences();
        actor.apply_workspace_execution();
        let code_mode = actor.code_mode_handler();
        actor.set_usage_observer(usage_observer.clone());

        // Say WHY the session cannot answer, once, before the first turn. The
        // turn itself fails with the same reason, so this is the early notice.
        if let Some(reason) = &unavailable {
            let _ = channels
                .event_tx
                .send(agent_ipc::UiEvent::SystemMessage(format!(
                    "无法使用该会话的模型提供商: {reason}"
                )));
        }
        let cmd_tx = actor.command_sender();
        actor.orch.configure_app(&self.provider_cfg);
        actor.configure_compaction(&self.provider_cfg, &sess_provider, fast_mode);
        let compact_at = actor.compact_at_writer();
        let orch = actor.orch.mode.clone();
        *orch.write().unwrap() = orch_mode;
        let fast_mode_slot = actor.fast_mode_writer();
        let approvals = actor.approvals();
        let ask = actor.ask_channel();
        let permissions = actor.permissions_writer();
        let agent_mode = actor.agent_mode_writer();
        let thinking_level = actor.thinking_writer();
        let model_slot = actor.model_writer();
        let steer_tx = actor.steer_writer();
        let cancel = actor.cancel_writer();
        let background_cancel = actor.background_cancel_writer();
        let child_owner = actor.child_owner();
        let shutdown = actor.shutdown_writer();
        let queue = actor.queue_writer();
        let bg_jobs = actor.bg_registry();
        let bg_restored = actor.bg_restored();
        let linked_handle = actor.linked_roots();
        let notices = actor.notice_writer();

        // Lifecycle hooks, installed before the actor starts: the shared chain
        // may gain hooks later (`reload_plugins`) without a restart.
        if let Some(plugins) = &self.plugins {
            actor.set_hooks(plugins.hooks.clone());
        }
        actor.set_secrets(self.provider_cfg.resolved_secrets());
        actor.set_fallbacks(
            &sess_provider,
            build_fallback_chain(
                &self.provider_cfg,
                &sess_provider,
                Some(&usage_observer),
                Some(&conversation),
                fast_mode,
            ),
        );

        // Actor run() on its own tokio thread — a background session keeps
        // running its turn while the UI shows another session.
        // Panic-safety: a panic inside `actor.run()` unwinds `block_on` and
        // silently kills the thread — `cmd_rx` then reports Closed and every
        // later prompt vanishes with zero UI feedback. Catch the unwind so
        // the crash surfaces as an event instead of a dead session.
        // NOTE: only effective under `panic = "unwind"` (dev/test). The
        // release profile sets `panic = "abort"`, where an actor panic ends
        // the whole process instead of reaching this handler.
        let ui = channels.event_tx.clone();
        let crash_sink = ui.clone();
        let lifecycle = actor.lifecycle.clone();
        let runtime_lifecycle = lifecycle.clone();
        let lifetime = self.runtime_lifetime.clone();
        let mut rx = channels.event_rx;
        let tx = self.event_tx.clone();
        let root = self.workspace_root.to_string_lossy().into_owned();
        // No forwarding thread exists until the selection is committed.
        lifecycle.instance();
        let preview = meta
            .map(|m| m.preview)
            .unwrap_or_else(|| "new session".into());
        Box::new(move || {
            if requested != fast_mode {
                let _ = crate::session::write_fast_mode(&store, id, fast_mode);
            }
            std::thread::Builder::new()
                .name(format!("session-{id}-rt"))
                .spawn(move || {
                    let _lifetime = lifetime;
                    // `Runtime::new()` sizes the worker pool to the core count;
                    // with one runtime per live session that multiplies into
                    // hundreds of idle threads. Two workers are enough for one
                    // actor (turn task + cancel/approval watchers).
                    let rt = tokio::runtime::Builder::new_multi_thread()
                        .worker_threads(2)
                        .enable_all()
                        .build()
                        .expect("tokio runtime");
                    let origin = Arc::downgrade(&runtime_lifecycle);
                    let forward = rt.spawn(async move {
                        while let Some(event) = rx.recv().await {
                            let tagged = SessionEvent {
                                root: root.clone(),
                                id,
                                owner: child_owner,
                                event,
                                lifecycle: origin.clone(),
                            };
                            if tx.send(tagged).await.is_err() {
                                break;
                            }
                        }
                    });
                    if let Err(e) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        rt.block_on(async move { actor.run().await });
                    })) {
                        let msg = e
                            .downcast_ref::<String>()
                            .cloned()
                            .or_else(|| e.downcast_ref::<&str>().map(|s| (*s).to_string()))
                            .unwrap_or_else(|| "unknown panic".into());
                        tracing::error!(session = id, panic = %msg, "session actor crashed");
                        let _ = crash_sink
                            .send(agent_ipc::UiEvent::Error(format!("会话执行器崩溃: {msg}")));
                        let _ = crash_sink.send(agent_ipc::UiEvent::StateChanged(
                            agent_ipc::AgentState::Idle,
                        ));
                        crash_sink.close();
                    }
                    // A full downstream queue must never pin an explicitly closed runtime.
                    if runtime_lifecycle.attached() {
                        rt.block_on(async {
                            tokio::select! {
                                _ = forward => {}
                                _ = runtime_lifecycle.detached.notified() => {}
                            }
                        });
                    }
                    drop(rt);
                    runtime_lifecycle.stopped();
                })
                .expect("spawn session rt");

            SessionHandle {
                lifecycle,
                code_mode,
                id,
                cmd_tx,
                compact_at,
                approvals,
                ask,
                permissions,
                agent_mode,
                thinking_level,
                orch,
                fast_mode: fast_mode_slot,
                model: model_slot,
                steer_tx,
                queue,
                cancel,
                background_cancel,
                child_owner,
                shutdown,
                preview,
                running: false,
                ui,
                bg_jobs,
                bg_restored,
                linked_roots: linked_handle,
                notices,
            }
        })
    }
}
