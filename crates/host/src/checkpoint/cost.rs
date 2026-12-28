//! Charge at the request boundary, before another model or cache counter
//! replaces this one. History and the UI both consume absolute snapshots.
use super::{Purpose, TurnCheckpoint};
use futures::StreamExt;
use husk_llm::{AppConfig, BoxStream, ModelCost, StreamChunk};
use husk_store::{SessionCost, SessionUsage};
use std::sync::Arc;

fn charge(usage: &SessionUsage, rates: &ModelCost) -> Option<f64> {
    let prompt = u64::from(usage.prompt);
    let read = u64::from(usage.cached);
    let write = u64::from(usage.cache_write);
    let fresh = prompt.saturating_sub(read + write);
    let output = u64::from(usage.completion);
    let mut rates = rates.effective(prompt);
    rates.cache_read = rates.cache_read.or(rates.input);
    rates.cache_write = rates.cache_write.or(rates.input);
    // A missing rate for a consumed category is not a free request.
    for (tokens, rate) in [
        (fresh, rates.input),
        (output, rates.output),
        (read, rates.cache_read),
        (write, rates.cache_write),
    ] {
        if tokens > 0 && !rate.is_some_and(|n| n.is_finite() && n >= 0.) {
            return None;
        }
    }
    Some(rates.price(prompt, fresh, output, read, write))
}

/// Inspect each physical stream exactly once, including attempts that are
/// retried before the engine returns a final outcome.
struct RequestMeter {
    checkpoint: Arc<TurnCheckpoint>,
    generation: u64,
    provider: Option<String>,
    model: String,
    purpose: Purpose,
    produced_output: bool,
    accounted: bool,
}

impl RequestMeter {
    fn observe(&mut self, chunk: &anyhow::Result<StreamChunk>) {
        if self.accounted {
            return;
        }
        match chunk {
            Ok(
                StreamChunk::Done {
                    prompt_tokens,
                    completion_tokens,
                    cached_tokens,
                }
                | StreamChunk::Interrupted {
                    prompt_tokens,
                    completion_tokens,
                    cached_tokens,
                    ..
                },
            ) => {
                let usage = prompt_tokens
                    .zip(*completion_tokens)
                    .map(|(p, c)| (p, c, cached_tokens.unwrap_or(0)));
                self.accounted = true;
                self.checkpoint.record_usage(
                    self.generation,
                    self.provider.as_deref(),
                    &self.model,
                    usage,
                    &self.purpose,
                );
            }
            Ok(
                StreamChunk::ContentDelta(_)
                | StreamChunk::ReasoningDelta(_)
                | StreamChunk::ToolCallDelta { .. }
                | StreamChunk::ToolCallPreview(_),
            ) => {
                self.produced_output = true;
            }
            _ => {}
        }
    }
}

impl Drop for RequestMeter {
    fn drop(&mut self) {
        // Cancellation and broken streams can yield text without a terminal
        // usage report. Keep the known balance but mark the gap.
        // Even before the first delta, a cancelled summary may have billed
        // input tokens. There is no usage report from which to price them.
        if !self.accounted && (self.produced_output || matches!(self.purpose, Purpose::Summary(_)))
        {
            self.checkpoint.record_usage(
                self.generation,
                self.provider.as_deref(),
                &self.model,
                None,
                &self.purpose,
            );
        }
    }
}

impl TurnCheckpoint {
    pub(super) fn meter_stream(
        self: &Arc<Self>,
        stream: BoxStream<StreamChunk>,
        generation: u64,
        provider: Option<String>,
        model: &str,
        purpose: Purpose,
    ) -> BoxStream<StreamChunk> {
        let mut meter = RequestMeter {
            checkpoint: self.clone(),
            generation,
            provider,
            model: model.to_owned(),
            purpose,
            produced_output: false,
            accounted: false,
        };
        Box::pin(stream.inspect(move |chunk| meter.observe(chunk)))
    }

    pub(crate) fn set_cost_config(&self, app: Option<Arc<AppConfig>>) {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .cost_config = app;
    }

    pub(crate) fn latest_usage(&self) -> Option<SessionUsage> {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .latest_usage
            .clone()
    }

    /// Slash commands run between turns and have no active recovery draft.
    pub(crate) fn reset_usage(&self, usage: Option<SessionUsage>) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        debug_assert!(state.active.is_none());
        state.generation += 1;
        state.latest_usage = usage;
    }

    pub(crate) fn record_compaction(&self, prompt: u32) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let mut usage = state
            .latest_usage
            .take()
            .or_else(|| state.active.as_ref()?.meta.usage.clone())
            .unwrap_or_default();
        if let Some(active) = &mut state.active {
            active.pending_compaction = true;
        }
        usage.compacted_prompt = Some(prompt);
        state.latest_usage = Some(usage);
    }

    pub(super) fn record_usage(
        self: &Arc<Self>,
        generation: u64,
        provider: Option<&str>,
        model: &str,
        usage: Option<(u32, u32, u32)>,
        purpose: &Purpose,
    ) {
        let summary = matches!(purpose, Purpose::Summary(_));
        let writes = match purpose {
            Purpose::Summary(observer) => observer.cache_write(),
            _ => self.usage_cache_write().unwrap_or(0),
        };
        let reading = crate::session::measured_usage(usage, writes);
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.generation != generation {
            return;
        }
        let active = state.active.as_ref();
        if active.is_none() && !summary {
            return;
        }
        let previous = state
            .latest_usage
            .as_ref()
            .or_else(|| active?.meta.usage.as_ref());
        let mut cost = previous.map_or_else(SessionCost::default, |old| {
            old.session_cost.unwrap_or(SessionCost {
                total: None,
                partial: true,
            })
        });
        let measured = if let Some((prompt, completion, cached, cache_write)) = reading {
            let provider = provider.or_else(|| active?.meta.provider.as_deref());
            if matches!(purpose, Purpose::Foreground) {
                let _ = self.ui.send(agent_ipc::UiEvent::Custom {
                    kind: "usage.deployment".into(),
                    payload: serde_json::json!({ "provider": provider, "model": model }),
                });
            }
            let config = state
                .cost_config
                .as_ref()
                .and_then(|app| app.providers.get(provider?))
                .map(|p| p.model_opts(model));
            let context_window = match purpose {
                Purpose::Routed(window) => *window,
                _ => active
                    .map(|a| a.context_window)
                    .filter(|&w| w > 0)
                    .unwrap_or_else(|| {
                        config
                            .as_ref()
                            .and_then(|m| m.context_window)
                            .unwrap_or(256_000) as u32
                    }),
            };
            let sample = SessionUsage {
                provider: provider.map(str::to_owned),
                model: Some(model.to_owned()),
                prompt,
                completion,
                cached,
                cache_write,
                context_window,
                breakdown: if summary { None } else { self.last_breakdown() },
                ..Default::default()
            };
            let total = config
                .as_ref()
                .and_then(|m| m.cost.as_ref())
                .and_then(|rates| charge(&sample, rates))
                .map(|amount| cost.total.unwrap_or_default() + amount)
                .filter(|n| n.is_finite());
            if let Some(total) = total {
                cost.total = Some(total);
            } else {
                cost.partial = true;
            }
            (!summary).then_some(sample)
        } else {
            // Missing metering must not erase the previous token reading.
            cost.partial = true;
            None
        };
        // Only a new foreground reading supersedes the compacted estimate.
        let mut sample = measured.or_else(|| previous.cloned()).unwrap_or_default();
        sample.session_cost = Some(cost);
        if let Some(active) = &mut state.active {
            active.meta.usage = Some(sample.clone());
        }
        state.latest_usage = Some(sample);
        if state.active.is_some() {
            self.save(state);
        } else {
            drop(state);
        }
        let _ = self.ui.send(agent_ipc::UiEvent::Custom {
            kind: "husk:session_cost".into(),
            payload: serde_json::json!(cost),
        });
    }
}
