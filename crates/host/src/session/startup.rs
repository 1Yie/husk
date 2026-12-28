//! Create a new actor or restore one with the same tools, permissions and event channels.
use super::*;

impl SessionActor {
    /// Boot a session: capture opening Git status → render instructions →
    /// return the actor plus the UI channel endpoints.
    pub fn spawn(
        cfg: SessionConfig,
    ) -> (
        Self,
        agent_kernel::channels::UiChannels<crate::command::UiCommand>,
    ) {
        Self::spawn_inner(cfg, None, 0, true)
    }

    /// Fresh session with a caller-assigned id (the SessionManager allocates
    /// ids via `SessionStore::next_id` so persistence + sidebar agree).
    pub fn spawn_with_id(
        cfg: SessionConfig,
        session_id: i64,
    ) -> (
        Self,
        agent_kernel::channels::UiChannels<crate::command::UiCommand>,
    ) {
        Self::spawn_inner(cfg, None, session_id, true)
    }

    /// Fresh session with explicit `officecli` runtime availability.
    pub fn spawn_with_id_and_office_cli(
        cfg: SessionConfig,
        session_id: i64,
        office_cli_available: bool,
    ) -> (
        Self,
        agent_kernel::channels::UiChannels<crate::command::UiCommand>,
    ) {
        Self::spawn_inner(cfg, None, session_id, office_cli_available)
    }

    /// Resume a persisted session — `history` is the prior `Vec<ChatMessage>`
    /// snapshot; the LLM context is exactly what the session left behind.
    /// `session_id` reuses the persisted id so the store/app keep tracking it.
    pub fn resume(
        cfg: SessionConfig,
        session_id: i64,
        history: Vec<ChatMessage>,
    ) -> (
        Self,
        agent_kernel::channels::UiChannels<crate::command::UiCommand>,
    ) {
        Self::resume_with_office_cli(cfg, session_id, history, true)
    }

    /// Resume a persisted session with explicit `officecli` runtime availability.
    pub fn resume_with_office_cli(
        cfg: SessionConfig,
        session_id: i64,
        history: Vec<ChatMessage>,
        office_cli_available: bool,
    ) -> (
        Self,
        agent_kernel::channels::UiChannels<crate::command::UiCommand>,
    ) {
        Self::spawn_inner(
            cfg,
            Some(ResumeHistory::new(history)),
            session_id,
            office_cli_available,
        )
    }
}

/// Bind the original revision to the repaired history. Cold opens compare
/// that same revision after setup and again on the actor's first write.
pub(crate) struct ResumeHistory {
    messages: Vec<ChatMessage>,
    revision: u64,
}

impl ResumeHistory {
    pub(crate) fn revision(&self) -> u64 {
        self.revision
    }

    pub(crate) fn new(mut history: Vec<ChatMessage>) -> Self {
        // Hash the bytes read from disk before repairing them. A repair
        // must not look like a write from a competing window.
        let revision = husk_store::SessionStore::history_revision_of(&history);

        // Repair message structure without reinterpreting assistant prose.
        for m in &mut history {
            crate::checkpoint::archive_message(m);
            if m.role == husk_llm::types::Role::Assistant
                && m.content
                    .as_ref()
                    .is_some_and(|text| text.trim().is_empty())
            {
                m.content = None;
            }
        }
        let mut known_call_ids = std::collections::HashSet::new();
        // Strip dangling `tool_calls` entries — a call whose output never
        //    landed (a malformed call skipped before the pairing fix, a
        //    crash mid-dispatch, a hand-edited snapshot) replays on strict
        //    backends as `function_call` with no `function_call_output` →
        //    deepseek rejects every later request with `No tool output
        //    found for tool call …`. Dropping the entry also orphan-drops
        //    nothing: outputs of *kept* calls are untouched below.
        let output_ids: std::collections::HashSet<String> = history
            .iter()
            .filter(|m| m.role == husk_llm::types::Role::Tool)
            .filter_map(|m| m.tool_call_id.clone())
            .collect();
        for m in &mut history {
            if m.role == husk_llm::types::Role::Assistant {
                if let Some(calls) = &mut m.tool_calls {
                    calls.retain(|c| output_ids.contains(&c.id));
                    if calls.is_empty() {
                        m.tool_calls = None;
                    }
                }
            }
        }
        history.retain(|m| {
            match m.role {
                husk_llm::types::Role::Assistant => {
                    for c in m.tool_calls.iter().flatten() {
                        known_call_ids.insert(c.id.clone());
                    }
                    // A crash may leave a reasoning-only streamed draft.
                    m.content.is_some()
                        || m.tool_calls.is_some()
                        || m.reasoning.as_ref().is_some_and(|s| !s.is_empty())
                }
                husk_llm::types::Role::Tool => m
                    .tool_call_id
                    .as_ref()
                    .map(|id| known_call_ids.contains(id))
                    .unwrap_or(false),
                _ => true,
            }
        });
        Self {
            messages: history,
            revision,
        }
    }
}

impl SessionActor {
    /// Shared spawn path. Refresh the host prompt when resuming prior history.
    /// Fresh sessions may supply id 0 until the store assigns an id.
    pub(crate) fn spawn_inner(
        cfg: SessionConfig,
        prior_history: Option<ResumeHistory>,
        session_id: i64,
        office_cli_available: bool,
    ) -> (
        Self,
        agent_kernel::channels::UiChannels<crate::command::UiCommand>,
    ) {
        let mut channels = ui_channels();
        // One conversation, one routing key: everything this session builds —
        // foreground, fallback chain, background, children — advertises the
        // same identity, so a rebuild never cold-starts the provider cache.
        let conversation = conversation_key(session_id, &cfg.workspace_root);
        // Side traffic (the post-turn distiller, prompt-cache warming) runs on
        // its own provider instance — see `unobserved_provider_from`. It holds
        // no usage observer, so it can never move the foreground turn's
        // cache-write counter.
        let background_provider =
            unobserved_provider(&cfg, &conversation).unwrap_or_else(|| cfg.provider.clone());

        let mut dirty = Vec::new();
        let mut prompt =
            prompt::SessionPrompt::new(&cfg.workspace_root, cfg.track_dirty.then_some(&mut dirty));
        let system_prompt = prompt.render(&cfg.workspace_root, &cfg.paths);
        let memory = cfg
            .memory_enabled
            .then(|| open_memory_store(&cfg.workspace_root))
            .flatten()
            .map(Arc::new);
        let (mut history, mut history_revision) = prior_history
            .map(|h| (h.messages, h.revision))
            .unwrap_or_default();
        strip_memory_history(&mut history);
        match history.first_mut() {
            Some(sys) if sys.role == husk_llm::Role::System && sys.notice.is_none() => {
                let resumed = resume_prompt(
                    sys.content.as_deref().unwrap_or_default(),
                    system_prompt,
                    &cfg.workspace_root,
                    &cfg.paths,
                );
                if !prompt.owns(&resumed) {
                    prompt.remember_tail(
                        &resumed,
                        prompt_tail_start(&resumed).unwrap_or(resumed.len()),
                    );
                }
                sys.content = Some(resumed);
            }
            _ => history.insert(0, ChatMessage::system(system_prompt)),
        }

        // Session persistence — the provider boundary also checkpoints the
        // current round and streamed draft before the whole turn completes.
        let store = match husk_store::SessionStore::open(&cfg.workspace_root) {
            Ok(store) => Some(Arc::new(store)),
            Err(error) => {
                let _ = channels.event_tx.send(UiEvent::SystemMessage(format!(
                    "会话存储不可用: {error}；todo 与历史持久化暂不可用，修复后重新打开会话"
                )));
                None
            }
        };
        if let Some(warning) = husk_store::session_storage_warning() {
            let _ = channels.event_tx.send(UiEvent::SystemMessage(warning));
        }
        // Linked workspaces — this session's reach beyond its own root. Read
        // through the workspace's hub so the prompt and the tool context agree
        // from the first call, and so a grant another window makes while this
        // session is starting is already in it. The hub is what every later
        // grant goes through, whichever side of the app asked for it.
        let links = crate::links::hub_for(&cfg.workspace_root);
        let linked_roots = Arc::new(agent_capabilities::LinkedRoots::default());
        linked_roots.set(links.effective());
        // The distiller and the spend it records are both built here: the
        // recorder needs the store handle, which exists only from this point.
        let distill_ctx = DistillCtx {
            provider: background_provider.clone(),
            model: cfg.model.clone(),
            params: cfg.model_params.clone().unwrap_or_default(),
        };
        let distill_record: Option<DistillRecorder> = store.as_ref().map(|s| {
            let store = s.clone();
            std::sync::Arc::new(move |prompt: u32, completion: u32| {
                // The journal write is blocking file IO, and this runs on the
                // task streaming the distillation: keep it off that worker, or
                // a slow disk holds the memory pass open.
                let store = store.clone();
                let write = move || {
                    let _ = store.add_distill_usage(session_id, prompt, completion);
                };
                match tokio::runtime::Handle::try_current() {
                    Ok(rt) => {
                        // Deliberately dropped: the write is fire-and-forget,
                        // and awaiting it would hold the distillation task.
                        drop(rt.spawn_blocking(write));
                    }
                    // No runtime to hand it to — a bare store test. There is no
                    // async worker here for the write to stall.
                    Err(_) => write(),
                }
            }) as DistillRecorder
        });
        let distiller = build_distiller(
            memory.as_ref(),
            cfg.memory_distill,
            &distill_ctx,
            distill_record.clone(),
        );
        // Forks/importers may supply prior history before any journal exists.
        // Existing journals still compare against the supplied revision, so
        // a concurrently updated persisted session cannot be overwritten.
        if history_revision != 0
            && store
                .as_ref()
                .is_some_and(|s| s.has_history(session_id).ok() == Some(false))
        {
            history_revision = 0;
        }

        let checkpoint = store.as_ref().map(|store| {
            let (forward, receiver) = agent_kernel::channels::UiSink::channel();
            let events = std::mem::replace(&mut channels.event_rx, receiver);
            TurnCheckpoint::new(
                store.clone(),
                history_revision,
                channels.event_tx.clone(),
                events,
                forward,
            )
        });

        // Cooperative cancel flag — hoisted above `ToolCtx` so delegated
        // subagents inherit it (a user cancel tears down in-flight child
        // runs instead of orphaning them).
        let cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
        // Background children outlive the turn that started them, and `cancel`
        // above is cleared at every turn start — so they run on this second flag,
        // which only the session's stop action raises.
        let background_cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
        // Engine steering channel — created before the tool context so the
        // background-job notifier can hold a sender from birth.
        let (steer_tx, steer_rx) = mpsc::channel::<String>(32);
        // Host notices (a background job finishing) get their own channel: a
        // notice carries no user intent, so the engine appends it as a system
        // row instead of a user steer — otherwise untrusted job output would
        // pose as the user's words and pollute the turn's steering record.
        let (notice_tx, notice_rx) = mpsc::channel::<String>(32);
        let (mut registry, mut child_full) = base_registries();
        if cfg.agent_mode == "office" {
            child_full = office_registry(&child_full, office_cli_available);
        }
        // Subagent registries: a child never carries `delegate` (recursion
        // guard) or `HumanInteraction` tools (nobody can answer a child's
        // question — deny at the policy layer, not just via missing ui_tx);
        // `readonly` children drop every non-readonly tool too.
        //
        // Children may observe the desktop, never send input. Only the
        // parent registry gets the exclusive input wrapper below.
        let child_ro = child_full.readonly_only();
        let mut tool_ctx = ToolCtx::new()
            .with_workspace(&cfg.workspace_root)
            .with_session(session_id);
        if !crate::profile::headless() {
            tool_ctx = tool_ctx
                .with_desktop(agent_computer::detect_backend())
                .with_ui_backend(agent_computer::ui::detect_backend());
        }
        // The handle the prompt was rendered from. It is `insert_shared`, so a
        // delegated child reaches the same roots, and a later grant lands in
        // every context at once — they share the `Arc`.
        tool_ctx.install_linked_roots(linked_roots.clone());
        links.install(&mut tool_ctx);
        // This actor's handle is what the hub refreshes on every grant; the
        // notice channel is how the model hears about one it did not make.
        links.register(session_id, &linked_roots, &notice_tx);
        // The todo list persists beside this session's history. A session with
        // no store (the db failed to open) gets the kernel's in-memory list.
        if let Some(store) = store.clone() {
            crate::todo_store::SessionTodoStorage::new(store, session_id, &cfg.workspace_root)
                .install(&mut tool_ctx);
        }
        // This context's own goal/plan contract pair — the coding crate owns
        // the controller types, so installation is an explicit host step now.
        husk_coding::install_contract(&mut tool_ctx);
        // File-write tracking for undo and the files-changed list: the file tools
        // report applied writes through the observer installed here; the kernel
        // engine never sees a tracker.
        // `AllDirty` seeds the tracker with git-dirty files so a dirty-tree
        // warning can precede the first prompt.
        let hunks = WriteTracker::new(if cfg.track_dirty {
            TrackingMode::AllDirty
        } else {
            TrackingMode::AgentOnly
        });
        for line in dirty {
            // Porcelain XY + space. Leading/trailing spaces can belong to the path.
            if let Some(path) = line.get(3..).filter(|p| !p.is_empty()) {
                hunks.lock().mark_dirty_at_start(PathBuf::from(path));
            }
        }

        hunks.install(&mut tool_ctx);
        tool_ctx
            .ext
            .insert(Arc::new(agent_kernel::tools::batch::BatchProcessPolicy(
                batch_query,
            )));
        let observations = husk_coding::observe::ObservationLedger::install(&mut tool_ctx);
        tool_ctx.cancel = Some(cancel.clone());
        // The host's sandbox: the detected backend behind the live master switch.
        // Installed here, not in `ToolCtx::new`, so a context built elsewhere
        // (an SSH worker, a test) has no local sandbox unless it asks for one.
        let detected = crate::sandbox_prefs::detected();
        tool_ctx.install_paths(cfg.paths.clone());
        tool_ctx.ext.insert_shared(Arc::new(
            agent_tools_computer::screenshot::ScreenshotFiles::default(),
        ));
        crate::sandbox_prefs::install(&mut tool_ctx, detected, &cfg.paths);
        if let Some(cli) = crate::office::bundled_cli() {
            tool_ctx.ext.insert_shared(Arc::new(cli));
        }
        // Background services belong to this session: its `service` tool lists
        // and stops only its own, and they are killed when the session drops.
        agent_tools_shell::services::install_registry(&mut tool_ctx);
        // Prepared Serena calls keep one MCP server for this session's lease
        // and authorization. The registry is shared with delegated children.
        agent_tools_serena::install_registry(&mut tool_ctx);
        // Background jobs share that lifetime. A finished job pushes a notice
        // into the engine's notice channel (delivered between tool calls, or
        // at the next turn when the session is idle). The UI learns of it
        // from the job list (`husk:bg_jobs`, fed in `run()`), not from the
        // notice. The sink is installed per *context* on purpose: a delegated
        // child inherits the registry (this session can see and stop its
        // jobs) but not the sink, so a child's job never reports here.
        let bg_jobs = agent_tools_shell::bg::install_registry(&mut tool_ctx);
        let bg_restored: BgRestored = Arc::new(std::sync::Mutex::new(
            store
                .as_ref()
                .and_then(|s| s.load_bg_jobs(session_id))
                .map(restored_bg_jobs)
                .unwrap_or_default(),
        ));
        // An idle session wakes on a notice instead of holding it until the
        // next prompt — a finished build must reach the model on its own. The
        // notice goes first: whenever the wake lands, the text is already on
        // the channel for the actor to take.
        let (wake_tx, wake_rx) = mpsc::channel::<()>(1);
        // Detached children report through the same channel and wake as bg jobs,
        // so one shared hook serves both installs.
        {
            let notice = notice_tx.clone();
            let ui = channels.event_tx.clone();
            let wake = wake_tx.clone();
            // Said once per run of overflow, not once per lost notice: a burst
            // of finishes would otherwise print the same line a dozen times.
            let overflow_told = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            let notify: Arc<dyn Fn(String) -> bool + Send + Sync> = Arc::new(move |text| {
                // A full channel is 32 unread notices — tell the user rather
                // than lose the report silently; the job list still shows it.
                let sent = notice.try_send(text).is_ok();
                if !sent {
                    if !overflow_told.swap(true, std::sync::atomic::Ordering::Relaxed) {
                        let _ = ui.send(UiEvent::SystemMessage(
                            "后台任务的完成通知过多，部分未送达模型".into(),
                        ));
                    }
                } else {
                    // The channel drained in between — a later overflow is news.
                    overflow_told.store(false, std::sync::atomic::Ordering::Relaxed);
                }
                // One pending wake is enough: the actor drains the channel.
                let _ = wake.try_send(());
                sent
            });
            let bg_notify = notify.clone();
            agent_tools_shell::bg::install_notifier(&mut tool_ctx, move |text| {
                bg_notify(text);
            });
            let child_notify = notify.clone();
            agent_kernel::tools::delegate::install_child_notifier(&mut tool_ctx, move |text| {
                child_notify(text)
            });
        }
        agent_kernel::tools::delegate::install_background_cancel(
            &mut tool_ctx,
            background_cancel.clone(),
        );
        let memory_handle = husk_coding::remember::MemoryHandle::default();
        memory_handle.set(memory.clone());
        memory_handle.install(&mut tool_ctx);
        // The child route starts from the session's own settings and is
        // rewritten by `apply_model_switch`, so children follow a hot-swap.
        // `child_base` is the parent's own model; the shared route widens it to
        // every configured provider and applies the subagent default on top.
        let mut child_base = agent_kernel::tools::delegate::ChildRoute {
            provider: background_provider.clone(),
            model: cfg.model.clone(),
            temperature: cfg.temperature,
            context_window: cfg.context_window.unwrap_or(256_000) as usize,
            thinking_level: cfg.thinking_level.clone(),
            thinking_level_map: cfg.thinking_level_map.clone(),
            model_params: cfg.model_params.clone().unwrap_or_default(),
            model_input: cfg.model_input.clone(),
            models: std::collections::HashMap::new(),
        };
        // Every frontend spawns through here, so the stored default is read
        // once at birth; `SetSubagentModel` carries later changes.
        let subagent_defaults = crate::prefs::try_load_default_preferences();
        let subagent_model = subagent_defaults.as_ref().and_then(|d| d.subagent_pair());
        let subagent_thinking = subagent_defaults
            .as_ref()
            .and_then(|d| d.subagent_thinking_level.clone());
        let child_route = Arc::new(std::sync::RwLock::new(routed_child(
            &child_base,
            &cfg.paths.config_dir,
            &cfg.provider_name,
            subagent_model.as_ref(),
            subagent_thinking.as_deref(),
            &conversation,
        )));
        // Child ids are persisted — in transcript file names and in this session's
        // log — and the counter restarts with each process. Starting past every
        // transcript on disk keeps a new child from reusing an id an old one owns.
        let max_child_id = crate::subagents::transcript_dirs(&cfg.workspace_root, &cfg.paths)
            .into_iter()
            .map(|dir| crate::subagents::max_child_id(&dir))
            .max()
            .unwrap_or_default();
        agent_kernel::tools::delegate::reserve_child_ids(max_child_id);
        // One gate for the session and every child it spawns: a child is
        // bounded by the mode and rules the user set here, and a switch made
        // mid-run reaches the children already out.
        // On a downgrade an unsupported saved mode must not silently revert
        // to interactive default. The UI reports the actual fallback gate.
        let permission_mode = crate::prefs::parse_permission_mode(&cfg.permission_mode)
            .map(|m| m.as_str())
            .unwrap_or("dontAsk");
        let permissions = Arc::new(std::sync::RwLock::new(
            agent_kernel::permissions::PermissionGate::from_mode_str(permission_mode).with_policy(
                "computer",
                Arc::new(husk_coding::computer_policy::ComputerPolicy),
            ),
        ));
        tool_ctx.install_subagent(
            agent_kernel::tools::delegate::SubagentSpawner::new(
                child_route.clone(),
                Arc::new(child_full),
                Arc::new(child_ro),
            )
            .with_policy(husk_coding::policy::coding_policy_factory())
            .with_host(Arc::new(crate::subagents::HuskSubagents))
            .with_scoped_services(Arc::new(crate::code_mode::scoped_child_services))
            // A child runs under this session's gate, and an escalation it hits
            // is answered by the person reading this stream.
            .with_parent_gate(permissions.clone())
            .with_child_approvals(true),
        );
        // `ask_question` emits its card through the session's event channel;
        // fan-out tools (batch items) emit ToolCallStarted/Finished on ui_tx.
        let ask_channel = Arc::new(agent_kernel::tools::registry::AskChannel::new(Some(
            channels.event_tx.clone(),
        )));
        // A card nobody answers must not strand the turn forever — the user
        // picks the bound in settings, and zero means "wait for me".
        if let Some(timeout) = cfg.question_timeout {
            ask_channel.set_timeout(timeout);
        }
        tool_ctx.install_ask(ask_channel);
        tool_ctx.install_ui(channels.event_tx.clone());
        crate::control::install(&mut tool_ctx);
        let desktop = crate::desktop::DesktopSession::install(
            |spec| registry.register(spec),
            crate::session_manager::Controlled::new(
                tool_ctx.child_owner().expect("session spawner installed"),
                cancel.clone(),
                permissions.clone(),
                channels.event_tx.clone(),
            ),
        );
        let lifecycle = Arc::new(Lifecycle::default());
        if crate::profile::headless() {
            lifecycle.devices.locate_images(&cfg.paths.data_dir);
            crate::device::install(
                lifecycle.devices.clone(),
                checkpoint.clone(),
                &mut registry,
                &mut tool_ctx,
                permissions.clone(),
            );
        } else {
            // Embedded actors have a native backend. Listing tools must
            // not claim an environment on an undecided foreground turn.
            let scope = tool_ctx
                .ext
                .get::<husk_device::control::ControlScope>()
                .expect("session control scope");
            tool_ctx
                .ext
                .insert(Arc::new(husk_coding::policy::DesktopAvailable(Box::new(
                    move || scope.check("computer", false).is_ok(),
                ))));
            crate::browser::install(&mut registry, &mut tool_ctx, session_id);
        }
        let ctx = Arc::new(tool_ctx);
        let registry = Arc::new(registry);
        let warming = husk_llm::WarmingControl::default();
        // Warming replays requests on its own schedule: same rule as the
        // distiller — the replays must not share the session's usage observer,
        // while the turn itself still reports through it.
        let warmed = warmed_provider(
            cfg.provider.clone(),
            background_provider.clone(),
            &cfg.model,
            resolved_model(&cfg).as_ref(),
            &warming,
        );
        let mut engine = Engine::new(
            cfg.provider.clone(),
            registry.clone(),
            ctx.clone(),
            cfg.model.clone(),
            cfg.temperature,
        );
        {
            let ws_root = cfg.workspace_root.clone();
            let linked = linked_roots.clone();
            engine.set_attachment_scope(Arc::new(move |path| {
                let Ok(canon) = path.canonicalize() else {
                    return false;
                };
                if !canon.is_file() {
                    return false;
                }
                let ws = ws_root.canonicalize().unwrap_or_else(|_| ws_root.clone());
                if canon.starts_with(&ws) {
                    return true;
                }
                linked.snapshot().iter().any(|r| {
                    let base = r.path.canonicalize().unwrap_or_else(|_| r.path.clone());
                    canon.starts_with(&base)
                })
            }));
        }
        // No round cap. A single message can legitimately need hundreds of
        // tool round-trips — a repo-wide refactor, a review that reads forty
        // files, a fix that edits ten and re-runs the suite after each. The
        // kernel's limit ended that kind of turn by taking the tools away and
        // asking the model to summarize what it had so far, which for a coding
        // task means stopping mid-edit.
        //
        // What actually bounds a turn here, and bounds it honestly: the user's
        // cancel, the context window (the per-round sanitize/compaction pass
        // owns that), and the wake-up budget on the unattended paths. A count
        // of round-trips is not a signal that the agent is going wrong — a
        // loop that repeats the same call with the same arguments is, and that
        // is a different check.
        engine.set_max_tool_rounds(usize::MAX);
        let coding_policy = husk_coding::policy::CodingPolicy::from_ctx(&ctx);
        debug_assert!(
            coding_policy.has_contract(),
            "install_contract must run on the ToolCtx before the coding policy is built"
        );
        engine.set_policy(Box::new(coding_policy));
        // Mode table — the host's mapping from a mode id to the registry that
        // id dispatches against. The engine carries no mode names; these are
        // the coding product's (mirroring `mode::AgentMode`).
        //
        // Plan mode = readonly set + the `submit_plan` contract — the model
        // declares its deliverable as structured data, not prose.
        let mut plan_reg = registry
            .readonly_only()
            .filtered(|s| !s.name.starts_with("browser_") && !husk_device::allowed(false, s.name));
        plan_reg.register(husk_coding::plan::spec_submit());
        engine.add_mode(agent_kernel::engine::ModeEntry {
            id: husk_coding::MODE_PLAN.into(),
            registry: Arc::new(plan_reg),
            allow_plugins: false,
        });
        // Goal mode = full set + the completion contract — the model
        // declares `goal_complete`/`goal_blocked` to end its run.
        let mut goal_reg = (*registry).clone();
        goal_reg.register(husk_coding::goal::spec_complete());
        goal_reg.register(husk_coding::goal::spec_blocked());
        engine.add_mode(agent_kernel::engine::ModeEntry {
            id: husk_coding::MODE_GOAL.into(),
            registry: Arc::new(goal_reg),
            allow_plugins: true,
        });
        // Office mode = general workspace/web/shell/browser set (minus pure
        // code-repo tools) + `office_*` document tools when `officecli` is
        // available + asset tools (`image_search`, `web_download`, `view_image`).
        let office_reg = office_registry(&registry, office_cli_available);
        engine.add_mode(agent_kernel::engine::ModeEntry {
            id: "office".into(),
            registry: Arc::new(office_reg),
            allow_plugins: true,
        });
        engine.set_permissions_shared(permissions.clone());
        engine.set_agent_mode(cfg.agent_mode.clone());
        engine.set_thinking_level_map(cfg.thinking_level_map.clone());
        engine.set_model_thinking_level(cfg.thinking_level.clone());
        child_base.thinking_level = engine.thinking_level();
        if subagent_thinking
            .as_deref()
            .is_none_or(|s| s.trim().is_empty())
        {
            child_route
                .write()
                .expect("child route lock poisoned")
                .thinking_level = child_base.thinking_level.clone();
        }
        engine.set_context_window(cfg.context_window.unwrap_or(256_000) as usize);
        engine.set_compact_at(
            cfg.compact_at
                .unwrap_or(agent_kernel::compaction::COMPACT_AT),
        );
        // Same rule for an approval card: a session left waiting on one must
        // end its turn instead of hanging, unless the user chose "永不".
        if let Some(timeout) = cfg.approval_timeout {
            engine.set_approval_timeout(timeout);
        }
        engine.set_model_input(cfg.model_input.clone());
        engine.set_model_params(cfg.model_params.clone().unwrap_or_default());
        if let Some(handle) = cfg.plugins.clone() {
            engine.set_plugins(crate::plugins::router_handle(handle));
        }
        let ask_channel = engine.ask_channel();
        let permissions_slot = engine.permissions_writer();
        let thinking_slot = engine.thinking_level_shared();
        let live_context = crate::live_context::LiveContext::new(
            &cfg.workspace_root,
            engine.agent_mode_writer(),
            permissions_slot.clone(),
            linked_roots.clone(),
            engine.context_window(),
        );
        live_context.attach_memory(memory_handle.clone());
        live_context.set_image_input(
            cfg.model_input
                .iter()
                .any(|kind| kind.eq_ignore_ascii_case("image")),
        );
        live_context.set_office_cli_available(office_cli_available);
        let current = live_context.clone();
        engine.set_host_projection(Arc::new(move || {
            agent_kernel::compaction::estimate_tokens(&[ChatMessage::system(current.render())])
        }));
        live_context.set_prompt(history.first());
        engine.set_provider(foreground_provider(
            warmed,
            &live_context,
            checkpoint.as_ref(),
        ));
        // Summary requests never warm a new prefix or replace the wire observer.
        engine.set_compaction_provider(match &checkpoint {
            Some(c) => c.wrap_compaction(
                cfg.provider.clone(),
                cfg.provider_name.clone(),
                Default::default(),
            ),
            None => cfg.provider.clone(),
        });
        // This session's loop guard, layered under the plugin chain whenever
        // one is installed — see `SessionActor::set_hooks`.
        let repeat_guard: Arc<crate::repeat_guard::RepeatGuard> = Arc::new(Default::default());
        if let Some(checkpoint) = &checkpoint {
            checkpoint.set_settings(
                permissions_slot.clone(),
                engine.agent_mode_writer(),
                thinking_slot.clone(),
            );
        }
        // Installed with or without a checkpoint: the guard is the session's
        // own, and a headless test spawns an actor with no plugins at all.
        let local: Vec<Arc<dyn agent_kernel::hooks::AgentHook>> = vec![repeat_guard.clone()];
        let layered = HookChain::layered(local, &HookChain::new());
        engine.set_hooks(match &checkpoint {
            Some(checkpoint) => checkpoint.hooks(layered),
            None => layered,
        });

        // Actor keeps the real cmd_rx — `run()` drains it into `handle()`.
        // The `channels.cmd_rx` left for the caller is a dead end; the
        // frontend sends on `command_sender()`.
        let cmd_rx = std::mem::replace(&mut channels.cmd_rx, mpsc::channel(1).1);
        let cmd_tx = channels.cmd_tx.clone();

        // The steering channel was created above (the bg notifier holds a
        // sender); `SessionActor` forwards `UiCommand::Steer` texts into it
        // mid-turn and the engine drains them between tool calls.
        // P0-C4: shared cancel flag — the UI writes it via `cancel_writer()`
        // (bypassing the command pump so a Cancel lands mid-turn); the engine
        // polls it between chunks and before each tool dispatch. Created above
        // `ToolCtx` so the subagent spawner already carries a clone.
        let io = EngineIo {
            ui_tx: channels.event_tx.clone(),
            steer_rx,
            notice_rx,
            cancel: cancel.clone(),
        };

        let requested_strategy = store
            .as_ref()
            .and_then(|s| s.meta(session_id))
            .and_then(|m| m.execution_strategy)
            .and_then(|v| crate::code_mode::ExecutionStrategy::parse(&v).ok())
            .or_else(|| {
                crate::code_mode::ExecutionStrategy::parse(
                    &crate::prefs::load_default_preferences().execution_strategy,
                )
                .ok()
            })
            .unwrap_or(crate::code_mode::ExecutionStrategy::CodeMode);
        let initial_fast_mode = store
            .as_ref()
            .map(|store| read_fast_mode(store, session_id))
            .filter(|tier| *tier != FastTier::Off)
            .and_then(|tier| {
                let app = husk_llm::AppConfig::load(
                    crate::profile::model_dir(&cfg.paths.config_dir),
                    None,
                )
                .ok()?;
                Some(effective_fast_mode(
                    &app,
                    &cfg.provider_name,
                    &cfg.model,
                    tier,
                ))
            })
            .unwrap_or_default();
        (
            Self {
                lifecycle,
                plugin_approval_timeout: cfg.approval_timeout.unwrap_or_else(|| {
                    std::time::Duration::from_secs(crate::prefs::DEFAULT_APPROVAL_TIMEOUT_SECS)
                }),
                desktop,
                managed_memory: false,
                settings_retry: None,
                dirty_history: false,
                titles: tokio::task::JoinSet::new(),
                code_mode: None,
                runtime_path_conflict: false,
                requested_strategy,
                history,
                engine,
                base_registry: registry,
                ctx,
                model: cfg.model.clone(),
                provider_name: cfg.provider_name.clone(),
                state: AgentState::Idle,
                io,
                cmd_tx,
                hunks,
                observations,
                notices: notice_tx.clone(),
                linked_roots,
                ask_channel,
                permissions_slot,
                thinking_slot,
                model_slot: Arc::new(std::sync::RwLock::new((
                    cfg.provider_name.clone(),
                    cfg.model.clone(),
                ))),
                fast_mode: Arc::new(std::sync::RwLock::new(initial_fast_mode)),
                applied_fast_mode: FastTier::Off,
                child_route,
                child_base,
                subagent_model,
                subagent_thinking,
                steer_tx,
                cancel,
                background_cancel,
                cmd_rx,
                shutdown: Arc::new(tokio::sync::Notify::new()),
                workspace_root: cfg.workspace_root.clone(),
                paths: cfg.paths,
                // Empty until `set_hooks` installs the plugin chain — the
                // manager does it before the actor starts running. The loop
                // guard is not part of that chain: it belongs to this session
                // and is layered back in on every install.
                hooks: HookChain::new(),
                repeat_guard,
                plugins: cfg.plugins.clone(),
                managed_plugins: None,
                managed_binding: None,
                memory,
                memory_handle,
                distiller,
                distill_ctx,
                memory_distill: cfg.memory_distill,
                distill_record,
                session_id,
                conversation,
                store,
                history_revision,
                request: None,
                turn_started_at: None,
                checkpoint,
                live_context,
                usage_observer: None,
                warming,
                orch: Default::default(),
                queued: Arc::new(std::sync::Mutex::new(cfg.queued_prompts.into())),
                prompt,
                bg_jobs,
                bg_restored,
                wake_rx,
                wakes_in_row: 0,
            },
            channels,
        )
    }
}
