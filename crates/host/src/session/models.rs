//! Apply model changes to the engine and its delegated agents.
use super::*;

impl SessionActor {
    /// Point the engine at `provider`/`model` — rebuild the provider, then
    /// re-resolve everything config declares per model (context window, input
    /// modalities, thinking-level map, and the per-model wire settings).
    ///
    /// `modelOverrides` are folded in via `ProviderConfig::model_opts`, so an
    /// override declared for this id applies to a hot-swap exactly as it does
    /// at session spawn. A model the config doesn't describe resets to the
    /// built-in defaults instead of leaking the previous model's caps.
    pub(super) fn apply_model_switch(&mut self, provider: &str, model: &str) {
        // Reloads must retire even a provider removed from the configuration.
        if let Err(reason) = self.switch_model(provider, model, false) {
            let _ = self
                .io
                .ui_tx
                .send(UiEvent::SystemMessage(format!("重载模型失败：{reason}")));
        }
    }

    pub(super) fn switch_model(
        &mut self,
        provider: &str,
        model: &str,
        from_command: bool,
    ) -> Result<(), String> {
        let next_distill;
        {
            let cfg =
                husk_llm::AppConfig::load(crate::profile::model_dir(&self.paths.config_dir), None)
                    .map_err(|_| "无法读取模型配置".to_string())?;
            if from_command
                && !cfg.providers.get(provider).is_some_and(|p| {
                    p.find_model(model).is_some()
                        || p.default_model.as_deref() == Some(model)
                        || (p.models.is_empty() && p.default_model.is_none())
                })
            {
                return Err(format!("未配置模型 {provider}/{model}"));
            }
            let mut preference = self.fast_mode.write().unwrap();
            let fast_mode = effective_fast_mode(&cfg, provider, model, *preference);
            let (built, unavailable) = crate::session_manager::choose_session_provider(
                &cfg,
                provider,
                self.usage_observer.as_ref(),
                Some(&self.conversation),
                fast_mode,
            );
            if from_command {
                if let Some(reason) = unavailable {
                    return Err(reason);
                }
                if let Some(store) = &self.store {
                    crate::orch::write(store, self.session_id, crate::orch::Mode::Off)
                        .map_err(|e| e.to_string())?;
                }
                *self.orch.mode.write().unwrap() = crate::orch::Mode::Off;
            }
            self.applied_fast_mode = fast_mode;
            if *preference != self.applied_fast_mode {
                *preference = self.applied_fast_mode;
                if let Some(store) = &self.store {
                    let _ = write_fast_mode(store, self.session_id, *preference);
                }
            }
            drop(preference);
            self.orch.clear_config();
            self.orch.configure_app(&cfg);
            self.configure_compaction(&cfg, provider, fast_mode);
            // Every provider's key is scrubbed, not just the active one: a
            // prompt can carry any configured key, and a switch must not leave
            // the previous provider's mask in place.
            self.set_secrets(cfg.resolved_secrets());
            if let Some(pcfg) = cfg.providers.get(provider) {
                // Same rule as spawn: an unbuildable provider is replaced by one
                // that fails with the reason. Keeping the previous provider here
                // would answer under the new model's limits and thinking map.
                // The old model's warm entry is no use to the new one.
                self.warming.cancel();
                // Warming is side traffic: on its own instance, so a replay
                // cannot overwrite the foreground round's cache-write figure.
                let side = unobserved_fast_provider_from(
                    &cfg,
                    provider,
                    &self.conversation,
                    self.applied_fast_mode,
                )
                .unwrap_or_else(|| built.clone());
                let resolved = pcfg
                    .find_model(model)
                    .is_some()
                    .then(|| pcfg.model_opts(model));
                let warmed = warmed_provider(
                    built.clone(),
                    side.clone(),
                    model,
                    resolved.as_ref(),
                    &self.warming,
                );
                let parent_provider =
                    foreground_provider(warmed, &self.live_context, self.checkpoint.as_ref());
                self.engine.set_provider(parent_provider);
                self.set_fallbacks(
                    provider,
                    crate::session_manager::build_fallback_chain(
                        &cfg,
                        provider,
                        self.usage_observer.as_ref(),
                        Some(&self.conversation),
                        self.applied_fast_mode,
                    ),
                );
                // Post-turn distillation follows the model in use: same side
                // instance (no usage observer), so the memory pass reads the
                // session's own dialect and never moves its cache counter.
                next_distill = DistillCtx {
                    provider: side.clone(),
                    model: model.to_string(),
                    params: resolved
                        .as_ref()
                        .map(husk_llm::ProviderFactory::model_params_from)
                        .unwrap_or(husk_llm::ModelParams::EMPTY),
                };
                // Children are routed from this base, so it must match what the
                // parent just got — but without the foreground usage observer
                // (the same instance `side` already is).
                let route = &mut self.child_base;
                route.provider = side;
                match resolved {
                    Some(d) => {
                        let map = d.thinking_level_map.clone();
                        let window = d.context_window.unwrap_or(256_000) as usize;
                        let input = d.input.clone();
                        let params = husk_llm::ProviderFactory::model_params_from(&d);
                        self.engine.set_thinking_level_map(map.clone());
                        self.engine.set_context_window(window);
                        self.live_context.set_image_input(
                            input.iter().any(|kind| kind.eq_ignore_ascii_case("image")),
                        );
                        self.engine.set_model_input(input.clone());
                        self.engine.set_model_params(params.clone());
                        route.thinking_level_map = map;
                        route.context_window = window;
                        route.model_input = input;
                        route.model_params = params;
                    }
                    None => {
                        self.engine.set_thinking_level_map(None);
                        self.engine.set_context_window(256_000);
                        self.live_context.set_image_input(false);
                        self.engine.set_model_input(Vec::new());
                        self.engine.set_model_params(husk_llm::ModelParams::EMPTY);
                        route.thinking_level_map = None;
                        route.context_window = 256_000;
                        route.model_input = Vec::new();
                        route.model_params = husk_llm::ModelParams::EMPTY;
                    }
                }
            } else {
                let unavailable = built;
                self.warming.cancel();
                self.engine.set_provider(foreground_provider(
                    unavailable.clone(),
                    &self.live_context,
                    self.checkpoint.as_ref(),
                ));
                self.set_fallbacks(provider, Vec::new());
                self.child_base.provider = unavailable.clone();
                next_distill = DistillCtx {
                    provider: unavailable,
                    model: model.to_string(),
                    params: husk_llm::ModelParams::EMPTY,
                };
            }
        }
        self.live_context
            .set_context_window(self.engine.context_window());
        // The parent's model changes unconditionally, so the children's base must too.
        self.child_base.model = model.to_string();
        self.engine.set_model(model.to_string());
        // Keep the actor's own identity fields in step — they feed both the
        // usage attribution on `persist_turn` and the `SessionMeta` row a
        // reopened session restores from. Letting them lag behind the engine
        // recorded a stale model against the spend.
        let publish_model = from_command || self.model != model || self.provider_name != provider;
        self.model = model.to_string();
        self.provider_name = provider.to_string();
        // The distiller is rebuilt with the session, not left behind: a
        // memory pass running on the previous model is a second, invisible
        // bill — and the one thing the settings 统计 pane then cannot explain.
        self.distill_ctx = next_distill;
        self.distiller = build_distiller(
            self.memory.as_ref(),
            self.memory_distill,
            &self.distill_ctx,
            self.distill_record.clone(),
        );
        // Reloading a provider (e.g. a queued fast-mode wakeup) is not a
        // selection. Only publish a command ACK or an actual model change.
        if publish_model {
            if let Ok(mut slot) = self.model_slot.write() {
                *slot = (provider.to_string(), model.to_string());
            }
        }
        self.refresh_child_route();
        Ok(())
    }

    /// Set the global subagent default `(provider, model)` — `None` lets
    /// children follow this session's model again. Applies from the next
    /// `delegate` call; a child already running keeps its model.
    pub fn set_subagent_model(&mut self, model: Option<(String, String)>) {
        self.subagent_model = model;
        self.refresh_child_route();
    }

    /// Global thinking level for delegated children — `None` follows this
    /// session's own level, and a manifest `thinking:` still wins. Applies
    /// from the next `delegate` call; a child already running keeps its level.
    pub fn set_subagent_thinking(&mut self, level: Option<String>) {
        self.subagent_thinking = level.filter(|l| !l.trim().is_empty());
        self.refresh_child_route();
    }

    /// Rebuild the shared child route from the parent's base, the current
    /// config and the subagent default.
    fn refresh_child_route(&mut self) {
        self.child_base.thinking_level = self.engine.thinking_level();
        let route = routed_child(
            &self.child_base,
            &self.paths.config_dir,
            &self.provider_name,
            self.subagent_model.as_ref(),
            self.subagent_thinking.as_deref(),
            &self.conversation,
            self.checkpoint.as_ref(),
        );
        *self.child_route.write().expect("child route lock poisoned") = route;
    }
}
