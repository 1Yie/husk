//! Read and publish profile defaults and persist explicit workspace preferences.
use super::*;

impl SessionManager {
    /// The stored default preferences — what NEW sessions spawn with.
    /// The settings popup reads/writes these; already-running sessions keep
    /// whatever they were spawned (or later switched) with.
    pub fn default_prefs(&self) -> (String, Option<String>, String, f32) {
        // The STORED row, not `self.*`: `permission_mode`,
        // `active_thinking_level` and `agent_mode` on the manager mirror the
        // ACTIVE SESSION (`mirror_active_settings`). Returning those made the
        // 设置 page display whichever session was in front, and the next save
        // wrote that session's values back as the "default".
        let stored = crate::prefs::try_load_default_preferences().unwrap_or_default();
        (
            stored.permission_mode,
            stored.thinking_level,
            stored.agent_mode,
            stored.compact_at,
        )
    }

    /// The settings-pane waiting bounds — `(approval_secs, question_secs)`,
    /// `0` meaning "wait forever". Read from the STORED row for the same
    /// reason as `default_prefs`: the manager's own copies follow the live
    /// session once one is mirrored in.
    pub fn timeout_prefs(&self) -> (u64, u64) {
        let stored = crate::prefs::try_load_default_preferences().unwrap_or_default();
        (stored.approval_timeout_secs, stored.question_timeout_secs)
    }

    /// The「默认进入」preference — `last` (上次使用) | `build` (编程) |
    /// `office` (工作). Only the next launch obeys it: the current boot
    /// already picked its workspace.
    pub fn default_workspace_mode(&self) -> String {
        self.default_workspace_mode.clone()
    }

    /// Store the「默认进入」preference. Boot-only — no live session or
    /// workspace is touched; the value takes effect at the next launch.
    pub fn set_default_workspace_mode(&mut self, mode: String) -> std::io::Result<()> {
        crate::prefs::update_defaults(|p| p.default_workspace_mode = mode.clone())?;
        self.default_workspace_mode = mode;
        Ok(())
    }

    /// Update the stored default preferences. Permission mode, thinking
    /// level and agent mode are per-session composer choices, so live
    /// sessions are untouched by those; the compaction ratio has no
    /// per-session override, so it IS pushed into every live actor (see
    /// `broadcast_compact_at`).
    pub fn set_default_prefs(
        &mut self,
        permission_mode: Option<String>,
        thinking_level: Option<String>,
        agent_mode: Option<String>,
        compact_at: Option<f32>,
        approval_timeout_secs: Option<u64>,
        question_timeout_secs: Option<u64>,
        sandbox: Option<crate::sandbox_prefs::SandboxLimits>,
    ) -> std::io::Result<()> {
        // Write the DEFAULTS row only. `self.permission_mode` /
        // `active_thinking_level` / `agent_mode` mirror the ACTIVE SESSION, so
        // assigning them here re-pointed the live session's displayed settings
        // at the new default (its actual gate never changed) and left the
        // 设置 pane reading a value that followed the session. Only the fields
        // THIS call set may be written: the pane sends a single-field patch.
        if permission_mode.is_none()
            && thinking_level.is_none()
            && agent_mode.is_none()
            && compact_at.is_none()
            && approval_timeout_secs.is_none()
            && question_timeout_secs.is_none()
            && sandbox.is_none()
        {
            return Ok(());
        }
        crate::prefs::update_defaults(|prefs| {
            if let Some(lim) = &sandbox {
                prefs.sandbox_enabled = lim.enabled;
                prefs.sandbox_network = Some(lim.network_label().into());
                prefs.sandbox_max_memory_mb = lim.max_memory_mb;
                prefs.sandbox_max_processes = lim.max_processes;
                prefs.sandbox_allowed_domains =
                    (!lim.allowed_domains.is_empty()).then(|| lim.allowed_domains.clone());
                prefs.sandbox_denied_domains =
                    (!lim.denied_domains.is_empty()).then(|| lim.denied_domains.clone());
            }
            if let Some(m) = &permission_mode {
                prefs.permission_mode = m.clone();
            }
            if let Some(l) = &thinking_level {
                prefs.thinking_level = if l.is_empty() { None } else { Some(l.clone()) };
            }
            if let Some(m) = &agent_mode {
                prefs.agent_mode = m.clone();
            }
            if let Some(f) = compact_at {
                prefs.compact_at = f.clamp(0.5, 0.95);
            }
            if let Some(s) = approval_timeout_secs {
                prefs.approval_timeout_secs = s;
            }
            if let Some(s) = question_timeout_secs {
                prefs.question_timeout_secs = s;
            }
            // Only publish a policy that survived persistence.
        })?;
        if let Some(limits) = sandbox {
            crate::sandbox_prefs::set(limits);
        }
        if let Some(f) = compact_at {
            self.compact_at = f.clamp(0.5, 0.95);
            // The ratio is a workspace-wide rule with no per-session
            // override — a running session must not keep the threshold it
            // was spawned with.
            self.broadcast_compact_at(self.compact_at);
        }
        if let Some(s) = approval_timeout_secs {
            self.approval_timeout_secs = s;
        }
        if let Some(s) = question_timeout_secs {
            self.question_timeout_secs = s;
        }
        if approval_timeout_secs.is_some() || question_timeout_secs.is_some() {
            // Same reach as the compaction ratio: a live session keeps the
            // bounds it was born with unless the change is pushed into it.
            self.broadcast_timeouts();
        }

        // A workspace pin outranks the default at spawn, so drop the pinned
        // fields the user just re-defaulted HERE — "new sessions use X" has to
        // mean exactly that, the same treatment `set_default_model` gives the
        // model pair. Other workspaces keep theirs.
        if permission_mode.is_some() || thinking_level.is_some() || agent_mode.is_some() {
            self.store.update_prefs(|ws| {
                if permission_mode.is_some() {
                    ws.permission_mode = None;
                }
                if thinking_level.is_some() {
                    ws.thinking_level = None;
                }
                if agent_mode.is_some() {
                    ws.agent_mode = None;
                }
            })?;
        }
        Ok(())
    }

    /// Update the profile-wide defaults of this loaded workspace without
    /// rewriting its workspace pins or the active actor's private choices.
    pub fn publish_defaults(&mut self, saved: &crate::prefs::DefaultPreferences) {
        self.default_provider = saved.active_provider.clone();
        self.default_model = saved.active_model.clone();
        self.default_workspace_mode = saved.default_workspace_mode.clone();
        if self.compact_at != saved.compact_at {
            self.compact_at = saved.compact_at;
            self.broadcast_compact_at(saved.compact_at);
        }
        if self.approval_timeout_secs != saved.approval_timeout_secs
            || self.question_timeout_secs != saved.question_timeout_secs
        {
            self.approval_timeout_secs = saved.approval_timeout_secs;
            self.question_timeout_secs = saved.question_timeout_secs;
            self.broadcast_timeouts();
        }
        let child = saved
            .subagent_provider
            .clone()
            .zip(saved.subagent_model.clone());
        if self.subagent_model != child
            || self.subagent_thinking_level != saved.subagent_thinking_level
        {
            self.subagent_model = child;
            self.subagent_thinking_level = saved.subagent_thinking_level.clone();
            self.broadcast_subagent_defaults();
        }
        let memory_changed = self.memory_prefs() != (saved.memory_enabled, saved.memory_distill);
        self.memory_enabled = saved.memory_enabled;
        self.memory_distill = saved.memory_distill;
        self.semantic_recall = saved.semantic_recall;
        if memory_changed {
            self.broadcast_memory_prefs();
        }
    }

    /// Last memory preferences published by this manager.
    pub fn memory_prefs(&self) -> (bool, bool) {
        (self.memory_enabled, self.memory_distill)
    }

    /// Whether recall is scored by the sentence encoder — the settings echo.
    pub fn semantic_recall_pref(&self) -> bool {
        self.semantic_recall
    }

    /// Flip semantic recall. Takes effect on the next recall, in every
    /// session: the model sits behind one process-wide switch, so nothing has
    /// to be re-spawned. Enabling starts the background model load.
    pub fn set_semantic_recall(&mut self, on: bool) -> std::io::Result<()> {
        crate::prefs::update_defaults(|p| {
            p.semantic_recall = on;
            self.memory_enabled = p.memory_enabled;
        })?;
        self.semantic_recall = on;
        self.apply_semantic_switch();
        Ok(())
    }

    /// The encoder runs only when the build carries it, the user asked for it
    /// and memory itself is on — the two switches are one gate, not two.
    fn apply_semantic_switch(&self) {
        husk_context::memory::semantic::set_enabled(
            self.memory_enabled && self.semantic_recall,
            self.paths.data_dir.join("models"),
        );
    }

    /// The settings-pane default model (`active_provider`, `active_model`)
    /// — what workspaces with no saved pair spawn with. `None` on either
    /// side means "follow the config's own active_*".
    pub fn default_model(&self) -> (Option<String>, Option<String>) {
        (self.default_provider.clone(), self.default_model.clone())
    }

    /// Update + persist the default model pair. `None` clears the override;
    /// live sessions keep their live model (the default shapes NEW spawns
    /// only — same contract as every other Agent 偏好 row).
    pub fn set_default_model(
        &mut self,
        provider: Option<String>,
        model: Option<String>,
    ) -> std::io::Result<()> {
        let (provider, model) = match provider.zip(model) {
            Some((p, m)) => (Some(p), Some(m)),
            None => (None, None),
        };
        crate::prefs::update_defaults(|p| {
            p.active_provider = provider.clone();
            p.active_model = model.clone();
        })?;
        // A pair is only meaningful whole — callers clear both or set both.
        self.default_provider = provider;
        self.default_model = model;

        // A workspace pin (`prefs.provider`/`prefs.model`, written whenever a
        // model is picked in the composer) silently outranks the pair the
        // user just chose as the default — from their view "new sessions use
        // X" must mean exactly that. Drop THIS workspace's pin so the new
        // default reaches the next session here; other workspaces keep
        // theirs, and any model picked from the composer re-pins it.
        self.store.update_prefs(|prefs| {
            prefs.provider = None;
            prefs.model = None;
        })?;
        self.restore_workspace_default_settings();
        Ok(())
    }

    /// The global subagent default `(provider, model)` — `None` means
    /// children follow their parent session's model.
    pub fn subagent_model(&self) -> Option<(String, String)> {
        self.subagent_model.clone()
    }

    /// Update + persist the subagent default and push it into every live and
    /// parked actor, so the next `delegate` anywhere uses it. `None` clears it.
    pub fn set_subagent_model(&mut self, pair: Option<(String, String)>) -> std::io::Result<()> {
        let pair = pair.filter(|(p, m)| !p.is_empty() && !m.is_empty());
        crate::prefs::update_defaults(|p| {
            p.subagent_provider = pair.as_ref().map(|(v, _)| v.clone());
            p.subagent_model = pair.as_ref().map(|(_, v)| v.clone());
        })?;
        self.subagent_model = pair;
        self.broadcast_subagent_defaults();
        Ok(())
    }

    /// Global thinking level for delegated children. `None` (or empty) means
    /// each session decides: children follow the parent's own level, and a
    /// manifest `thinking:` still wins over both.
    pub fn set_subagent_thinking_level(&mut self, level: Option<String>) -> std::io::Result<()> {
        let level = level.filter(|l| !l.trim().is_empty());
        crate::prefs::update_defaults(|p| p.subagent_thinking_level = level.clone())?;
        self.subagent_thinking_level = level;
        self.broadcast_subagent_defaults();
        Ok(())
    }

    /// Push both subagent defaults into every live and parked actor — the same
    /// reason `broadcast_memory_prefs` exists: a settings change otherwise only
    /// reached the next spawn, and a session already running keeps delegating.
    fn broadcast_subagent_defaults(&self) {
        let (provider, model) = self.subagent_model.clone().unwrap_or_default();
        let level = self.subagent_thinking_level.clone().unwrap_or_default();
        for h in self.live_handles() {
            let _ = h
                .cmd_tx
                .try_send(crate::command::UiCommand::SetSubagentModel {
                    provider: provider.clone(),
                    model: model.clone(),
                });
            let _ = h
                .cmd_tx
                .try_send(crate::command::UiCommand::SetSubagentThinking {
                    level: level.clone(),
                });
        }
    }

    fn live_handles(&self) -> impl Iterator<Item = &SessionHandle> {
        self.handles
            .values()
            .chain(self.parked.values().flat_map(|m| m.values()))
            .filter(|h| h.lifecycle.live())
    }

    pub fn set_memory_prefs(
        &mut self,
        enabled: Option<bool>,
        distill: Option<bool>,
    ) -> std::io::Result<()> {
        self.set_memory_prefs_checked(enabled, distill)
    }

    /// Persist a narrow memory update before changing process defaults or
    /// notifying actors. A storage error must not silently change live state.
    /// Running turns are not interrupted; actors apply their queued command.
    pub fn set_memory_prefs_checked(
        &mut self,
        enabled: Option<bool>,
        distill: Option<bool>,
    ) -> std::io::Result<()> {
        let saved = crate::prefs::set_memory_preferences(enabled, distill)?;
        self.memory_enabled = saved.enabled;
        self.memory_distill = saved.distill;
        self.apply_semantic_switch();
        self.broadcast_memory_prefs();
        Ok(())
    }

    /// Push the current memory switches into every LIVE actor — same
    /// reason `broadcast_compact_at` exists: a settings change only
    /// reached the next spawn otherwise, and parked sessions keep writing
    /// episodes/facts under their birth wiring.
    pub fn broadcast_memory_prefs(&self) {
        let (enabled, distill) = self.memory_prefs();
        for handle in self.live_handles() {
            let _ = handle
                .cmd_tx
                .try_send(crate::command::UiCommand::SetMemory { enabled, distill });
        }
    }

    /// Push the compaction ratio into every LIVE actor — the value is
    /// otherwise only read at spawn, so a settings change left running
    /// sessions on the threshold they were born with. Parked workspaces are
    /// included: their actors keep draining turns in the background and must
    /// compact under the same rule.
    pub fn broadcast_compact_at(&mut self, fraction: f32) {
        let frac = fraction.clamp(0.5, 0.95);
        crate::external::broadcast_compact_at(frac);
        for handle in self.live_handles() {
            *handle.compact_at.write().unwrap_or_else(|e| e.into_inner()) = frac;
        }
    }

    /// Push the waiting bounds into every LIVE actor — same reason as
    /// `broadcast_compact_at`: the value is otherwise only read at spawn, so a
    /// settings change would leave running sessions on the bounds they were
    /// born with.
    pub fn broadcast_timeouts(&self) {
        let (approval_secs, question_secs) =
            (self.approval_timeout_secs, self.question_timeout_secs);
        for handle in self.live_handles() {
            let _ = handle
                .cmd_tx
                .try_send(crate::command::UiCommand::SetTimeouts {
                    approval_secs,
                    question_secs,
                });
        }
    }

    /// Pin ONE workspace preference, leaving the others as stored.
    ///
    /// Writing every field from `self.*` turned a model pick into a pin on
    /// permission / mode / level too — and `self.*` mirrors the active
    /// session, so those pins were whatever session happened to be in front.
    /// It also re-pinned, on the next composer change, the fields
    /// `set_default_prefs` had just cleared so a new default could apply.
    fn pin_workspace_pref(&self, f: impl FnOnce(&mut husk_store::WorkspacePrefs)) {
        // Locked read-modify-write: the settings pane, the composer and a
        // grant can all land here, and a bare load+save drops one of them.
        let _ = self.store.update_prefs(f);
    }

    /// Update active model & provider in manager metadata and pin the pair
    /// for this workspace.
    pub fn set_model(&mut self, provider: String, model: String) {
        self.normalize_fast_mode_for(self.active_id, &provider, &model);
        self.provider_name = provider.clone();
        self.model_name = model.clone();
        self.pin_workspace_pref(|p| {
            p.provider = Some(provider);
            p.model = Some(model);
        });
    }

    /// Update active thinking level in manager metadata and pin it for this
    /// workspace (`""` clears the pin).
    pub fn set_thinking_level(&mut self, level: String) {
        self.active_thinking_level = if level.is_empty() { None } else { Some(level) };
        let level = self.active_thinking_level.clone();
        self.pin_workspace_pref(|p| p.thinking_level = level);
    }

    /// Update active permission mode in manager metadata and pin it for this
    /// workspace.
    pub fn set_permission_mode(&mut self, mode: String) {
        self.permission_mode = mode.clone();
        self.pin_workspace_pref(|p| p.permission_mode = Some(mode));
    }

    /// Update active agent mode in manager metadata and persist to
    /// workspace prefs — the session's live swap happens through the
    /// `SetAgentMode` command the caller also pumps in.
    pub fn set_agent_mode(&mut self, mode: String) {
        self.agent_mode = mode.clone();
        self.pin_workspace_pref(|p| p.agent_mode = Some(mode));
    }

    /// The two user-instruction files the settings "指令" pane edits — the
    /// host's user-wide `AGENTS.md` and `<workspace>/AGENTS.md` (project).
    /// Both append to every new session's system prompt.
    pub fn instructions(&self) -> serde_json::Value {
        let global = Some(self.paths.config_file("AGENTS.md"));
        let ws = self.workspace_root.join("AGENTS.md");
        let read = |p: &Option<std::path::PathBuf>| {
            p.as_ref()
                .and_then(|p| std::fs::read_to_string(p).ok())
                .unwrap_or_default()
        };
        serde_json::json!({
            "global": {
                "path": global.as_ref().map(|p| p.to_string_lossy().to_string()),
                "content": read(&global),
            },
            "workspace": {
                "path": ws.to_string_lossy().to_string(),
                "content": std::fs::read_to_string(&ws).unwrap_or_default(),
            },
        })
    }

    /// Write one instructions file (`global` | `workspace`) — creates the
    /// config dir on first save.
    pub fn set_instructions(&self, scope: &str, content: &str) -> Result<(), String> {
        let path = match scope {
            "global" => self.paths.config_file("AGENTS.md"),
            "workspace" => self.workspace_root.join("AGENTS.md"),
            _ => return Err(format!("unknown instructions scope `{scope}`")),
        };
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        std::fs::write(&path, content).map_err(|e| e.to_string())
    }
}
