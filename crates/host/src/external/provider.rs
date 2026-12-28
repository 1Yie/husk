//! Recovery sees the canonical transcript. Only the editor's outbound request
//! is projected, fitted and, when required by the provider, flattened.
use super::{Engine, ToolCtx, ToolRegistry, TurnCheckpoint};
use agent_kernel::compaction;
use husk_llm::{
    BoxStream, Capabilities, ChatMessage, FastTier, LlmProvider, ModelConfig, ModelParams,
    ProviderConfig, ProviderFactory, StreamChunk, UsageObserver,
};
use std::sync::{Arc, LazyLock, Mutex, RwLock, Weak};

// ACP sessions live outside the desktop actor map. Only registrations from
// this Core's profile enter this list. Dropping an editor releases its slot.
#[derive(Default)]
struct Thresholds {
    slots: Vec<Weak<RwLock<f32>>>,
    generation: u64,
}

static THRESHOLDS: LazyLock<Mutex<Thresholds>> = LazyLock::new(Default::default);

pub(super) fn follow_compact_at(engine: &Engine) {
    subscribe(&THRESHOLDS, engine.compact_at_writer(), || {
        crate::prefs::checked_defaults()
            .ok()
            .map(|prefs| prefs.compact_at)
    });
}

fn subscribe(
    thresholds: &Mutex<Thresholds>,
    slot: Arc<RwLock<f32>>,
    read: impl FnOnce() -> Option<f32>,
) {
    let generation = {
        let mut registry = thresholds.lock().unwrap_or_else(|e| e.into_inner());
        registry.slots.retain(|slot| slot.strong_count() > 0);
        registry.slots.push(Arc::downgrade(&slot));
        registry.generation
    };
    // Read outside the registry. A concurrent publication already updated
    // this slot and must win over an earlier profile snapshot.
    if let Some(fraction) = read() {
        let registry = thresholds.lock().unwrap_or_else(|e| e.into_inner());
        if generation == registry.generation {
            *slot.write().unwrap_or_else(|e| e.into_inner()) = fraction;
        }
    }
}

pub(crate) fn broadcast_compact_at(fraction: f32) {
    publish(&THRESHOLDS, fraction);
}

fn publish(thresholds: &Mutex<Thresholds>, fraction: f32) {
    let mut registry = thresholds.lock().unwrap_or_else(|e| e.into_inner());
    registry.generation += 1;
    registry.slots.retain(|slot| {
        let Some(slot) = slot.upgrade() else {
            return false;
        };
        *slot.write().unwrap_or_else(|e| e.into_inner()) = fraction;
        true
    });
}

pub(super) struct EditorModel {
    foreground: Arc<dyn LlmProvider>,
    compactor: Arc<dyn LlmProvider>,
    options: ModelConfig,
}

impl EditorModel {
    pub(super) fn build(
        checkpoint: &Arc<TurnCheckpoint>,
        config: &ProviderConfig,
        model: &(String, String),
        conversation: &str,
        tier: FastTier,
    ) -> anyhow::Result<Self> {
        // Build both before replacing the previous model's cache-write counter.
        let build = |observer| {
            ProviderFactory::build_with_fast_mode(config, Some(observer), Some(conversation), tier)
        };
        let observer = Arc::new(UsageObserver::default());
        let summary_observer = Arc::new(UsageObserver::default());
        let foreground = build(observer.clone())?;
        let compactor = build(summary_observer.clone())?;
        checkpoint.set_usage_observer(observer);
        Ok(Self::new(
            checkpoint,
            config.model_opts(&model.1),
            foreground,
            checkpoint.wrap_compaction(compactor, model.0.clone(), summary_observer),
        ))
    }

    fn new(
        checkpoint: &Arc<TurnCheckpoint>,
        options: ModelConfig,
        foreground: Arc<dyn LlmProvider>,
        compactor: Arc<dyn LlmProvider>,
    ) -> Self {
        let wire = EditorRequest {
            inner: checkpoint.breakdown_observer().wrap(foreground),
            window: options.context_window.unwrap_or(256_000) as usize,
            images: options
                .input
                .iter()
                .any(|i| i.eq_ignore_ascii_case("image")),
        };
        Self {
            foreground: checkpoint.wrap_recovery(Arc::new(wire)),
            compactor,
            options,
        }
    }

    pub(super) fn engine(self, tools: ToolRegistry, ctx: ToolCtx) -> Engine {
        let mut engine = Engine::new(
            self.foreground.clone(),
            Arc::new(tools),
            Arc::new(ctx),
            &self.options.id,
            1.0,
        );
        // The editor has no extra desktop prompt, memory or live-state overhead.
        engine.set_host_projection(Arc::new(|| 0));
        self.configure(&mut engine);
        engine
    }

    pub(super) fn select(self, engine: &mut Engine) {
        engine.set_provider(self.foreground.clone());
        engine.set_model(&self.options.id);
        self.configure(engine);
    }

    fn configure(self, engine: &mut Engine) {
        engine.set_compaction_provider(self.compactor);
        engine.set_model_params(ProviderFactory::model_params_from(&self.options));
        engine.set_context_window(self.options.context_window.unwrap_or(256_000) as usize);
        engine.set_thinking_level_map(self.options.thinking_level_map);
        engine.set_model_input(self.options.input);
    }
}

struct EditorRequest {
    inner: Arc<dyn LlmProvider>,
    window: usize,
    images: bool,
}

#[async_trait::async_trait]
impl LlmProvider for EditorRequest {
    fn id(&self) -> &'static str {
        self.inner.id()
    }

    fn capabilities(&self) -> Capabilities {
        self.inner.capabilities()
    }

    fn native_tool_calls(&self) -> bool {
        self.inner.native_tool_calls()
    }

    async fn chat_stream(
        &self,
        model: &str,
        messages: &[ChatMessage],
        tools: Option<serde_json::Value>,
        temperature: f32,
        reasoning_effort: Option<&str>,
        params: &ModelParams,
    ) -> anyhow::Result<BoxStream<StreamChunk>> {
        let mut wire = compaction::model_history(messages);
        let budget = compaction::message_budget(self.window, params.max_tokens, tools.as_ref());
        compaction::fit_request(&mut wire, budget, self.images, |_| false)
            .map_err(anyhow::Error::msg)?;
        if !self.inner.native_tool_calls() {
            compaction::flatten_tool_calls_for_wire(&mut wire);
        }
        self.inner
            .chat_stream(model, &wire, tools, temperature, reasoning_effort, params)
            .await
    }
}

#[cfg(test)]
#[path = "provider_tests.rs"]
mod tests;
