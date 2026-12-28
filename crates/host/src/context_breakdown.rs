//! What a request's prompt is made of — the title bar's context card.
//!
//! The provider only reports one `prompt_tokens` total. This splits the
//! request the engine is about to send into categories with the kernel's
//! compaction heuristic (ASCII ≈4 chars/token, non-ASCII ≈1 token/char,
//! ~1100/image). The UI scales the shares to the reported total, so only
//! the proportions have to be right.

use crate::request_inspector::{self, Reasons};
use husk_llm::types::{ChatMessage, NoticeKind, Role};
use husk_llm::{BoxStream, Capabilities, LlmProvider, ModelParams, StreamChunk};
use husk_store::ContextBreakdown;
use std::sync::{Arc, Mutex};

/// UI-only extension accompanying a `Usage` event: the estimated prompt
/// composition of the round that produced it.
pub(crate) const CONTEXT_BREAKDOWN: &str = "husk:context_breakdown";

/// Request-only statistics, independent of checkpoint history/recovery. Place
/// the observer after wire transforms and before warming; replays must bypass
/// it so they cannot overwrite the latest foreground sample's composition.
#[derive(Default)]
pub(crate) struct RequestObserver {
    latest: Mutex<Option<Sample>>,
    pub(crate) trace: Arc<husk_coding::policy::VisibilityTrace>,
    session: Mutex<Option<SessionVisibility>>,
    // Bound IPC size for large fan-outs. Ordinary shared routes carry no ID.
    children: Mutex<std::collections::VecDeque<(Option<u64>, serde_json::Value)>>,
}

struct SessionVisibility {
    live: std::sync::Weak<crate::live_context::LiveContext>,
    requested: bool,
    enabled: bool,
}

struct Sample {
    breakdown: ContextBreakdown,
    tool_count: usize,
    inspection: serde_json::Value,
    message_count: usize,
    tokens: Sources<u32>,
    // Compare locally, never serialize values or hashes.
    signatures: Sources<u64>,
    changed: Vec<&'static str>,
}

impl RequestObserver {
    pub(crate) fn latest(&self) -> Option<ContextBreakdown> {
        self.latest
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .map(|s| s.breakdown)
    }

    /// Extend only the live event. Older checkpoints retain the aggregate card.
    pub(crate) fn live_payload(&self) -> Option<serde_json::Value> {
        let guard = self.latest.lock().unwrap_or_else(|e| e.into_inner());
        let sample = guard.as_ref()?;
        let mut row = serde_json::to_value(sample.breakdown).ok()?;
        row["tool_inspection"] = sample.inspection.clone();
        let children = self.children.lock().unwrap();
        for (id, view) in children.iter() {
            if let Some(id) = id {
                row["child_tool_inspections"][id.to_string()] = view.clone();
            } else {
                row["child_tool_inspection"] = view.clone();
            }
        }
        row["tool_count"] = sample.tool_count.into();
        row["message_count"] = sample.message_count.into();
        row["sources"] = serde_json::json!(sample.tokens);
        row["changed_sources"] = serde_json::json!(sample.changed);
        Some(row)
    }

    fn observe(&self, messages: &[ChatMessage], tools: Option<&serde_json::Value>, role: &Reasons) {
        let mut inspection = request_inspector::inspect(tools);
        let mut reasons = self.trace.0.lock().unwrap().clone();
        // The shared mode slot may change during a turn. A previous mode's
        // policy decision cannot explain a tool excluded by the new registry.
        if let Some(state) = self.session.lock().unwrap().as_ref() {
            if let Some(live) = state.live.upgrade() {
                reasons.extend(request_inspector::session_reasons(
                    live.tool_mode(),
                    state.requested,
                    state.enabled,
                ));
            }
        }
        reasons.extend(role.clone());
        request_inspector::explain(&mut inspection, &reasons);
        let (tokens, signatures) = sources(messages, tools);
        let mut breakdown = estimate(messages, None, crate::session::is_memory_context);
        breakdown.tools = tokens.get("schemas").copied().unwrap_or_default();
        let mut latest = self.latest.lock().unwrap_or_else(|e| e.into_inner());
        let mut changed = Vec::new();
        if let Some(previous) = latest.as_ref() {
            changed.extend(
                previous
                    .signatures
                    .keys()
                    .chain(signatures.keys())
                    .filter(|k| previous.signatures.get(*k) != signatures.get(*k))
                    .copied(),
            );
            changed.sort_unstable();
            changed.dedup();
        }
        tracing::debug!(estimated_input=agent_kernel::compaction::estimate_tokens(messages)
                + agent_kernel::compaction::tool_tokens(tools), estimated_tokens=?tokens, changed_sources=?changed, "request context estimates");
        *latest = Some(Sample {
            inspection,
            tool_count: crate::capabilities::Capabilities::from_schema(tools)
                .names()
                .count(),
            message_count: messages.len(),
            breakdown,
            tokens,
            signatures,
            changed,
        });
    }

    pub(crate) fn wrap(self: &Arc<Self>, inner: Arc<dyn LlmProvider>) -> Arc<dyn LlmProvider> {
        self.routed(inner, None, Reasons::new())
    }

    pub(crate) fn begin_turn(
        &self,
        live: &Arc<crate::live_context::LiveContext>,
        requested: bool,
        enabled: bool,
    ) {
        self.children.lock().unwrap().clear();
        self.trace.0.lock().unwrap().clear();
        *self.session.lock().unwrap() = Some(SessionVisibility {
            live: Arc::downgrade(live),
            requested,
            enabled,
        });
    }

    pub(crate) fn wrap_child(
        self: &Arc<Self>,
        inner: Arc<dyn LlmProvider>,
    ) -> Arc<dyn LlmProvider> {
        self.routed(inner, Some(ChildSource::Shared), Reasons::new())
    }

    pub(crate) fn routed(
        self: &Arc<Self>,
        inner: Arc<dyn LlmProvider>,
        child: Option<ChildSource>,
        role: Reasons,
    ) -> Arc<dyn LlmProvider> {
        Arc::new(ObservedProvider {
            inner,
            observer: self.clone(),
            child,
            role,
        })
    }
}

#[derive(Clone, Copy)]
pub(crate) enum ChildSource {
    Shared,
    Routed(u64),
}

struct ObservedProvider {
    inner: Arc<dyn LlmProvider>,
    observer: Arc<RequestObserver>,
    child: Option<ChildSource>,
    role: Reasons,
}

#[async_trait::async_trait]
impl LlmProvider for ObservedProvider {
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
        let mut tools = tools;
        if let Some(child) = self.child {
            if let Some(serde_json::Value::Array(items)) = tools.as_mut() {
                let service = items.iter().any(|t| t["function"]["name"] == "service");
                for item in items {
                    crate::tool_text::script(item);
                    if !service && item["function"]["name"] == "bash" {
                        crate::session::catalog::strip_persistent(&mut item["function"]);
                    }
                }
            }
            let mut view = request_inspector::inspect(tools.as_ref());
            request_inspector::explain(&mut view, &self.role);
            let id = match child {
                ChildSource::Shared => None,
                ChildSource::Routed(id) => Some(id),
            };
            let mut children = self.observer.children.lock().unwrap();
            children.retain(|(key, _)| *key != id);
            children.push_front((id, view));
            children.truncate(8);
        } else {
            self.observer.observe(messages, tools.as_ref(), &self.role);
        }
        let trace = tracing::enabled!(tracing::Level::DEBUG);
        let stream = self
            .inner
            .chat_stream(
                model,
                messages,
                tools,
                temperature,
                reasoning_effort,
                params,
            )
            .await?;
        if !trace {
            return Ok(stream);
        }
        use futures::StreamExt;
        Ok(Box::pin(stream.inspect(|chunk| {
            if let Ok(StreamChunk::Done {prompt_tokens:Some(input),cached_tokens,..}) = chunk {
                tracing::debug!(provider_input=*input, cached=?cached_tokens,
                    uncached=?cached_tokens.map(|hit| input.saturating_sub(hit)), "provider token usage");
            }
        })))
    }
}

/// Attribution is diagnostic only. Labels in user text never feed back into
/// policy, rendering or fitting. Only fixed category names leave this module.
type Sources<T> = std::collections::BTreeMap<&'static str, T>;
fn sources(
    messages: &[ChatMessage],
    tools: Option<&serde_json::Value>,
) -> (Sources<u32>, Sources<u64>) {
    let mut tokens = Sources::new();
    let mut hashes = Sources::new();
    let mut record = |key: &'static str, text: &str, cost: u32| {
        *tokens.entry(key).or_default() += cost;
        let hash = hashes.entry(key).or_default();
        *hash = xxhash_rust::xxh3::xxh3_64_with_seed(text.as_bytes(), *hash);
    };
    if let Some(tools) = tools {
        let text = tools.to_string();
        record("schemas", &text, est_text(&text));
    }
    for m in messages {
        let text = m.content.as_deref().unwrap_or_default();
        if m.role == Role::System && text.starts_with(crate::session::HOST_PROMPT) {
            let mut source = "contract";
            for line in text.split_inclusive('\n') {
                if line.starts_with("## User instructions — user ") {
                    source = "user_instructions";
                }
                if line.starts_with("## User instructions — project ") {
                    source = "project_instructions";
                }
                if line.trim_end() == "## Rules" {
                    source = "rules";
                }
                record(source, line, est_text(line));
            }
        } else if m.role == Role::System && text.starts_with("## Current session state") {
            let (runtime, guidance) = text
                .split_once(crate::capabilities::GUIDANCE_HEADER)
                .unwrap_or((text, ""));
            record("runtime", runtime, est_text(runtime) + MESSAGE_OVERHEAD);
            if !guidance.is_empty() {
                record(
                    "tool_guidance",
                    guidance,
                    est_text(guidance) + est_text(crate::capabilities::GUIDANCE_HEADER),
                );
            }
        } else if m.notice == Some(NoticeKind::Hidden)
            && text.starts_with(crate::live_context::OBSERVATIONS)
        {
            for line in text.lines() {
                let label = match line.split_once(": ").map(|p| p.0) {
                    _ if line.contains("Partial index (") => "deferred",
                    Some("plugin_context") => "plugins",
                    Some("git") => "git",
                    Some("skill") => "skills",
                    Some("agent") => "subagents",
                    _ if line == "[budget limited]" => "budget_limited",
                    _ => "workspace",
                };
                record(label, line, est_text(line));
            }
        } else {
            let key = match (&m.role, &m.notice) {
                (_, Some(NoticeKind::CompactedMemory)) => "compaction",
                (_, Some(NoticeKind::Host)) => "events",
                (Role::System, _) => "system",
                (Role::Tool, _) => "tool_results",
                _ if crate::session::is_memory_context(m) => "memory",
                _ => "conversation",
            };
            record(
                key,
                text,
                est_text(text) + MESSAGE_OVERHEAD + IMAGE_TOKENS * m.images.len() as u32,
            );
            if let Some(reasoning) = &m.reasoning {
                record("reasoning", reasoning, est_text(reasoning));
            }
            for call in m.tool_calls.iter().flatten() {
                record("calls", &call.name, est_text(&call.name));
                record("calls", &call.arguments, est_text(&call.arguments));
            }
        }
    }
    (tokens, hashes)
}

/// Flat vision cost per attached image — same figure the kernel budgets.
const IMAGE_TOKENS: u32 = 1100;
/// Per-message framing overhead.
const MESSAGE_OVERHEAD: u32 = 4;

/// Estimate a request's composition.
pub(crate) fn estimate(
    messages: &[ChatMessage],
    tools: Option<&serde_json::Value>,
    is_memory: impl Fn(&ChatMessage) -> bool,
) -> ContextBreakdown {
    let mut out = ContextBreakdown {
        tools: est_text(&tools.map(|t| t.to_string()).unwrap_or_default()),
        ..ContextBreakdown::default()
    };
    for m in messages {
        let text = m.content.as_deref().map(est_text).unwrap_or(0);
        let images = m.images.len() as u32 * IMAGE_TOKENS;
        let body = text + images + MESSAGE_OVERHEAD;
        match m.role {
            Role::System => out.system += body,
            Role::Tool => out.tool_results += body,
            Role::User if is_memory(m) => out.memory += body,
            Role::User if m.notice == Some(NoticeKind::Hidden) => out.other += body,
            Role::User => out.user += body,
            Role::Assistant => {
                out.assistant += body;
                out.reasoning += m.reasoning.as_deref().map(est_text).unwrap_or(0);
                out.tool_calls += m
                    .tool_calls
                    .iter()
                    .flatten()
                    .map(|c| est_text(&c.name) + est_text(&c.arguments))
                    .sum::<u32>();
            }
        }
    }
    out
}

/// ASCII chars count 1/4 token each; every non-ASCII char counts 1.
pub(crate) fn est_text(s: &str) -> u32 {
    let quarters: usize = s.chars().map(|c| if c.is_ascii() { 1 } else { 4 }).sum();
    u32::try_from(quarters / 4).unwrap_or(u32::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;
    use husk_llm::types::ToolCall;

    #[test]
    fn live_details_track_removed_sources_without_disclosing_payloads() {
        let observer = RequestObserver::default();
        let message = ChatMessage::user_hidden(format!(
            "{}git: secret-branch",
            crate::live_context::OBSERVATIONS
        ));
        let schema = serde_json::json!([{"function":{"name":"private-name","description":"private-description"}}]);
        observer.observe(&[message], Some(&schema), &Reasons::new());
        let first = observer.live_payload().unwrap();
        assert!(first["sources"]["git"].as_u64().unwrap() > 0);
        assert_eq!(first["changed_sources"], serde_json::json!([]));
        assert!(!first.to_string().contains("secret-branch"));
        assert!(first.get("signatures").is_none());
        assert_eq!(first["message_count"], 1);
        assert_eq!(first["tool_count"], 1);
        assert!(!first.to_string().contains("private-"));
        observer.observe(&[ChatMessage::user("secret-text")], None, &Reasons::new());
        let next = observer.live_payload().unwrap();
        assert!(next["changed_sources"]
            .as_array()
            .unwrap()
            .iter()
            .any(|k| k == "git"));
        assert!(!next.to_string().contains("secret-text"));
        assert_eq!(
            serde_json::from_value::<ContextBreakdown>(next).unwrap(),
            observer.latest().unwrap()
        );
    }

    #[test]
    fn attribution_identifies_equal_size_changes_without_recording_values() {
        let probe = |project| {
            sources(&[
            ChatMessage::system(format!("{}\nfixed\n## User instructions — user (AGENTS.md)\nprivate\n## User instructions — project (AGENTS.md)\n{project}\n## Rules\nrule",crate::session::HOST_PROMPT)),
            ChatMessage::system("## Current session state"),
            ChatMessage::user_hidden(format!("{}git: main\nskill: alpha\nagent: review\n[budget limited]",crate::live_context::OBSERVATIONS)),
            ChatMessage::user("hello"),
        ],None)
        };
        let (cost, first) = probe("abcd");
        let (same, second) = probe("efgh");
        assert_eq!(cost, same);
        for key in [
            "contract",
            "user_instructions",
            "project_instructions",
            "rules",
            "runtime",
            "git",
            "skills",
            "subagents",
            "conversation",
            "budget_limited",
        ] {
            assert!(cost[key] > 0);
            assert_eq!(first[key] != second[key], key == "project_instructions");
        }
    }

    #[test]
    fn splits_a_request_by_role_and_payload() {
        let mut assistant = ChatMessage::assistant("a".repeat(40));
        assistant.reasoning = Some("r".repeat(80));
        assistant.tool_calls = Some(vec![ToolCall {
            id: "call_1".into(),
            name: "read".into(),
            arguments: "x".repeat(36),
        }]);
        let memory = ChatMessage::user_hidden("<memory-context>\nfacts");
        let msgs = vec![
            ChatMessage::system("s".repeat(400)),
            memory.clone(),
            ChatMessage::user("你好"),
            assistant,
            ChatMessage::tool_result("call_1", "t".repeat(200)),
        ];
        let tools = serde_json::json!([{ "name": "read" }]);
        let b = estimate(&msgs, Some(&tools), |m| *m == memory);

        assert_eq!(b.system, 100 + 4);
        assert_eq!(b.user, 2 + 4);
        assert!(b.memory > 0);
        assert_eq!(b.assistant, 10 + 4);
        assert_eq!(b.reasoning, 20);
        assert_eq!(b.tool_calls, 1 + 9);
        assert_eq!(b.tool_results, 50 + 4);
        assert_eq!(b.tools, est_text(&tools.to_string()));
        assert_eq!(b.other, 0);
    }
}
