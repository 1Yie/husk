use super::*;
use acp::v1::schema::{
    SessionConfigOptionCategory as Category, SessionConfigSelectOption as Choice,
};
use agent_kernel::permissions::PermissionMode;
use husk_host::external::EditorActor;
use husk_llm::{config::available_thinking_levels, FastTier};
use tokio::sync::{watch, Mutex as AsyncMutex, OwnedMutexGuard};

const PERMISSIONS: [(PermissionMode, &str); 6] = [
    (PermissionMode::Default, "Default"),
    (PermissionMode::ReadOnly, "Read Only"),
    (PermissionMode::AcceptEdits, "Accept Edits"),
    (PermissionMode::Auto, "Auto"),
    (PermissionMode::DontAsk, "Don't Ask"),
    (PermissionMode::Bypass, "Full Access"),
];
const SPEEDS: [(FastTier, &str, &str); 3] = [
    (FastTier::Off, "off", "Normal"),
    (FastTier::Fast, "fast", "Fast"),
    (FastTier::UltraFast, "ultraFast", "Ultra Fast"),
];

pub struct Session {
    _permit: tokio::sync::OwnedSemaphorePermit,
    state: Arc<AsyncMutex<State>>,
    cancel: Arc<AtomicBool>,
    signal: watch::Sender<()>,
}
struct State {
    config: Arc<Config>,
    id: SessionId,
    actor: EditorActor,
    mode: String,
    model: usize,
    permission: PermissionMode,
    speed: FastTier,
}
pub struct Turn {
    state: OwnedMutexGuard<State>,
    cancel: Arc<AtomicBool>,
    signal: watch::Receiver<()>,
}
fn busy() -> acp::Error {
    acp::Error::new(-32000, "Session is busy")
}
fn model_error() -> acp::Error {
    acp::Error::new(-32000, "Configure a working model and credentials in Husk")
}
// Keep client selections stable across changes to the default model.
fn model_id((provider, model): &(String, String)) -> String {
    format!(
        "{}/{}",
        provider.replace('%', "%25").replace('/', "%2F"),
        model
    )
}

impl State {
    fn levels(&self, cfg: &Config) -> Vec<String> {
        let (p, m) = &cfg.models[self.model];
        let provider = &cfg.llm.providers[p];
        let opts = provider.model_opts(m);
        if opts.reasoning == Some(false)
            || provider.effective_compat(m).supports_reasoning_effort == Some(false)
        {
            return vec![];
        }
        available_thinking_levels(opts.thinking_level_map.as_ref())
    }

    fn select(&mut self, cfg: &Config, index: usize, speed: FastTier) -> acp::Result<()> {
        let (p, m) = &cfg.models[index];
        let provider = &cfg.llm.providers[p];
        let tier = if provider.model_opts(m).fast_profile(speed).is_some() {
            speed
        } else {
            FastTier::Off
        };
        self.actor
            .select(provider, &cfg.models[index], &self.id.0, tier)
            .map_err(|_| model_error())?;
        self.model = index;
        self.speed = tier;
        Ok(())
    }

    fn options(&self, cfg: &Config) -> Vec<SessionConfigOption> {
        let models = cfg
            .models
            .iter()
            .map(|pair @ (p, m)| {
                SessionConfigSelectOption::new(model_id(pair), format!("{p} / {m}"))
            })
            .collect::<Vec<_>>();
        let mut options = vec![
            SessionConfigOption::select(
                "model",
                "Model",
                model_id(&cfg.models[self.model]),
                models,
            )
            .category(SessionConfigOptionCategory::Model),
            SessionConfigOption::select(
                "mode",
                "Mode",
                self.mode.clone(),
                vec![
                    SessionConfigSelectOption::new("build", "Build"),
                    SessionConfigSelectOption::new("plan", "Plan"),
                ],
            )
            .category(Category::Mode),
            SessionConfigOption::select(
                "permission",
                "Permissions",
                self.permission.as_str(),
                PERMISSIONS
                    .iter()
                    .map(|(mode, label)| Choice::new(mode.as_str(), *label))
                    .collect::<Vec<_>>(),
            ),
        ];
        let levels = self.levels(cfg);
        if levels.len() > 1 {
            if let Some(level) = self.actor.thinking_level() {
                options.push(
                    SessionConfigOption::select(
                        "thought_level",
                        "Thinking",
                        level,
                        levels
                            .into_iter()
                            .map(|l| Choice::new(l.clone(), l))
                            .collect::<Vec<_>>(),
                    )
                    .category(Category::ThoughtLevel),
                );
            }
        }
        let (p, m) = &cfg.models[self.model];
        let opts = cfg.llm.providers[p].model_opts(m);
        let speeds = SPEEDS
            .iter()
            .filter(|(t, _, _)| *t == FastTier::Off || opts.fast_profile(*t).is_some())
            .map(|(_, id, label)| Choice::new(*id, *label))
            .collect::<Vec<_>>();
        if speeds.len() > 1 {
            let current = SPEEDS
                .iter()
                .find(|(tier, _, _)| *tier == self.speed)
                .unwrap()
                .1;
            options.push(
                SessionConfigOption::select("speed", "Speed", current, speeds)
                    .category(Category::Speed),
            );
        }
        options
    }
}
impl Session {
    pub async fn create(
        cfg: Config,
        id: SessionId,
        entries: Vec<(String, serde_json::Value)>,
        permit: tokio::sync::OwnedSemaphorePermit,
    ) -> acp::Result<(Self, NewSessionResponse)> {
        let model = cfg.models.first().ok_or_else(model_error)?.clone();
        let cancel = Arc::new(AtomicBool::new(false));
        let actor = EditorActor::open(
            &cfg.root,
            &cfg.paths,
            &cfg.llm,
            model,
            &id.0,
            cancel.clone(),
            entries,
        )
        .await
        .map_err(|_| {
            acp::Error::new(
                -32000,
                "Cannot open Husk editor session. Check model, storage and MCP grants.",
            )
        })?;
        if cfg.follow_defaults {
            actor.follow_compact_at();
        }
        let state = State {
            config: Arc::new(cfg),
            id: id.clone(),
            actor,
            mode: "build".into(),
            model: 0,
            permission: PermissionMode::Default,
            speed: FastTier::Off,
        };
        let response = NewSessionResponse::new(id)
            .config_options(state.options(&state.config))
            .modes(SessionModeState::new(
                "build",
                vec![
                    SessionMode::new("build", "Build"),
                    SessionMode::new("plan", "Plan"),
                ],
            ));
        Ok((
            Self {
                _permit: permit,
                state: Arc::new(AsyncMutex::new(state)),
                cancel,
                signal: watch::channel(()).0,
            },
            response,
        ))
    }
    pub fn change(
        &self,
        latest: Option<Config>,
        key: &str,
        value: &str,
    ) -> acp::Result<Vec<SessionConfigOption>> {
        let mut s = self.state.try_lock().map_err(|_| busy())?;
        // Indexes are local to a catalog. Never reuse an index after reload.
        let catalog = latest.map(Arc::new).unwrap_or_else(|| s.config.clone());
        let cfg = &catalog;
        match key {
            "mode" if matches!(value, "build" | "plan") => {
                s.actor.set_mode(value);
                s.mode = value.into();
            }
            "model" => {
                let i = cfg
                    .models
                    .iter()
                    .position(|pair| model_id(pair) == value)
                    .ok_or_else(|| invalid("Unknown model"))?;
                let speed = s.speed;
                s.select(cfg, i, speed)?;
            }
            "permission" => {
                let (mode, _) = PERMISSIONS
                    .into_iter()
                    .find(|(mode, _)| mode.as_str() == value)
                    .ok_or_else(|| invalid("Invalid permission mode"))?;
                s.actor.set_permission(mode);
                s.permission = mode;
            }
            "thought_level" => {
                let levels = s.levels(cfg);
                if levels.len() < 2 || !levels.iter().any(|v| v == value) {
                    return Err(invalid("Unsupported thinking level"));
                }
                s.actor.set_thinking_level(value.to_owned());
            }
            "speed" => {
                let current = &s.config.models[s.model];
                let i = cfg
                    .models
                    .iter()
                    .position(|pair| pair == current)
                    .ok_or_else(|| invalid("Model no longer available"))?;
                let (p, m) = &cfg.models[i];
                let opts = cfg.llm.providers[p].model_opts(m);
                let (tier, _, _) = SPEEDS
                    .into_iter()
                    .find(|(_, id, _)| *id == value)
                    .ok_or_else(|| invalid("Unknown speed"))?;
                if (opts.fast_mode.is_none() && opts.ultra_fast_mode.is_none())
                    || (tier != FastTier::Off && opts.fast_profile(tier).is_none())
                {
                    return Err(invalid("Unsupported speed"));
                }
                s.select(cfg, i, tier)?;
            }
            _ => return Err(invalid("Unknown configuration option or value")),
        }
        s.config = catalog;
        Ok(s.options(&s.config))
    }
    pub fn begin(&self) -> acp::Result<Turn> {
        let state = self.state.clone().try_lock_owned().map_err(|_| busy())?;
        let signal = self.signal.subscribe();
        self.cancel.store(false, Ordering::Release);
        Ok(Turn {
            state,
            cancel: self.cancel.clone(),
            signal,
        })
    }
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Release);
        self.signal.send_replace(());
    }
    pub async fn closed(&self) {
        self.state.lock().await.actor.drain().await
    }
}
impl Turn {
    pub async fn run(
        mut self,
        r: PromptRequest,
        cx: ConnectionTo<Client>,
        job: Arc<husk_host::admission::Job>,
    ) -> acp::Result<PromptResponse> {
        let mut parts = vec![];
        for block in r.prompt {
            match block {
                ContentBlock::Text(t) => parts.push(t.text),
                ContentBlock::ResourceLink(link) => parts.push(format!(
                    "Resource reference: {}",
                    serde_json::json!([link.name, link.uri])
                )),
                _ => return Err(invalid("Only text and resource links are supported")),
            }
        }
        let prompt = parts.join("\n");
        if prompt.trim().is_empty() {
            return Err(invalid("Empty prompt"));
        }
        let actor = &mut self.state.actor;
        let mut events =
            events::Stream::new(cx, r.session_id, actor.approvals(), self.signal.clone());
        match actor
            .run(prompt, job, self.cancel, self.signal, |event| {
                events.send(event).is_ok()
            })
            .await
            .map_err(|message| acp::Error::new(-32000, message))?
        {
            Some(reply) => {
                events.finish(reply)?;
                Ok(PromptResponse::new(StopReason::EndTurn))
            }
            None => Ok(PromptResponse::new(StopReason::Cancelled)),
        }
    }
}
