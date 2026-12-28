//! Boot, park and switch workspaces while preserving live actor handles.
use super::*;

impl SessionManager {
    /// Boot: open the store, resume-or-create the first session, spawn its
    /// actor + forwarder.
    /// Boot the manager + return its `(session_id, UiEvent)` receiver.
    ///
    /// The receiver is the frontend's event tap — the iced shell drains it
    /// on `Tick`, the Tauri shell forwards it into `app.emit`. It's split
    /// out (rather than held on `self`) so the frontend can move it into a
    /// forwarder thread without partially moving the manager.
    pub fn spawn(paths: AppPaths) -> std::io::Result<(Self, SessionEvents)> {
        Self::spawn_at(None, paths)
    }

    /// Boot the manager at a specific workspace root (or current directory / most recent).
    pub fn spawn_at(
        root: Option<std::path::PathBuf>,
        paths: AppPaths,
    ) -> std::io::Result<(Self, SessionEvents)> {
        Self::spawn_at_with_runtime(root, paths, None)
    }

    /// Boot with app-owned grants before resuming or creating the first actor.
    pub fn spawn_with_code_mode_runtime(
        paths: AppPaths,
        runtime: crate::code_mode::HostCodeModeConfig,
    ) -> std::io::Result<(Self, SessionEvents)> {
        Self::spawn_at_with_runtime(None, paths, Some(runtime))
    }

    pub(super) fn spawn_at_with_runtime(
        root: Option<std::path::PathBuf>,
        paths: AppPaths,
        runtime: Option<crate::code_mode::HostCodeModeConfig>,
    ) -> std::io::Result<(Self, SessionEvents)> {
        Self::boot(root, paths, runtime, true)
    }

    pub fn empty(paths: AppPaths) -> std::io::Result<Self> {
        Self::boot(None, paths, None, false).map(|(manager, _)| manager)
    }

    pub fn startup_workspace(
        eligible: impl Fn(&std::path::Path) -> bool,
    ) -> Option<std::path::PathBuf> {
        let mut recent = crate::prefs::load_recent_workspaces();
        recent.retain(|entry| crate::office::is_office_root(&entry.path) || eligible(&entry.path));
        boot_workspace(
            crate::prefs::try_load_default_preferences().as_ref(),
            &recent,
        )
    }

    pub fn initialize_profile_defaults(
        paths: &AppPaths,
        defaults: Option<&crate::prefs::DefaultPreferences>,
    ) {
        husk_context::memory::semantic::set_enabled(
            defaults.is_some_and(|p| p.memory_enabled && p.semantic_recall),
            paths.data_dir.join("models"),
        );
        if let Some(saved) = defaults {
            let mut limits = crate::sandbox_prefs::stored_limits(saved);
            limits.extra_ro_mounts = agent_skills::scanner::global_skill_roots();
            limits.extra_rw_mounts.clear();
            crate::sandbox_prefs::set(limits);
        }
    }

    pub(super) fn boot(
        root: Option<std::path::PathBuf>,
        paths: AppPaths,
        runtime: Option<crate::code_mode::HostCodeModeConfig>,
        desktop: bool,
    ) -> std::io::Result<(Self, SessionEvents)> {
        if !crate::profile::headless() {
            crate::office::init_store(paths.data_dir.clone());
        }
        let defaults = crate::prefs::try_load_default_preferences();
        // In a daemon only the profile owner sets global switches. A parallel
        // workspace boot must never publish an older policy after a save.
        if !crate::profile::headless() {
            Self::initialize_profile_defaults(&paths, defaults.as_ref());
        }
        // No explicit root → the boot workspace `default_workspace_mode`
        // asks for. Nothing to open → empty state (no cwd fallback — don't
        // silently attach the launch directory).
        let cwd = if desktop {
            root.or_else(|| {
                boot_workspace(defaults.as_ref(), &crate::prefs::load_recent_workspaces())
            })
        } else {
            root
        };
        let cfg =
            AppConfig::load(crate::profile::model_dir(&paths.config_dir), None).unwrap_or_default();
        // Only dedicated session forwarders block here. Slow shells
        // apply pressure to the per-session coalescing queues, never to
        // engine threads or to an unbounded global delta backlog.
        let (event_tx, event_rx) = tokio::sync::mpsc::channel(1024);
        let (_p, default_model, default_pname) = resolve_provider(&cfg);

        // Empty boot: inert store, no actors, no metas.
        let Some(cwd) = cwd else {
            let store = Arc::new(SessionStore::open_or_transient(
                &husk_store::app_data_dir().unwrap_or_else(|| std::path::PathBuf::from("/tmp")),
            )?);
            // No workspace yet — the settings-pane default pair is the only
            // override below config.active_* that can apply here.
            let (empty_pname, empty_model) = resolve_model_pair(
                &None,
                &None,
                defaults.as_ref(),
                &cfg.providers,
                (default_pname.clone(), default_model.clone()),
            );
            let mut mgr = Self {
                selection_epoch: 0,
                code_mode_runtime: None,
                paths: paths.clone(),
                plugins: None,
                parked_plugins: HashMap::new(),
                metas: Vec::new(),
                store,
                provider_cfg: cfg,
                config_stamp: Self::config_stamp_now(&paths.config_dir),
                handles: HashMap::new(),
                parked: HashMap::new(),
                closing: Vec::new(),
                event_tx,
                active_id: 0,
                provider_name: empty_pname,
                model_name: empty_model,
                default_provider: defaults.as_ref().and_then(|d| d.active_provider.clone()),
                default_model: defaults.as_ref().and_then(|d| d.active_model.clone()),
                subagent_model: defaults.as_ref().and_then(|d| d.subagent_pair()),
                subagent_thinking_level: defaults
                    .as_ref()
                    .and_then(|d| d.subagent_thinking_level.clone()),
                active_thinking_level: defaults.as_ref().and_then(|d| d.thinking_level.clone()),
                permission_mode: defaults
                    .as_ref()
                    .map(|d| d.permission_mode.clone())
                    .unwrap_or_else(|| crate::prefs::DEFAULT_PERMISSION_MODE.into()),
                agent_mode: defaults
                    .as_ref()
                    .map(|d| d.agent_mode.clone())
                    .unwrap_or_else(|| "build".into()),
                default_workspace_mode: defaults
                    .as_ref()
                    .map(|d| d.default_workspace_mode.clone())
                    .unwrap_or_else(|| "last".into()),
                compact_at: defaults
                    .as_ref()
                    .map(|d| d.compact_at)
                    .unwrap_or(agent_kernel::compaction::COMPACT_AT),
                approval_timeout_secs: defaults
                    .as_ref()
                    .map(|d| d.approval_timeout_secs)
                    .unwrap_or(crate::prefs::DEFAULT_APPROVAL_TIMEOUT_SECS),
                question_timeout_secs: defaults
                    .as_ref()
                    .map(|d| d.question_timeout_secs)
                    .unwrap_or(crate::prefs::DEFAULT_QUESTION_TIMEOUT_SECS),
                memory_enabled: defaults.as_ref().map(|d| d.memory_enabled).unwrap_or(true),
                memory_distill: defaults.as_ref().map(|d| d.memory_distill).unwrap_or(true),
                semantic_recall: defaults.as_ref().is_some_and(|d| d.semantic_recall),
                workspace_root: std::path::PathBuf::new(),
                workspace_active: false,
            };
            if let Some(runtime) = runtime {
                mgr.configure_code_mode_runtime(runtime);
            }
            return Ok((mgr, event_rx));
        };

        if crate::office::is_office_root(&cwd) {
            // The office dir lives under the app data dir and is created
            // lazily — create BEFORE canonicalizing so symlinked data dirs
            // (e.g. /var -> /private/var) resolve identically on first boot.
            let _ = std::fs::create_dir_all(&cwd);
        }
        let canon = cwd.canonicalize().unwrap_or_else(|_| cwd.clone());
        let store = Arc::new(SessionStore::open_or_transient(&canon)?);

        let prefs = workspace_layer(&canon, &store.load_prefs());
        crate::prefs::record_recent_workspace(&canon, prefs.project_name.clone());
        // `defaults` (loaded at the top of `spawn_at`) fills any gap the
        // workspace prefs leave. Absent file → built-ins.
        // Model resolution order: workspace's saved pair → the settings
        // pane's default pair (Agent 偏好 active_model) → the config's
        // active_provider/active_model → first provider fallback. Every
        // layer validates the provider still exists in `providers`.
        let (provider_name, model_name) = resolve_model_pair(
            &prefs.provider,
            &prefs.model,
            defaults.as_ref(),
            &cfg.providers,
            (default_pname.clone(), default_model.clone()),
        );
        let permission_mode = prefs
            .permission_mode
            .or_else(|| defaults.as_ref().map(|d| d.permission_mode.clone()))
            .unwrap_or_else(|| crate::prefs::DEFAULT_PERMISSION_MODE.into());
        let agent_mode = resolve_agent_mode(
            &canon,
            &prefs.agent_mode,
            defaults.as_ref().map(|d| &d.agent_mode),
        );
        let active_thinking_level = prefs
            .thinking_level
            .or_else(|| defaults.as_ref().and_then(|d| d.thinking_level.clone()));
        let compact_at = defaults
            .as_ref()
            .map(|d| d.compact_at)
            .unwrap_or(agent_kernel::compaction::COMPACT_AT);
        let approval_timeout_secs = defaults
            .as_ref()
            .map(|d| d.approval_timeout_secs)
            .unwrap_or(crate::prefs::DEFAULT_APPROVAL_TIMEOUT_SECS);
        let question_timeout_secs = defaults
            .as_ref()
            .map(|d| d.question_timeout_secs)
            .unwrap_or(crate::prefs::DEFAULT_QUESTION_TIMEOUT_SECS);
        let memory_enabled = defaults.as_ref().map(|d| d.memory_enabled).unwrap_or(true);
        let memory_distill = defaults.as_ref().map(|d| d.memory_distill).unwrap_or(true);
        let semantic_recall = defaults
            .as_ref()
            .map(|d| d.semantic_recall)
            .unwrap_or(false);
        let config_stamp = Self::config_stamp_now(&paths.config_dir);
        let mut mgr = Self {
            selection_epoch: 0,
            code_mode_runtime: None,
            plugins: desktop.then(|| WorkspacePlugins::start(&canon, &paths)),
            parked_plugins: HashMap::new(),
            paths,
            metas: store.list(),
            store,
            provider_cfg: cfg,
            config_stamp,
            handles: HashMap::new(),
            parked: HashMap::new(),
            closing: Vec::new(),
            event_tx,
            active_id: 0,
            provider_name,
            model_name,
            default_provider: defaults.as_ref().and_then(|d| d.active_provider.clone()),
            default_model: defaults.as_ref().and_then(|d| d.active_model.clone()),
            subagent_model: defaults.as_ref().and_then(|d| d.subagent_pair()),
            subagent_thinking_level: defaults
                .as_ref()
                .and_then(|d| d.subagent_thinking_level.clone()),
            active_thinking_level,
            permission_mode,
            agent_mode,
            default_workspace_mode: defaults
                .as_ref()
                .map(|d| d.default_workspace_mode.clone())
                .unwrap_or_else(|| "last".into()),
            compact_at,
            approval_timeout_secs,
            question_timeout_secs,
            memory_enabled,
            memory_distill,
            semantic_recall,
            workspace_root: canon,
            workspace_active: true,
        };

        if let Some(runtime) = runtime {
            mgr.configure_code_mode_runtime(runtime);
        }
        // Background cores have no selected tab. Only an explicit desktop
        // attachment may launch an actor; editor-only starts stay inert.
        if !desktop {
            return Ok((mgr, event_rx));
        }
        // Resume the session the user last had open; fall back to the
        // most recent when it no longer exists, or start fresh.
        let first = mgr
            .store
            .last_active()
            .filter(|id| mgr.metas.iter().any(|m| m.id == *id))
            .or_else(|| mgr.metas.iter().find(|m| !m.archived).map(|m| m.id));
        match first {
            Some(id) => mgr.open_session(id)?,
            // Auto-create only for a workspace that has NEVER had a session —
            // one the user emptied by deleting them all stays empty until
            // they make a new one themselves.
            None => {
                if !mgr.store.ever_used() {
                    mgr.new_session()?;
                }
            }
        }
        Ok((mgr, event_rx))
    }

    fn park_for_switch(&mut self, canon: std::path::PathBuf) {
        // Park the outgoing workspace's handles keyed by its canonical
        // root — its actors keep running their turns (events stay tagged
        // with that root) and their command/approval endpoints stay live,
        // so switching back reconnects the still-running session instead
        // of respawning from the last snapshot. `handles.clear()` here
        // used to orphan every actor mid-turn: the stream kept flowing
        // but cancel/steer/approve became unreachable forever.
        let was_active = std::mem::replace(&mut self.workspace_active, true);
        crate::browser::deactivate(&self.workspace_root, self.active_id);
        let old_root = std::mem::replace(&mut self.workspace_root, canon);
        if old_root != self.workspace_root {
            if let Some(h) = self.active() {
                h.lifecycle.park();
            }
        }
        let old_handles = std::mem::take(&mut self.handles);
        if was_active && !old_handles.is_empty() {
            self.parked
                .insert(old_root.to_string_lossy().into_owned(), old_handles);
            if let Some(runtime) = self.plugins.take() {
                self.parked_plugins.insert(old_root, runtime);
            }
        }
    }

    /// Return to the coding welcome page without closing live office sessions.
    pub fn leave_office(&mut self) -> std::io::Result<()> {
        if !self.workspace_active {
            return Ok(());
        }
        if !crate::office::is_office_root(&self.workspace_root) {
            return Err(std::io::Error::other("当前工作区已切换"));
        }
        self.discard_if_empty(self.active_id);
        self.park_for_switch(std::path::PathBuf::new());
        self.workspace_active = false;
        self.active_id = 0;
        self.metas.clear();
        self.plugins = None;
        self.agent_mode = "build".into();
        Ok(())
    }

    /// Switch to another workspace directory: opens that workspace's session store,
    /// sets active workspace, records in recents, and loads or creates its session.
    pub fn switch_workspace(&mut self, new_root: std::path::PathBuf) -> std::io::Result<()> {
        // The office pseudo-workspace lives under the app data dir and is
        // created lazily on first entry — canonicalize + the workspace
        // scan need a real directory.
        if crate::office::is_office_root(&new_root) {
            let _ = std::fs::create_dir_all(&new_root);
        }
        let canon = new_root.canonicalize().unwrap_or_else(|_| new_root.clone());
        self.closing.retain(|(_, lifecycle)| lifecycle.closing());
        if self.closing.iter().any(|(root, _)| root == &canon) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::WouldBlock,
                "工作区仍在关闭，请稍后再打开",
            ));
        }
        let store = Arc::new(SessionStore::open(&canon)?);
        let mut metas = store.list();
        let first = store
            .last_active()
            .filter(|id| metas.iter().any(|m| m.id == *id && !m.archived))
            .or_else(|| metas.iter().find(|m| !m.archived).map(|m| m.id));
        let first = match first {
            Some(id) => {
                let handle = if canon == self.workspace_root {
                    self.handles.get(&id)
                } else {
                    self.parked
                        .get(canon.to_string_lossy().as_ref())
                        .and_then(|handles| handles.get(&id))
                };
                let history = Self::prepare_selection(&store, id, handle)?;
                Some((id, history))
            }
            None if !store.ever_used() => {
                let id = Self::create_session(&store)?;
                metas = store.list();
                Some((id, None))
            }
            None => None,
        };
        let prefs = workspace_layer(&canon, &store.load_prefs());
        let defaults = crate::prefs::try_load_default_preferences();
        let (_p, default_model, default_pname) = resolve_provider(&self.provider_cfg);
        // Same chain as spawn: workspace pair → Agent 偏好 default →
        // config active_* → first provider.
        let (provider_name, model_name) = resolve_model_pair(
            &prefs.provider,
            &prefs.model,
            defaults.as_ref(),
            &self.provider_cfg.providers,
            (default_pname, default_model),
        );
        self.default_provider = defaults.as_ref().and_then(|d| d.active_provider.clone());
        self.default_model = defaults.as_ref().and_then(|d| d.active_model.clone());
        self.permission_mode = prefs
            .permission_mode
            .or_else(|| defaults.as_ref().map(|d| d.permission_mode.clone()))
            .unwrap_or_else(|| crate::prefs::DEFAULT_PERMISSION_MODE.into());
        self.agent_mode = resolve_agent_mode(
            &canon,
            &prefs.agent_mode,
            defaults.as_ref().map(|d| &d.agent_mode),
        );
        self.active_thinking_level = prefs
            .thinking_level
            .or_else(|| defaults.and_then(|d| d.thinking_level));
        self.provider_name = provider_name;
        self.model_name = model_name;

        // Leaving the outgoing workspace: its empty active session goes now,
        // while `self.store` and `self.handles` still belong to it.
        if canon != self.workspace_root {
            self.discard_if_empty(self.active_id);
        }

        self.park_for_switch(canon);
        self.plugins = Some(match self.parked_plugins.remove(&self.workspace_root) {
            Some(runtime) => {
                // Global configuration may have changed while this workspace was parked.
                runtime.refresh_in_background();
                runtime
            }
            None => WorkspacePlugins::start(&self.workspace_root, &self.paths),
        });
        self.handles = self
            .parked
            .remove(&self.workspace_root.to_string_lossy().into_owned())
            .unwrap_or_default();
        self.store = store;
        self.metas = metas;
        self.active_id = 0;
        crate::prefs::record_recent_workspace(&self.workspace_root, prefs.project_name);

        if let Some((id, history)) = first {
            self.activate_session(id, history);
        }
        spawn_orphan_attachment_prune(
            self.workspace_root.clone(),
            self.store.clone(),
            std::time::Duration::from_secs(24 * 3600),
        );
        Ok(())
    }

    pub fn workspace_name(&self) -> String {
        if !self.workspace_active {
            return String::new();
        }
        project_name(&self.workspace_root, self.store.load_prefs().project_name)
    }

    /// List recent workspaces from the persistent recent_workspaces store.
    pub fn recent_workspaces(&self) -> Vec<crate::prefs::RecentWorkspace> {
        crate::prefs::load_recent_workspaces()
    }

    /// Drop a project from recents and tear down its actors (parked or
    /// active — a running turn is aborted). Session files stay on disk:
    /// reopening the folder restores history. Returns true when the ACTIVE
    /// workspace went away.
    pub fn remove_workspace(&mut self, root: &str) -> bool {
        let canon = std::path::Path::new(root)
            .canonicalize()
            .unwrap_or_else(|_| std::path::PathBuf::from(root));
        // The office pseudo-workspace is built-in — it can't be removed
        // from recents or torn down; its sessions live under its own
        // `office` namespace.
        if crate::office::is_office_root(&canon) {
            return false;
        }
        let key = canon.to_string_lossy().into_owned();
        crate::browser::remove(&canon, None);
        self.parked_plugins.remove(&canon);
        if let Some(handles) = self.parked.remove(&key) {
            self.close_workspace(&canon, handles);
        }
        crate::prefs::remove_recent_workspace(&canon);
        // The workspace's Serena server (if any) goes with it — a closed
        // project should not keep an indexed child process around.
        agent_tools_serena::shutdown(&canon);

        let active_canon = self
            .workspace_root
            .canonicalize()
            .unwrap_or_else(|_| self.workspace_root.clone());
        let was_active = self.workspace_active && active_canon == canon;
        if was_active {
            self.discard_if_empty(self.active_id);
            let handles = std::mem::take(&mut self.handles);
            self.close_workspace(&canon, handles);
            self.metas.clear();
            self.active_id = 0;
            self.workspace_active = false;
            self.plugins = None;
        }
        was_active
    }

    fn close_workspace(&mut self, root: &std::path::Path, handles: HashMap<i64, SessionHandle>) {
        self.closing.retain(|(_, lifecycle)| lifecycle.closing());
        for handle in handles.into_values() {
            let lifecycle = handle.lifecycle.clone();
            drop(handle);
            if lifecycle.closing() {
                self.closing.push((root.to_owned(), lifecycle));
            }
        }
    }
}
