//! Select a deployment for the next request in the session's ordinary tool loop.
use crate::{checkpoint::TurnCheckpoint, live_context::LiveContext};
use agent_ipc::UiEvent;
use agent_kernel::{
    channels::UiSink,
    compaction::estimate_tokens,
    engine::{RoundModel, RoundRouter},
    tools::{ToolCtx, ToolRegistry},
};
use husk_llm::{
    config::orch::{Function, OrchConfig, Target, ToolAccess},
    AppConfig, ChatMessage, LlmProvider, ModelConfig, ProviderFactory, Role, UsageObserver,
};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, HashMap},
    sync::{Arc, Mutex, RwLock},
    time::Instant,
};

mod context;
mod routing;
use context::Views;
use routing::Attempt;

pub use husk_llm::config::OrchMode as Mode;
pub(crate) const NEED_MODELS: &str = "请在设置 → 模型 → 编排器中配置角色的模型和权限。";
const KEY: &str = "husk:orch";
const ROUNDS_KEY: &str = "husk:orch_rounds";
pub type Preference = Arc<RwLock<Mode>>;
type Store = (Arc<husk_store::SessionStore>, i64);

pub(crate) fn configured(cfg: &AppConfig) -> bool {
    cfg.orch.as_ref().is_some_and(|p| p.validate(cfg).is_ok())
}

pub(crate) fn write(store: &husk_store::SessionStore, id: i64, mode: Mode) -> std::io::Result<()> {
    store.write_state(id, KEY, &serde_json::to_vec(&mode)?)
}

pub(crate) fn read(store: &husk_store::SessionStore, id: i64) -> Mode {
    store
        .read_state(id, KEY)
        .ok()
        .flatten()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

#[derive(Default)]
pub(crate) struct Session {
    pub mode: Preference,
    pub(crate) skills: Arc<husk_coding::skill::RoutedSkills>,
    config: Option<Arc<AppConfig>>,
    #[cfg(test)]
    providers: BTreeMap<Target, Arc<dyn LlmProvider>>,
    book: Arc<Mutex<Book>>,
}

#[derive(Default)]
struct Book {
    views: Views,
    completed: routing::CompletedTools,
    turn: u32,
    rounds: Vec<Value>,
    last_route: Option<(Target, u32)>,
}

impl Session {
    pub fn clear_config(&mut self) {
        self.config = None;
        *self.book.lock().unwrap() = Book::default();
    }

    pub fn configure_app(&mut self, cfg: &AppConfig) {
        self.clear_config();
        let mut app = cfg.clone();
        if !configured(cfg) {
            app.orch = None;
        }
        self.config = Some(Arc::new(app));
    }

    pub fn active(&self) -> bool {
        *self.mode.read().unwrap() == Mode::On
    }

    pub fn ready(&self) -> bool {
        !self.active() || self.config.as_ref().is_some_and(|app| app.orch.is_some())
    }

    #[allow(clippy::too_many_arguments)]
    pub fn start(
        &self,
        ui: UiSink,
        observer: Option<Arc<UsageObserver>>,
        conversation: &str,
        context: Arc<LiveContext>,
        checkpoint: Option<Arc<TurnCheckpoint>>,
        store: Option<Store>,
        turn: u32,
    ) -> Option<Box<dyn RoundRouter>> {
        self.skills.clear();
        if !self.active() {
            return None;
        }
        let app = self.config.clone()?;
        let policy = app.orch.clone()?;
        let mut book = self.book.lock().unwrap();
        book.turn = turn;
        book.completed = Default::default();
        book.rounds.clear();
        book.last_route = None;
        drop(book);
        Some(Box::new(Router {
            mode: self.mode.clone(),
            skills: Some(self.skills.clone()),
            app,
            policy,
            role: Function::Execution,
            activity: None,
            store,
            child: None,
            conversation: conversation.into(),
            context,
            checkpoint,
            ui,
            observer,
            book: self.book.clone(),
            #[cfg(test)]
            providers: self.providers.clone(),
            #[cfg(not(test))]
            providers: BTreeMap::new(),
            attempt: None,
            current: None,
            blocked: Vec::new(),
        }))
    }

    pub fn finish_history(&self, history: &[ChatMessage]) {
        self.skills.clear();
        let mut book = self.book.lock().unwrap();
        book.completed = Default::default();
        if book.views.issuer.is_some() {
            book.views
                .sync_messages(&agent_kernel::compaction::model_history(history));
        }
    }

    pub fn app(&self) -> Option<&Arc<AppConfig>> {
        self.config.as_ref()
    }

    pub fn last_route(&self) -> Option<(Target, u32)> {
        self.book.lock().unwrap().last_route.clone()
    }

    #[cfg(test)]
    pub fn report(&self) -> Vec<Value> {
        self.book.lock().unwrap().rounds.clone()
    }
}

struct Child {
    inspection: Option<Arc<crate::context_breakdown::RequestObserver>>,
    id: u64,
    turn: u32,
    target: Target,
    views: Views,
}

struct Router {
    child: Option<Child>,
    skills: Option<Arc<husk_coding::skill::RoutedSkills>>,
    mode: Preference,
    app: Arc<AppConfig>,
    policy: OrchConfig,
    role: Function,
    activity: Option<routing::Activity>,
    conversation: String,
    context: Arc<LiveContext>,
    checkpoint: Option<Arc<TurnCheckpoint>>,
    ui: UiSink,
    observer: Option<Arc<UsageObserver>>,
    book: Arc<Mutex<Book>>,
    store: Option<Store>,
    providers: BTreeMap<Target, Arc<dyn LlmProvider>>,
    attempt: Option<Attempt>,
    current: Option<Target>,
    blocked: Vec<Target>,
}

#[cfg(test)]
#[path = "orch_tests.rs"]
pub(crate) mod tests;
