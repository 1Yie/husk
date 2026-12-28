//! Reload model configuration, update live actors and project the selected model.
use super::*;

impl SessionManager {
    pub fn model_for_view(&mut self, id: i64) -> SessionModelInfo {
        self.model_info_inner(false, id)
    }

    /// mtime of the config file — the gate for a disk reload.
    fn config_stamp_of(
        path: Option<&std::path::Path>,
        config_dir: &std::path::Path,
    ) -> Option<std::time::SystemTime> {
        path.map(|p| p.to_path_buf())
            .or_else(|| {
                Some(AppConfig::default_path(crate::profile::model_dir(
                    config_dir,
                )))
            })
            .and_then(|p| std::fs::metadata(p).ok())
            .and_then(|m| m.modified().ok())
    }

    pub(super) fn config_stamp_now(config_dir: &std::path::Path) -> Option<std::time::SystemTime> {
        Self::config_stamp_of(None, config_dir)
    }

    /// Force a refresh after a commit, even on a low-resolution filesystem.
    pub fn reload_after_save(&mut self) {
        self.config_stamp = None;
        self.reload_model_config();
    }

    /// Re-read `config.toml` when it changed on disk and hot-apply it to every
    /// live actor. Returns true when a reload happened.
    ///
    /// An actor keeps the provider instance and model parameters it was spawned
    /// with, so an edit made in the settings used to surface only on restart.
    pub fn reload_model_config(&mut self) -> bool {
        self.reload_model_config_from(None)
    }

    /// `path` overrides the config file — tests drive the whole load path
    /// against a temp file instead of the user's config.
    pub fn reload_model_config_from(&mut self, path: Option<&std::path::Path>) -> bool {
        let stamp = Self::config_stamp_of(path, &self.paths.config_dir);
        if stamp.is_none() || stamp == self.config_stamp {
            return false;
        }
        let Ok(cfg) = AppConfig::load(crate::profile::model_dir(&self.paths.config_dir), path)
        else {
            return false;
        };
        self.config_stamp = stamp;
        let (notified, live) = self.apply_loaded_config(cfg);
        // A full command queue drops the reload; forget the stamp so the next
        // check retries instead of leaving that actor on the old parameters.
        if notified < live {
            self.config_stamp = None;
        }
        true
    }

    /// Rules for a freshly loaded config, split from the disk I/O so they are
    /// testable without touching the user's config: refresh the cached copy,
    /// re-resolve the active model when the edit removed it, and hand the pair
    /// to every live actor. Returns `(notified, live)`.
    pub fn apply_loaded_config(&mut self, cfg: AppConfig) -> (usize, usize) {
        self.provider_cfg = cfg;
        let normalize = |handle: &SessionHandle, store: Option<&SessionStore>| {
            let (provider, model) = handle.model.read().unwrap().clone();
            let mut tier = handle.fast_mode.write().unwrap();
            let effective =
                crate::session::effective_fast_mode(&self.provider_cfg, &provider, &model, *tier);
            if *tier != effective {
                *tier = effective;
                if let Some(store) = store {
                    let _ = crate::session::write_fast_mode(store, handle.id, effective);
                }
            }
        };
        for handle in self.handles.values().filter(|h| h.lifecycle.live()) {
            normalize(handle, Some(&self.store));
        }
        for (root, handles) in &self.parked {
            let store = SessionStore::open_existing(std::path::Path::new(root));
            for handle in handles.values().filter(|h| h.lifecycle.live()) {
                normalize(handle, store.as_ref());
            }
        }
        if !self.active_model_is_configured() {
            let (_, model, provider) = resolve_provider(&self.provider_cfg);
            self.provider_name = provider;
            self.model_name = model;
        }
        self.notify_live_actors()
    }

    /// Whether the active model is still in the loaded config. A model deleted
    /// in the settings would otherwise leave every turn pointed at a dead id.
    fn active_model_is_configured(&self) -> bool {
        let Some(pcfg) = self.provider_cfg.providers.get(&self.provider_name) else {
            return false;
        };
        pcfg.find_model(&self.model_name).is_some()
            // A provider that lists no models accepts any id.
            || (pcfg.models.is_empty() && pcfg.default_model.is_none())
            || pcfg.default_model.as_deref() == Some(self.model_name.as_str())
    }

    /// Push a reload into every live actor — the active session's and the parked
    /// workspaces' (they keep running, and keep their endpoints, while switched
    /// away). The command carries no pair: each actor re-reads the fresh config
    /// for ITS OWN provider/model — broadcasting the mirror once re-pointed
    /// every session at the active one's model. Returns `(notified, live)`.
    fn notify_live_actors(&self) -> (usize, usize) {
        let cmd = crate::command::UiCommand::ReloadModel;
        let mut notified = 0;
        let mut live = 0;
        for h in self
            .handles
            .values()
            .chain(self.parked.values().flat_map(|m| m.values()))
        {
            let Some(sent) = h
                .lifecycle
                .while_live(|| h.cmd_tx.try_send(cmd.clone()).is_ok())
            else {
                continue;
            };
            live += 1;
            if sent {
                notified += 1;
            }
        }
        (notified, live)
    }

    pub fn set_orch(
        &self,
        id: Option<i64>,
        root: Option<&str>,
        mode: crate::orch::Mode,
    ) -> Result<(), String> {
        if id.is_some_and(|id| id != self.active_id)
            || !matches!(self.session_target(root), SessionTarget::Active)
        {
            return Err("编排器目标会话或工作区已切换".into());
        }
        self.set_orch_for(self.active_id, mode)
    }
    pub fn set_orch_for(&self, id: i64, mode: crate::orch::Mode) -> Result<(), String> {
        let handle = self.handles.get(&id).ok_or("no active session")?;
        if mode != crate::orch::Mode::Off {
            let config = self
                .provider_cfg
                .orch
                .as_ref()
                .ok_or(crate::orch::NEED_MODELS)?;
            config.validate(&self.provider_cfg)?;
        }
        crate::orch::write(&self.store, handle.id, mode).map_err(|e| e.to_string())?;
        *handle.orch.write().unwrap() = mode;
        Ok(())
    }

    /// Accept an active-session preference without blocking on a running turn.
    /// The ACK means persisted + queued; the actor swaps providers at a safe boundary.
    pub fn set_fast_mode(
        &mut self,
        id: Option<i64>,
        root: Option<&str>,
        tier: FastTier,
    ) -> Result<FastTier, String> {
        if id.is_some_and(|id| id != self.active_id)
            || !matches!(self.session_target(root), SessionTarget::Active)
        {
            return Err("fast mode target is no longer the active session/workspace".into());
        }
        self.set_fast_mode_for(self.active_id, tier)
    }
    pub fn set_fast_mode_for(&mut self, id: i64, tier: FastTier) -> Result<FastTier, String> {
        self.reload_model_config();
        let handle = self.handles.get(&id).ok_or("no active session")?;
        let (provider, model) = handle.model.read().unwrap().clone();
        let tier = crate::session::effective_fast_mode(&self.provider_cfg, &provider, &model, tier);
        // Reserve first: failure must not leave a persisted preference with no wakeup.
        let permit = handle
            .cmd_tx
            .clone()
            .try_reserve_owned()
            .map_err(|e| e.to_string())?;
        crate::session::write_fast_mode(&self.store, id, tier).map_err(|e| e.to_string())?;
        *handle.fast_mode.write().unwrap() = tier;
        permit.send(crate::command::UiCommand::Internal(
            crate::command::Internal::SetFastMode,
        ));
        Ok(tier)
    }

    pub(super) fn normalize_fast_mode_for(&self, id: i64, provider: &str, model: &str) -> FastTier {
        let requested = self
            .handles
            .get(&id)
            .map(|h| *h.fast_mode.read().unwrap())
            .unwrap_or_else(|| crate::session::read_fast_mode(&self.store, id));
        let tier =
            crate::session::effective_fast_mode(&self.provider_cfg, provider, model, requested);
        if requested != tier {
            if let Some(handle) = self.handles.get(&id) {
                *handle.fast_mode.write().unwrap() = tier;
            }
            let _ = crate::session::write_fast_mode(&self.store, id, tier);
        }
        tier
    }

    /// Model info (active provider, active model, active thinking level, configured models list, config path).
    pub fn model_info(&mut self) -> SessionModelInfo {
        self.model_info_inner(false, self.active_id)
    }

    /// Model info resolved from the workspace default template — what a new
    /// (not-yet-created) draft session will spawn with, without mutating
    /// manager state or leaking the outgoing active session's choices.
    pub fn default_model_info(&mut self) -> SessionModelInfo {
        self.model_info_inner(true, self.active_id)
    }

    pub(super) fn model_info_inner(&mut self, defaults_only: bool, id: i64) -> SessionModelInfo {
        // Pick up an edit in `config.toml` (and pass it on to live actors) so no
        // change needs a restart.
        self.reload_model_config();

        let defaults = defaults_only.then(|| {
            let mut setup = assembly::Assembly::capture(self);
            setup.resolve_defaults();
            setup
        });
        let fallback_model_name = defaults
            .as_ref()
            .map(|d| d.model_name.as_str())
            .unwrap_or(self.model_name.as_str());

        let mut models = Vec::new();
        for (pname, pcfg) in &self.provider_cfg.providers {
            if !pcfg.models.is_empty() {
                for m in &pcfg.models {
                    // Resolve overrides exactly as session spawn/hot-swap does.
                    let d = pcfg.model_opts(m.id());
                    let reasoning = d.reasoning.unwrap_or(false) || d.thinking_level_map.is_some();
                    let thinking_level_map = d.thinking_level_map.clone();
                    let available_levels =
                        husk_llm::config::available_thinking_levels(thinking_level_map.as_ref());

                    models.push(ModelDetails {
                        provider: pname.clone(),
                        model: m.id().to_string(),
                        name: Some(m.name().to_string()),
                        reasoning,
                        supports_fast_mode: d.fast_mode.is_some(),
                        supports_ultra_fast_mode: d.ultra_fast_mode.is_some(),
                        thinking_level_map,
                        available_levels,
                        context_window: d.context_window,
                        max_tokens: d.max_tokens.map(|v| v.min(u32::MAX as u64) as u32),
                        cost: d.cost.clone(),
                    });
                }
            } else if let Some(dm) = &pcfg.default_model {
                let opts = pcfg.model_opts(dm);
                models.push(ModelDetails {
                    provider: pname.clone(),
                    model: dm.clone(),
                    name: Some(dm.clone()),
                    reasoning: false,
                    supports_fast_mode: opts.fast_mode.is_some(),
                    supports_ultra_fast_mode: opts.ultra_fast_mode.is_some(),
                    thinking_level_map: None,
                    available_levels: Vec::new(),
                    context_window: None,
                    max_tokens: None,
                    cost: None,
                });
            } else {
                let opts = pcfg.model_opts(fallback_model_name);
                models.push(ModelDetails {
                    provider: pname.clone(),
                    model: fallback_model_name.to_string(),
                    name: Some(fallback_model_name.to_string()),
                    reasoning: false,
                    supports_fast_mode: opts.fast_mode.is_some(),
                    supports_ultra_fast_mode: opts.ultra_fast_mode.is_some(),
                    thinking_level_map: None,
                    available_levels: Vec::new(),
                    context_window: None,
                    max_tokens: None,
                    cost: None,
                });
            }
        }

        // `active_*` must describe the ACTIVE SESSION — `SetModel` persists
        // the pick to the session's own meta row, not the manager's
        // workspace default, so reporting `self.model_name` here names the
        // model the session was SPAWNED with and every model_info refresh
        // snaps the pickers/chips back to it. Same rule as the live
        // permission/thinking/agent-mode reads below. The last confirmed
        // deployment stays authoritative while a switch waits behind a turn.
        let (active_provider, active_model) = if let Some(d) = defaults.as_ref() {
            (d.provider_name.clone(), d.model_name.clone())
        } else {
            let live_model = self
                .handles
                .get(&id)
                .and_then(|h| h.model.read().ok().map(|g| g.clone()))
                .filter(|(p, m)| !p.is_empty() && !m.is_empty());
            live_model.unwrap_or_else(|| {
                self.store
                    .list()
                    .into_iter()
                    .find(|m| m.id == id)
                    .map(|m| (m.provider, m.model))
                    .map(|(p, m)| {
                        (
                            p.unwrap_or_else(|| self.provider_name.clone()),
                            m.unwrap_or_else(|| self.model_name.clone()),
                        )
                    })
                    .unwrap_or_else(|| (self.provider_name.clone(), self.model_name.clone()))
            })
        };

        // Session metadata can retain a placeholder until a model is configured.
        let (active_provider, active_model) =
            effective_pair((active_provider, active_model), &self.provider_cfg);

        // Models selected by id stay visible even if the configured list omits them.
        if !models
            .iter()
            .any(|m| m.provider == active_provider && m.model == active_model)
        {
            let opts = self
                .provider_cfg
                .providers
                .get(&active_provider)
                .map(|p| p.model_opts(&active_model));
            models.insert(
                0,
                ModelDetails {
                    provider: active_provider.clone(),
                    model: active_model.clone(),
                    name: Some(active_model.clone()),
                    reasoning: false,
                    supports_fast_mode: opts.as_ref().is_some_and(|m| m.fast_mode.is_some()),
                    supports_ultra_fast_mode: opts
                        .as_ref()
                        .is_some_and(|m| m.ultra_fast_mode.is_some()),
                    thinking_level_map: None,
                    available_levels: Vec::new(),
                    context_window: None,
                    max_tokens: None,
                    cost: None,
                },
            );
        }

        // Report the ACTIVE session's live values — the composer mirrors the
        // session's actual gate/level, which may differ from the stored
        // defaults once the settings popup changes them (prefs only apply to
        // sessions spawned afterwards).
        let (live_mode, live_level, live_agent_mode) = if defaults_only {
            (None, None, None)
        } else {
            self.handles
                .get(&id)
                .map(|h| {
                    let m = h
                        .permissions
                        .read()
                        .ok()
                        .map(|g| g.mode().as_str().to_string());
                    let t = h.thinking_level.read().ok().and_then(|l| l.clone());
                    let a = h.agent_mode.read().ok().map(|m| m.clone());
                    (m, t, a)
                })
                .unwrap_or((None, None, None))
        };

        let requested_level = if let Some(d) = defaults.as_ref() {
            d.active_thinking_level.clone()
        } else {
            live_level.or_else(|| self.active_thinking_level.clone())
        };
        let active_map = models
            .iter()
            .find(|model| model.provider == active_provider && model.model == active_model)
            .and_then(|model| model.thinking_level_map.as_ref());
        let active_thinking_level =
            husk_llm::config::normalize_thinking_level(requested_level.as_deref(), active_map);

        let path = Some(
            AppConfig::default_path(crate::profile::model_dir(&self.paths.config_dir))
                .to_string_lossy()
                .to_string(),
        );
        let active_fast_mode = if defaults_only {
            FastTier::Off
        } else {
            self.normalize_fast_mode_for(id, &active_provider, &active_model)
        };
        let configured = models.iter().any(|m| m.model != UNCONFIGURED_MODEL);
        SessionModelInfo {
            active_provider,
            active_model,
            active_thinking_level,
            active_fast_mode,
            orch_configured: crate::orch::configured(&self.provider_cfg),
            active_orch: if defaults_only {
                crate::orch::Mode::Off
            } else {
                self.handles
                    .get(&id)
                    .map(|h| *h.orch.read().unwrap())
                    .unwrap_or_default()
            },
            permission_modes: crate::prefs::permission_modes(),
            active_permission_mode: if let Some(d) = defaults.as_ref() {
                Some(d.permission_mode.clone())
            } else {
                live_mode.or_else(|| Some(self.permission_mode.clone()))
            },
            // Same rule as the gate/level above. Reporting the manager-level
            // default here made plan mode look workspace-wide: a plan ran in
            // one session, and the "计划已就绪 / 批准并执行" strip then
            // appeared in every other session that happened to end on an
            // assistant block.
            active_agent_mode: if let Some(d) = defaults.as_ref() {
                Some(d.agent_mode.clone())
            } else {
                live_agent_mode.or_else(|| Some(self.agent_mode.clone()))
            },
            configured,
            config_path: path,
            models,
        }
    }
}
