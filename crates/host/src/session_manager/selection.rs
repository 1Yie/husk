//! Open, select, fork and remove sessions in the active workspace.
use super::*;

impl SessionManager {
    /// Spawn an actor for `id` (resume from store if a snapshot exists).
    ///
    /// The session's own persisted `SessionMeta` settings win over the
    /// manager-level workspace default: a session that picked its own model /
    /// permission mode / agent mode / thinking level keeps it across a respawn,
    /// and is never silently re-seeded with whatever another session last set.
    /// `None` fields (a fresh or pre-settings session) fall back to the
    /// workspace default.
    fn spawn_actor(&mut self, id: i64, history: Option<Vec<husk_llm::types::ChatMessage>>) {
        let meta = self.metas.iter().find(|m| m.id == id).cloned();
        let history = history.map(ResumeHistory::new);
        let launch = assembly::Assembly::capture(self).prepare(id, meta, history);
        self.handles.insert(id, launch());
    }

    /// Create a brand-new session (fresh actor, no history) and activate it.
    ///
    /// A new session's settings template is the WORKSPACE default — not the
    /// previous session's per-session choice. `mirror_active_settings` may have
    /// pointed `self.*` at the outgoing session, so we re-resolve the template
    /// from `prefs`+`defaults` here rather than trusting the display mirror.
    pub fn new_session(&mut self) -> std::io::Result<()> {
        if !self.workspace_active {
            return Err(std::io::Error::other("no active workspace"));
        }
        // Already sitting in an empty session — keep it rather than stacking
        // another empty one behind it.
        if self.is_discardable(self.active_id) {
            return Ok(());
        }
        let id = Self::create_session(&self.store)?;
        self.metas = self.store.list();
        self.activate_session(id, None);
        Ok(())
    }

    pub(super) fn reserve_session(store: &SessionStore) -> std::io::Result<i64> {
        let id = store.next_id()?;
        // Reserve the id in the index so the sidebar lists it immediately.
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        store.upsert_meta(SessionMeta {
            id,
            title: "新会话".into(),
            preview: String::new(),
            updated_at: now,
            pinned: false,
            usage: None,
            // Fresh session — no per-session choices yet; every field falls
            // back to the workspace default at spawn.
            model: None,
            provider: None,
            permission_mode: None,
            agent_mode: None,
            thinking_level: None,
            queued_prompts: Vec::new(),
            ..Default::default()
        })?;
        Ok(id)
    }

    pub(super) fn create_session(store: &SessionStore) -> std::io::Result<i64> {
        let id = Self::reserve_session(store)?;
        if let Err(error) = store.set_last_active(id) {
            let _ = store.remove(id);
            return Err(error);
        }
        Ok(id)
    }

    pub(super) fn require_session(store: &SessionStore, id: i64) -> std::io::Result<SessionMeta> {
        if id > 0 {
            if let Some(meta) = store.meta_checked(id)? {
                return Ok(meta);
            }
        }
        Err(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "session not found",
        ))
    }

    pub(super) fn prepare_selection(
        store: &SessionStore,
        id: i64,
        handle: Option<&SessionHandle>,
    ) -> std::io::Result<Option<Vec<husk_llm::types::ChatMessage>>> {
        Self::require_session(store, id)?;
        let live = handle.and_then(|h| h.lifecycle.select().map(|was_parked| (h, was_parked)));
        let history = if live.is_some() {
            None
        } else {
            store.load_history_checked(id)?
        };
        if let Err(error) = store.set_last_active(id) {
            if let Some((h, true)) = live {
                h.lifecycle.park();
            }
            return Err(error);
        }
        Ok(history)
    }

    pub fn stream_status(&self, id: i64) -> Option<serde_json::Value> {
        let h = self.handles.get(&id)?;
        let conflict = h.lifecycle.conflicted();
        let running = h.lifecycle.live() && !conflict && h.busy_for_turn();
        Some(serde_json::json!({
            "instance": h.lifecycle.instance(),
            "sequence": h.lifecycle.sequence.load(std::sync::atomic::Ordering::Acquire),
            "running": running,
            "compacting": running && h.lifecycle.compacting.load(std::sync::atomic::Ordering::Acquire),
            "conflict": conflict,
        }))
    }

    /// Reserve an ordering token before the desktop starts any page reads.
    pub fn begin_open(&mut self) -> u64 {
        self.selection_epoch += 1;
        self.selection_epoch
    }

    /// Keep the previous session available for cancel/approval during cold setup.
    pub fn finish_open(
        state: &Mutex<Self>,
        store: &Arc<SessionStore>,
        id: i64,
        selected: i64,
        epoch: u64,
        reload_conflict: bool,
    ) -> Result<(), String> {
        Self::prepare_open(state, store, id, selected, epoch, reload_conflict, || {})
    }

    pub(super) fn prepare_open(
        state: &Mutex<Self>,
        store: &Arc<SessionStore>,
        id: i64,
        selected: i64,
        epoch: u64,
        reload_conflict: bool,
        before_read: impl FnOnce(),
    ) -> Result<(), String> {
        let lock = || {
            let mgr = state.lock().map_err(|e| e.to_string())?;
            if mgr.selection_epoch != epoch
                || !mgr.workspace_active
                || mgr.active_id != selected
                || !Arc::ptr_eq(&mgr.store, store)
            {
                return Err("工作区或会话已切换，请重新选择会话".to_string());
            }
            Ok(mgr)
        };
        let (mut setup, cold, stamp) = {
            let mgr = lock()?;
            if reload_conflict
                && !mgr
                    .handles
                    .get(&id)
                    .is_some_and(|h| h.lifecycle.conflicted())
            {
                return Err("会话已恢复，请重新选择".into());
            }
            if reload_conflict
                && mgr
                    .handles
                    .get(&id)
                    .and_then(|h| h.code_mode.as_ref())
                    .is_some_and(|h| h.has_unresolved_view())
            {
                return Err("请先处理待发布的工作区变更".into());
            }
            let cold = !mgr
                .handles
                .get(&id)
                .is_some_and(|h| h.lifecycle.live() && !reload_conflict);
            (assembly::Assembly::capture(&mgr), cold, mgr.config_stamp)
        };
        before_read();
        setup.resolve_defaults();
        let meta = Self::require_session(store, id).map_err(|e| e.to_string())?;
        let prepared = if cold {
            let history = store
                .load_history_checked(id)
                .map_err(|e| e.to_string())?
                .map(ResumeHistory::new);
            let revision = history.as_ref().map_or(0, ResumeHistory::revision);
            let launch = setup.prepare(id, Some(meta.clone()), history);
            if store.current_revision(id).map_err(|e| e.to_string())? != revision {
                return Err("加载期间历史已变更，请重新打开".into());
            }
            Some(launch)
        } else {
            None
        };
        let mut mgr = lock()?;
        if mgr.config_stamp != stamp
            || (cold
                && Self::require_session(store, id)
                    .map_err(|e| e.to_string())?
                    .updated_at
                    != meta.updated_at)
        {
            return Err("加载期间配置或会话已变更，请重新打开".into());
        }
        let live = mgr
            .handles
            .get(&id)
            .filter(|h| !reload_conflict && h.lifecycle.live());
        let selected_live = live.and_then(|h| h.lifecycle.select());
        if selected_live.is_none() && prepared.is_none() {
            drop(mgr);
            return Self::finish_open(state, store, id, selected, epoch, reload_conflict);
        }
        if let Err(error) = store.set_last_active(id) {
            if selected_live == Some(true) {
                live.unwrap().lifecycle.park();
            }
            return Err(error.to_string());
        }
        if selected != id {
            mgr.discard_if_empty(selected);
        }
        if selected_live.is_none() {
            mgr.handles.remove(&id);
            mgr.handles.insert(id, prepared.unwrap()());
        }
        if let Some(row) = mgr.metas.iter_mut().find(|m| m.id == id) {
            *row = meta;
        } else {
            mgr.metas.push(meta);
        }
        mgr.provider_name = setup.provider_name;
        mgr.model_name = setup.model_name;
        mgr.permission_mode = setup.permission_mode;
        mgr.agent_mode = setup.agent_mode;
        mgr.active_thinking_level = setup.active_thinking_level;
        mgr.select_handle(id);
        mgr.active_id = id;
        mgr.mirror_active_settings();
        Ok(())
    }

    /// Switch to an existing session — spawns its actor (resumed from the
    /// store) if not already live; the outgoing actor keeps running.
    ///
    /// Activating a session also re-points the manager's *displayed* settings
    /// at that session's own values: `model_info`'s fallback reports
    /// `self.provider_name`/`model_name`/mode/level, so leaving them on the
    /// previous session's choice is exactly the "wrong model in window B" bug.
    /// The session's authoritative values come from its `SessionMeta` (and the
    /// live handle slots); the manager fields are just the active mirror.
    pub fn open_session(&mut self, id: i64) -> std::io::Result<()> {
        if !self.workspace_active {
            return Err(std::io::Error::other("no active workspace"));
        }
        let history = Self::prepare_selection(
            &self.store,
            id,
            self.handles.get(&id).filter(|h| !h.lifecycle.conflicted()),
        )?;
        if self
            .handles
            .get(&id)
            .is_some_and(|h| h.lifecycle.conflicted())
        {
            self.handles.remove(&id);
        }
        if id != self.active_id {
            self.discard_if_empty(self.active_id);
        }
        // `self.metas` only refreshes on structural ops — a live session's
        // `persist_settings`/`persist_turn` lands on disk without touching
        // the cache, so spawning/mirroring off the stale copy restores the
        // session's PRE-swap model. Read fresh.
        self.metas = self.store.list();
        self.activate_session(id, history);
        Ok(())
    }

    fn select_handle(&mut self, id: i64) {
        self.selection_epoch += 1;
        if self.active_id != id {
            crate::browser::deactivate(&self.workspace_root, self.active_id);
            if let Some(h) = self.active() {
                h.lifecycle.park();
            }
        }
        self.handles.retain(|_, h| h.lifecycle.live());
        for handles in self.parked.values_mut() {
            handles.retain(|_, h| h.lifecycle.live());
        }
    }

    pub(super) fn activate_session(
        &mut self,
        id: i64,
        history: Option<Vec<husk_llm::types::ChatMessage>>,
    ) {
        self.select_handle(id);
        // The manager's model / provider / mode / level fields are the
        // PREVIOUS session's mirror. Falling back to them for a session that
        // never pinned a field is how one session's change leaked into
        // another ("switched the model here and the other session changed
        // too"): `spawn_actor` and `mirror_active_settings` both use `self.*`
        // as the "workspace default". Re-resolve that default first; the
        // session's own pins and live slots override it below.
        self.restore_workspace_default_settings();
        if !self.handles.contains_key(&id) {
            self.spawn_actor(id, history);
        }
        self.active_id = id;
        self.mirror_active_settings();
    }

    /// Copy the ACTIVE session's settings into the manager's display fields so
    /// `model_info` and the status bar describe the session now in front — not
    /// the last one that happened to write them. Live handle slots (permission
    /// gate, agent mode, thinking level) are read directly; model/provider come
    /// from the session's `SessionMeta`. Fields the session never set keep the
    /// workspace default.
    pub(super) fn mirror_active_settings(&mut self) {
        let id = self.active_id;
        if let Some(meta) = self.metas.iter().find(|m| m.id == id).cloned() {
            if let Some(p) = meta.provider.filter(|s| !s.is_empty()) {
                self.provider_name = p;
            }
            if let Some(m) = meta.model.filter(|s| !s.is_empty()) {
                self.model_name = m;
            }
            if let Some(v) = meta.permission_mode.filter(|s| !s.is_empty()) {
                self.permission_mode = v;
            }
            if let Some(v) = meta.agent_mode.filter(|s| !s.is_empty()) {
                self.agent_mode = v;
            }
            if meta.thinking_level.is_some() {
                self.active_thinking_level = meta.thinking_level;
            }
        }
        // Live handle slots override the persisted meta — a mid-session
        // `SetAgentMode`/`SetPermissionMode`/`SetThinkingLevel` writes the slot
        // before the meta round-trip, so the live value is fresher.
        if let Some(h) = self.handles.get(&id) {
            if let Ok(g) = h.permissions.read() {
                self.permission_mode = g.mode().as_str().to_string();
            }
            if let Ok(m) = h.agent_mode.read() {
                self.agent_mode = m.clone();
            }
            if let Ok(l) = h.thinking_level.read() {
                self.active_thinking_level = l.clone();
            }
            if let Ok(pm) = h.model.read() {
                let (p, m) = pm.clone();
                if !p.is_empty() {
                    self.provider_name = p;
                }
                if !m.is_empty() {
                    self.model_name = m;
                }
            }
        }
    }

    /// Re-resolve the WORKSPACE default settings (workspace prefs → global
    /// defaults → built-ins) into `self.*`. Called before spawning a NEW
    /// session: a fresh session's template is the workspace default, and
    /// `self.*` may currently be mirroring another session's per-session
    /// choice. Same precedence as `spawn_at`/`switch_workspace`.
    pub(super) fn restore_workspace_default_settings(&mut self) {
        let mut setup = assembly::Assembly::capture(self);
        setup.resolve_defaults();
        self.provider_name = setup.provider_name;
        self.model_name = setup.model_name;
        self.permission_mode = setup.permission_mode;
        self.agent_mode = setup.agent_mode;
        self.active_thinking_level = setup.active_thinking_level;
        self.memory_enabled = setup.memory_enabled;
        self.memory_distill = setup.memory_distill;
        self.compact_at = setup.compact_at;
        self.approval_timeout_secs = setup.approval_timeout_secs;
        self.question_timeout_secs = setup.question_timeout_secs;
    }

    /// Delete a session — abort its turn, drop the actor handle (closing
    /// the command channel ends its loop), and remove the store data.
    /// If it was active, switch to the most recent remaining session —
    /// when none are left the workspace stays empty (`active_id = 0`)
    /// until the user creates one.
    /// Move `active_id` off `id` to the first openable non-archived session
    /// (or `0` when none can be opened).
    pub fn switch_away_if_active(&mut self, id: i64) -> Vec<String> {
        let mut warnings = Vec::new();
        if self.active_id != id {
            return warnings;
        }
        self.active_id = 0;
        let candidates: Vec<i64> = self
            .metas
            .iter()
            .filter(|m| m.id != id && !m.archived)
            .map(|m| m.id)
            .collect();
        for next in candidates {
            match self.open_session(next) {
                Ok(()) => break,
                Err(error) => {
                    warnings.push(format!("打开下一会话失败: {error}"));
                }
            }
        }
        warnings
    }

    pub fn delete_session(&mut self, id: i64) -> std::io::Result<Vec<String>> {
        if !self.workspace_active {
            return Err(std::io::Error::other("no active workspace"));
        }
        Self::require_session(&self.store, id)?;
        let mut warnings = self.remove_session(id)?;
        warnings.extend(self.switch_away_if_active(id));
        Ok(warnings)
    }

    /// Errors precede the tombstone. After commit the actor must stop even
    /// when cleanup fails; callers receive those failures as warnings.
    pub(super) fn remove_session(&mut self, id: i64) -> std::io::Result<Vec<String>> {
        if self
            .handles
            .get(&id)
            .and_then(|h| h.code_mode.as_ref())
            .is_some_and(|h| h.has_unresolved_view())
        {
            return Err(std::io::Error::other(
                "Resolve or explicitly discard the Code Mode private view before deleting this session",
            ));
        }
        let mut warnings = Vec::new();
        if let Err(error) = self.store.remove(id) {
            // A cleanup operation can fail after the tombstone was committed.
            // In that case the actor must still be stopped and the active
            // session moved away; a failed tombstone read stays fail-closed.
            if !self.store.is_deleted_checked(id)? {
                return Err(error);
            }
            warnings.push(format!("会话已删除，清理失败: {error}"));
        }
        crate::browser::remove(&self.workspace_root, Some(id));
        self.handles.remove(&id);
        self.metas = self.store.list();
        // Reclaim orphaned `.husk/attachments/` files off-lock so full-history
        // scans never stall the global manager mutex (keeping recent files
        // within the grace window so unsent drafts are never disturbed).
        spawn_orphan_attachment_prune(
            self.workspace_root.clone(),
            self.store.clone(),
            std::time::Duration::from_secs(3600),
        );
        Ok(warnings)
    }

    pub fn conflict_history(&self, id: i64) -> Option<std::sync::Arc<[husk_llm::ChatMessage]>> {
        self.handles.get(&id)?.lifecycle.local_history()
    }

    /// Fork the local side of a conflict, otherwise copy persisted history.
    pub fn fork_session(&mut self, id: i64) -> std::io::Result<i64> {
        if !self.workspace_active {
            return Err(std::io::Error::other("no active workspace"));
        }
        let src = Self::require_session(&self.store, id)?;
        let hist = match self.conflict_history(id) {
            Some(local) => local.to_vec(),
            None => self
                .store
                .load_history_checked(id)?
                .ok_or_else(|| std::io::Error::other("session has no history to fork yet"))?,
        };
        let new_id = self.store.next_id()?;
        let write_fork = || -> std::io::Result<()> {
            for (row, record) in self.store.display_records(id, &hist) {
                if let Some(replay) = record? {
                    self.store.save_script_replay(new_id, row, &replay)?;
                }
            }
            let fast_mode = crate::session::read_fast_mode(&self.store, id);
            crate::session::write_fast_mode(&self.store, new_id, fast_mode)?;
            crate::orch::write(&self.store, new_id, crate::orch::read(&self.store, id))?;
            let (runs, tasks) = crate::session::history_counts(&hist);
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            self.store.commit_turn(
                &hist,
                SessionMeta {
                    id: new_id,
                    title: format!("{} · 副本", src.title),
                    preview: src.preview,
                    updated_at: now,
                    // Pins, archive and the custom-title flag stay with the source —
                    // a fork is a new conversation, not a duplicate of its placement.
                    // The fork inherits the source's meter — its first prompt
                    // re-samples the same history, so the number is a fair stand-in
                    // until that turn's real `Usage` lands.
                    usage: Some(husk_store::SessionUsage {
                        // A fork inherits context, never the source's charges.
                        session_cost: Some(husk_store::SessionCost::default()),
                        ..src.usage.unwrap_or_default()
                    }),
                    model: src.model,
                    provider: src.provider,
                    // The fork inherits the source's composer settings too — a copy
                    // should run under the same model/mode/level its source was using.
                    permission_mode: src.permission_mode,
                    execution_strategy: src.execution_strategy,
                    agent_mode: src.agent_mode,
                    thinking_level: src.thinking_level,
                    // The fork copies history, not pending intent — parked prompts
                    // stay with the source session. Run/task counts describe that
                    // copied history.
                    queued_prompts: Vec::new(),
                    runs: Some(runs),
                    tasks: Some(tasks),
                    ..Default::default()
                },
            )?;
            if !crate::profile::headless() {
                self.open_session(new_id)?;
            }
            Ok(())
        };
        if let Err(error) = write_fork() {
            let _ = self.remove_session(new_id);
            return Err(error);
        }
        Ok(new_id)
    }

    /// Whether `id` is an empty session nobody has used yet: listed, not
    /// pinned, no parked prompts, no persisted history, and no work in flight.
    /// Any doubt — a store error, a live turn, a prompt still on its way to
    /// the actor — keeps it.
    pub(super) fn is_discardable(&self, id: i64) -> bool {
        if id == 0 {
            return false;
        }
        let Some(meta) = self.store.meta(id) else {
            return false;
        };
        if !meta.is_unused_reservation() {
            return false;
        }
        if self.store.has_session_work(id).ok() != Some(false) {
            return false;
        }
        // An explicit composer preference is durable even before the first
        // prompt; switching away must not silently delete that choice.
        if crate::session::read_fast_mode(&self.store, id) != FastTier::Off
            || crate::orch::read(&self.store, id) != crate::orch::Mode::Off
        {
            return false;
        }
        match self.handles.get(&id) {
            Some(h) => {
                !h.running
                    && h.parent_approval().is_none()
                    && h.ask.pending_question().is_none()
                    && h.queue.try_lock().is_ok_and(|q| q.is_empty())
                    && h.lifecycle.idle(|| {
                        h.cmd_tx.capacity() == h.cmd_tx.max_capacity()
                            && h.steer_tx.capacity() == h.steer_tx.max_capacity()
                            && h.notices.capacity() == h.notices.max_capacity()
                    })
            }
            None => true,
        }
    }

    /// Drop an empty session being left behind, the same way `delete_session`
    /// does, but leave `active_id` to the caller.
    pub(super) fn discard_if_empty(&mut self, id: i64) {
        if !self.is_discardable(id) {
            return;
        }
        match self.remove_session(id) {
            Err(error) => tracing::warn!(%error, session=id, "empty session retained"),
            Ok(warnings) => {
                for warning in warnings {
                    tracing::warn!(%warning, session=id, "empty session cleanup failed");
                }
            }
        }
    }
}
