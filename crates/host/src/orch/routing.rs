use super::*;
use agent_capabilities::WorkspaceCtx;
use agent_kernel::tools::registry::{ToolClass, ToolSpec};
use context::Prefix;
use std::collections::BTreeSet;
use std::path::PathBuf;

type Lookup = (String, PathBuf, String);

// Retain one reference for the next comparison, never a copy of tool output.
pub(super) enum Activity {
    Checking,
    Reading(PathBuf),
    Searching(Lookup),
}

#[derive(Default)]
pub(super) struct CompletedTools {
    files: BTreeSet<PathBuf>,
    lookups: BTreeSet<Lookup>,
    action: bool,
    dependency: bool,
    other: bool,
}

pub(super) struct Attempt {
    target: Target,
    prefix: Prefix,
    report: Value,
    start: Instant,
}

impl Router {
    fn permitted(&self, name: &str, spec: Option<&ToolSpec>) -> bool {
        if self.child.is_some()
            && matches!(
                name,
                "ask_parent" | "delegate" | "answer_child" | "wait_child"
            )
        {
            return false;
        }
        if matches!(name, "delegate" | "answer_child" | "wait_child") {
            return name == "delegate"
                && self.policy.delegation
                && self.role == Function::Dispatch
                && self.policy.roles[&self.role].tools == ToolAccess::Session;
        }
        match self.policy.roles[&self.role].tools {
            ToolAccess::None => false,
            ToolAccess::ReadOnly => spec.is_some_and(|s| {
                s.readonly
                    && !s.staged
                    && (s.class == ToolClass::Observation
                        || matches!(name, "context_lookup" | "skill")
                        || (s.class == ToolClass::Orchestration && name == "batch_execute"))
            }),
            ToolAccess::Session => true,
        }
    }

    fn schema(&self, tools: Option<&Value>, registry: &ToolRegistry) -> Option<Value> {
        let mut schema = tools?.as_array()?.clone();
        schema.retain(|v| {
            v["function"]["name"]
                .as_str()
                .is_some_and(|name| self.permitted(name, registry.spec(name).as_deref()))
        });
        for tool in &mut schema {
            crate::tool_text::script(tool);
            if let Some(description) = tool["function"]["name"]
                .as_str()
                .and_then(crate::tool_text::get)
                .and_then(|text| text.routed.as_deref())
            {
                tool["function"]["description"] = json!(description);
            }
        }
        (!schema.is_empty()).then_some(Value::Array(schema))
    }

    fn after_observations(&mut self, previous: Option<Activity>, work: CompletedTools) -> Function {
        use Function::*;
        if !work.files.is_empty() {
            let mut files = work.files;
            if let Some(Activity::Reading(file)) = previous {
                files.insert(file);
            }
            if files.len() > 1 {
                return Reasoning;
            }
            self.activity = files.into_iter().next().map(Activity::Reading);
            return Execution;
        }
        if work.lookups.is_empty() {
            return Execution;
        }
        match previous {
            Some(Activity::Reading(_)) => self.activity = previous,
            Some(Activity::Searching(q)) if !work.lookups.contains(&q) => return Browse,
            _ if work.lookups.len() > 1 => return Browse,
            _ => self.activity = work.lookups.into_iter().next().map(Activity::Searching),
        }
        self.role
    }

    fn next_role(&mut self, history: &[ChatMessage], work: CompletedTools, mode: &str) -> Function {
        use Function::*;
        let previous = self.activity.take();
        let preferred = if history.last().is_some_and(|m| m.role == Role::Tool) {
            let results = || history.iter().rev().take_while(|m| m.role == Role::Tool);
            if results().any(|m| m.is_error == Some(true)) {
                if self.role == Execution {
                    Reasoning
                } else {
                    Execution
                }
            } else if work.action {
                self.activity = Some(Activity::Checking);
                Execution
            } else if work.dependency {
                Dispatch
            } else if work.other {
                Execution
            } else if matches!(previous, Some(Activity::Checking)) {
                self.activity = previous;
                Execution
            } else if mode == husk_coding::MODE_PLAN || results().any(|m| !m.images.is_empty()) {
                Reasoning
            } else {
                self.after_observations(previous, work)
            }
        } else if history.last().is_some_and(husk_store::counts_as_turn)
            && mode == husk_coding::MODE_PLAN
        {
            Reasoning
        } else {
            Execution
        };
        let access = self.policy.roles[&preferred].tools;
        if access == ToolAccess::None
            || (matches!(mode, husk_coding::MODE_PLAN | husk_coding::MODE_GOAL)
                && access != ToolAccess::Session)
        {
            Execution
        } else {
            preferred
        }
    }

    fn provider(&mut self, target: &Target) -> Result<Arc<dyn LlmProvider>, String> {
        if let Some(provider) = self.providers.get(target) {
            return Ok(provider.clone());
        }
        let provider = ProviderFactory::build_with_conversation(
            &self.app.providers[&target.provider],
            self.observer.clone(),
            Some(&self.conversation),
        )
        .map_err(|_| format!("无法初始化编排器提供商 {}", target.provider))?;
        self.providers.insert(target.clone(), provider.clone());
        Ok(provider)
    }

    fn event(&self, kind: &str, payload: &Value) {
        let _ = self.ui.send(UiEvent::Custom {
            kind: kind.into(),
            payload: payload.clone(),
        });
    }
}

#[async_trait::async_trait]
impl RoundRouter for Router {
    fn compaction_budget(
        &self,
        tools: Option<&Value>,
        registry: &ToolRegistry,
    ) -> Option<agent_kernel::engine::CompactionBudget> {
        if self.child.is_some() {
            return None;
        }
        let target = self
            .current
            .as_ref()
            .filter(|target| !self.blocked.contains(target))
            .or_else(|| {
                self.policy.roles[&Function::Execution]
                    .targets()
                    .find(|t| !self.blocked.contains(t))
            })?;
        let model = target.resolve(&self.app).ok()?;
        let schema = self.schema(tools, registry);
        Some(agent_kernel::engine::CompactionBudget {
            context_window: model.context_window.unwrap_or(256_000) as usize,
            max_tokens: ProviderFactory::model_params_from(&model).max_tokens,
            tool_tokens: agent_kernel::compaction::tool_tokens(schema.as_ref()),
        })
    }

    async fn before_tools(&self, history: &[ChatMessage]) {
        if let Some(checkpoint) = &self.checkpoint {
            checkpoint.before_routed_tools(history).await;
        }
    }

    fn tool_succeeded(
        &self,
        ctx: &Arc<ToolCtx>,
        name: &str,
        class: Option<ToolClass>,
        args: &Value,
    ) {
        if self.child.is_some() {
            return;
        }
        let path = || ctx.resolve_read(args["path"].as_str().unwrap_or("."));
        let file_arg = || {
            args["file"]
                .as_str()
                .filter(|s| !s.trim().is_empty())
                .and_then(|s| ctx.resolve_read(s).ok())
        };
        match class {
            Some(ToolClass::Observation) => match name {
                "smart_read" => {
                    if let Ok(file) = path() {
                        self.book.lock().unwrap().completed.files.insert(file);
                    }
                }
                "office_get" | "office_view" | "office_validate" | "view_image" => {
                    if let Some(file) = file_arg() {
                        self.book.lock().unwrap().completed.files.insert(file);
                    }
                }
                "office_query" => {
                    if let Some(file) = file_arg() {
                        let selector = args["selector"].as_str().unwrap_or_default();
                        let query = (name.to_owned(), file, selector.to_owned());
                        self.book.lock().unwrap().completed.lookups.insert(query);
                    }
                }
                "image_search" => {
                    if let Ok(root) = ctx.root() {
                        let q = args["query"].as_str().unwrap_or_default();
                        let query = (name.to_owned(), root.to_path_buf(), q.to_owned());
                        self.book.lock().unwrap().completed.lookups.insert(query);
                    }
                }
                "smart_grep" | "smart_glob" | "list_dir" => {
                    if let Ok(root) = path() {
                        let pattern = args["pattern"].as_str().unwrap_or_default();
                        let query = (name.to_owned(), root, pattern.to_owned());
                        self.book.lock().unwrap().completed.lookups.insert(query);
                    }
                }
                _ => {}
            },
            // The gateway reports successful batch items individually.
            Some(ToolClass::Orchestration) if name == "batch_execute" => {}
            Some(ToolClass::WorkspaceMutation | ToolClass::Process) => {
                self.book.lock().unwrap().completed.action = true;
            }
            _ if name == "delegate"
                || (name == "todo" && args["action"] == "add" && args["parent"].is_number()) =>
            {
                self.book.lock().unwrap().completed.dependency = true;
            }
            _ => self.book.lock().unwrap().completed.other = true,
        }
    }

    fn child_routing(&self) -> Option<agent_kernel::engine::ChildRouting> {
        if !self.permitted("delegate", None) {
            return None;
        }
        let target = self.current.clone()?;
        let turn = self.book.lock().unwrap().turn;
        let inspection = self.checkpoint.as_ref().map(|c| c.breakdown_observer());
        let (book, store, app, policy, mode, ui, context, conversation) = (
            self.book.clone(),
            self.store.clone(),
            self.app.clone(),
            self.policy.clone(),
            self.mode.clone(),
            self.ui.clone(),
            self.context.clone(),
            self.conversation.clone(),
        );
        #[cfg(test)]
        let providers = self.providers.clone();
        Some(agent_kernel::engine::ChildRouting(Box::new(
            move |id, engine| {
                if *mode.read().unwrap() != Mode::On {
                    return Err("调度已停止".into());
                }
                engine.set_secrets(app.resolved_secrets());
                engine.set_round_router(Some(Box::new(Router {
                    // Children have no device grants and must never change the parent catalog.
                    skills: None,
                    child: Some(Child {
                        inspection: inspection.clone(),
                        id,
                        turn,
                        target: target.clone(),
                        views: Views::default(),
                    }),
                    role: Function::Dispatch,
                    activity: None,
                    app: app.clone(),
                    policy: policy.clone(),
                    mode: mode.clone(),
                    book: book.clone(),
                    store: store.clone(),
                    context: context.clone(),
                    conversation: format!("{conversation}/child/{id}"),
                    ui: ui.clone(),
                    current: Some(target.clone()),
                    observer: Some(Arc::default()),
                    checkpoint: None,
                    blocked: vec![],
                    attempt: None,
                    #[cfg(test)]
                    providers: providers.clone(),
                    #[cfg(not(test))]
                    providers: BTreeMap::new(),
                })));
                Ok(())
            },
        )))
    }

    async fn select(
        &mut self,
        history: &[ChatMessage],
        tools: Option<&Value>,
        registry: &ToolRegistry,
        mode: &str,
    ) -> Result<Option<RoundModel>, String> {
        let shared = self.book.clone();
        if *self.mode.read().unwrap() == Mode::Off {
            if self.child.is_some() {
                return Err("委派所属会话已切换模型".into());
            }
            if let Some(skills) = &self.skills {
                skills.clear();
            }
            shared.lock().unwrap().last_route = None;
            return Ok(None);
        }
        if let Some(checkpoint) = &self.checkpoint {
            checkpoint.drain().await;
            checkpoint.record_canonical(history);
            checkpoint.require_saved().await?;
        }
        let canonical = history;
        let mut projected = agent_kernel::compaction::model_history(canonical);
        let history = projected.as_slice();
        // Recall once, outside the book lock, before evaluating candidate windows.
        let memory = if self.child.is_none() {
            self.context
                .request_memory(history)
                .await
                .map_err(|e| e.to_string())?
        } else {
            Default::default()
        };
        let (turn, previous_role, initial_role) = {
            let mut book = shared.lock().unwrap();
            let previous_role = self.role;
            if self.child.is_none() && self.blocked.is_empty() {
                self.role = self.next_role(history, std::mem::take(&mut book.completed), mode);
            }
            if let Some(child) = &mut self.child {
                if child.turn != book.turn {
                    return Err("委派所属任务已更改".into());
                }
                child.views.sync(history)?;
            } else {
                book.views.sync(history)?;
            }
            (book.turn, previous_role, self.role)
        };
        // Sync the canonical transcript and select the role only once. A late
        // frame may change the set of eligible targets, including image limits.
        let mut refreshed = false;
        let (mut view, target, model, effort, provider, schema) = loop {
            self.context.project_observations(&mut projected);
            let (target, model, effort, mut view, provider, schema) = {
                let book = shared.lock().unwrap();
                if book.turn != turn {
                    return Err("任务已更改".into());
                }
                self.role = initial_role;
                let normal = (self.role != Function::Execution
                    && self.child.is_none()
                    && self.blocked.is_empty())
                .then_some(Function::Execution);
                let mut reason = "没有可用的角色模型".to_owned();
                let mut selected = None;
                // A specialist is optional. Check its request against the actual inputs
                // before switching away from the session's execution model.
                'role: for role in std::iter::once(self.role).chain(normal) {
                    self.role = role;
                    let schema = self.schema(tools, registry);
                    if role != Function::Execution
                        && self.child.is_none()
                        && tools.is_some()
                        && schema.is_none()
                    {
                        continue;
                    }
                    let live = self
                        .child
                        .is_none()
                        .then(|| self.context.render_for(schema.as_ref()));
                    let config = &self.policy.roles[&role];
                    let mut targets = match &self.child {
                        Some(child) => vec![child.target.clone()],
                        None => config.targets().cloned().collect(),
                    };
                    targets.retain(|target| !self.blocked.contains(target));
                    if role == previous_role {
                        if let Some(current) = &self.current {
                            targets.sort_by_key(|target| target != current);
                        }
                    }
                    for target in targets {
                        let model = target.resolve(&self.app)?;
                        let effort = self.policy.roles[&role].mapped_effort(&model)?;
                        let views = self.child.as_ref().map_or(&book.views, |c| &c.views);
                        let view = match views.project(
                            &projected,
                            role,
                            &target,
                            &model,
                            &effort,
                            &schema,
                            live.as_deref(),
                            &memory,
                        ) {
                            Ok(view) => view,
                            Err(e) => {
                                reason = e;
                                continue;
                            }
                        };
                        let provider = match self.provider(&target) {
                            Ok(provider) => provider,
                            Err(e) => {
                                reason = e;
                                continue;
                            }
                        };
                        if (effort.is_some() && !provider.capabilities().reasoning)
                            || (!provider.capabilities().vision
                                && view.messages.iter().any(|m| !m.images.is_empty()))
                        {
                            reason = "提供商不支持本轮能力".into();
                            continue;
                        }
                        selected = Some((target, model, effort, view, provider, schema));
                        break 'role;
                    }
                }
                selected.ok_or(reason)?
            };
            // No routing lock during a device read. A second pass uses the
            // same delivered frame, never another refresh or a stale probe.
            if !refreshed
                && self.child.is_none()
                && provider.capabilities().vision
                && model.input.iter().any(|s| s.eq_ignore_ascii_case("image"))
                && self.context.refresh_observations(&mut view.messages).await
            {
                refreshed = true;
                projected = agent_kernel::compaction::model_history(canonical);
                continue;
            }
            break (view, target, model, effort, provider, schema);
        };
        let mut book = shared.lock().unwrap();
        if book.turn != turn {
            return Err("任务已更改".into());
        }
        self.context
            .finish_observations(&mut view.messages, self.child.is_none());
        let window = model.context_window.unwrap_or(256_000) as usize;
        let params = ProviderFactory::model_params_from(&model);
        let switched = self.current.as_ref().is_some_and(|t| t != &target);
        let mut report = json!({
            "turn":book.turn,"round":book.rounds.len()+1,"role":self.role,
            "provider":target.provider,"model":target.model,"switched":switched,
            "context_window":window,"estimated_input":view.input,"estimated_cached":view.hit,
            "read_hits":book.views.hits,"read_misses":book.views.misses,"effort":effort
        });
        if let Some(child) = &mut self.child {
            report["child_id"] = json!(child.id);
            child.views.issuer = Some(target.clone());
        } else {
            book.views.issuer = Some(target.clone());
            book.last_route = Some((target.clone(), window as u32));
        }
        self.event("orch.route", &report);
        self.current = Some(target.clone());
        self.attempt = Some(Attempt {
            target: target.clone(),
            prefix: view.prefix,
            report,
            start: Instant::now(),
        });
        if let Some(observer) = &self.observer {
            observer.reset();
        }
        // Attach decisions only to the selected request, never to budget probes
        // or cached providers reused for a different role.
        let selected = crate::capabilities::Capabilities::from_schema(schema.as_ref());
        if let Some(skills) = &self.skills {
            skills.select(|tool| selected.shows(tool));
        }
        let role = crate::capabilities::Capabilities::from_schema(tools)
            .names()
            .filter(|name| crate::tool_text::get(name).is_some() && !selected.has(name))
            .map(|name| (name.to_string(), "role"))
            .collect();
        let provider = match &self.checkpoint {
            Some(c) => {
                let observed = c.breakdown_observer().routed(provider, None, role);
                c.wrap_routed(observed, target.provider.clone(), window as u32)
            }
            None => match &self.child {
                Some(child) => child.inspection.clone().unwrap_or_default().routed(
                    provider,
                    Some(crate::context_breakdown::ChildSource::Routed(child.id)),
                    role,
                ),
                None => provider,
            },
        };
        Ok(Some(RoundModel {
            provider,
            model: target.model,
            params,
            context_window: window,
            effort,
            messages: view.messages,
            tools: schema,
        }))
    }

    fn allows(&self, name: &str, spec: Option<&ToolSpec>) -> bool {
        *self.mode.read().unwrap() == Mode::On && self.permitted(name, spec)
    }

    fn recover(&mut self) -> bool {
        if self.child.is_some() || *self.mode.read().unwrap() != Mode::On {
            return false;
        }
        let Some(target) = self.current.clone() else {
            return false;
        };
        self.blocked.push(target);
        self.policy.roles[&self.role]
            .targets()
            .any(|t| !self.blocked.contains(t))
    }

    fn finished(&mut self, usage: Option<(u32, u32, u32)>, success: bool) {
        let Some(Attempt {
            target,
            mut prefix,
            mut report,
            start,
        }) = self.attempt.take()
        else {
            return;
        };
        let mut book = self.book.lock().unwrap();
        if self.child.as_ref().is_some_and(|c| c.turn != book.turn) {
            return;
        }
        report["success"] = json!(success);
        report["elapsed_ms"] = json!(start.elapsed().as_millis() as u64);
        let write = self.observer.as_ref().map_or(0, |o| o.cache_write());
        if let Some((input, output, read, write)) = crate::session::measured_usage(usage, write) {
            report["usage"] =
                json!({"prompt":input,"completion":output,"cached":read,"cache_write":write});
            if success && input > 0 {
                prefix.tokens = input.into();
                let views = self
                    .child
                    .as_mut()
                    .map_or(&mut book.views, |c| &mut c.views);
                views.prefixes.insert(target, prefix);
            }
        }
        if success {
            self.blocked.clear();
        }
        self.event("orch.usage", &report);
        book.rounds.push(report);
        if let Some((store, id)) = &self.store {
            if let Err(error) =
                store.write_state(*id, ROUNDS_KEY, &serde_json::to_vec(&book.rounds).unwrap())
            {
                tracing::warn!(%error, "could not save model usage");
            }
        }
    }

    fn sampler_event(&mut self, event: &husk_llm::sampler::SamplerEvent) {
        if let (Some(attempt), husk_llm::sampler::SamplerEvent::Retrying { attempt: n, .. }) =
            (&mut self.attempt, event)
        {
            attempt.report["retries"] = json!(n);
        }
    }

    async fn read_key(&self, ctx: &Arc<ToolCtx>, name: &str, args: &Value) -> Option<String> {
        if !matches!(name, "smart_read" | "smart_grep" | "list_dir") {
            return None;
        }
        let (ctx, name, args) = (ctx.clone(), name.to_owned(), args.clone());
        tokio::task::spawn_blocking(move || context::read_key(&ctx, &name, &args))
            .await
            .ok()
            .flatten()
    }

    fn cached(&self, key: &str) -> Option<String> {
        self.book.lock().unwrap().views.cached(key)
    }

    fn remember(&self, key: String, value: &str) {
        self.book.lock().unwrap().views.remember(key, value);
    }
}
