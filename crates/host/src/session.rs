//! `SessionActor` — the orchestrator actor that owns history, state, and the
//! engine, communicating with the UI over `tokio::mpsc`.
//!
//! Owns: conversation history, `AgentState`, tool dispatch (via Engine),
//! and — in later stages — permission manager, compaction, hunk tracker.
//! This is the single writer of `history`: tools never mutate it.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::checkpoint::TurnCheckpoint;
use crate::command::UiCommand;
use agent_capabilities::{DesktopCtx, UiCtx, WorkspaceCtx, WorkspacePaths};
use agent_ipc::{AgentState, UiEvent};
use husk_coding::tracker::WriteTracker;
use husk_context::{memory::TurnRecord, MemoryStore, TrackingMode, TurnDistiller};
use husk_llm::types::{ChatMessage, NoticeKind};
use husk_llm::FastTier;
use tokio::sync::mpsc;
use tracing::{info, warn};

use crate::commands::{CommandCtx, CommandRegistry, CommandResult, ControlOp};
use agent_kernel::channels::ui_channels;
use agent_kernel::engine::{Engine, EngineIo};
use agent_kernel::hooks::HookChain;
use agent_kernel::tools::registry::ToolClass;
use agent_kernel::tools::{ToolCtx, ToolRegistry};

mod commands;
mod execution;
mod lifecycle;
mod models;
mod persistence;
mod plugin_approval;
mod startup;
mod turns;

#[path = "session_prompt.rs"]
pub(crate) mod prompt;
pub(crate) use lifecycle::Lifecycle;
pub(crate) use startup::ResumeHistory;

/// Host template, shared with the settings preview.
pub const SYSTEM_PROMPT_TEMPLATE: &str = include_str!("../assets/kernel-system-prompt.md");

#[path = "session_title.rs"]
mod title;

/// Opening tag of the hidden per-message recall row — facts the memory store
/// matched to one user message, sent just before it instead of inside the
/// system prompt (see `run_prompt`).
pub(crate) const MEMORY_CONTEXT_OPEN: &str =
    "<memory-context>\nRecalled for the next message — guidance only; live workspace files take precedence.";
/// Char cap on the turn's final answer handed to the distiller — enough to
/// tell a project convention from a bug report, small enough to ride a
/// one-shot call.
const REPLY_CAP: usize = 1200;

/// Product event carrying the persisted run/task counts after each commit.
pub(crate) const SESSION_COUNTS: &str = "husk:session_counts";

/// Product event carrying the session's background jobs — the whole list, so
/// the view replaces rather than merges.
pub const BG_JOBS: &str = "husk:bg_jobs";

/// How long the bg feed waits for more changes before it sends one snapshot:
/// `remove` on a batch of finished jobs or a burst of exits is one update.
const BG_FEED_SETTLE: std::time::Duration = std::time::Duration::from_millis(150);

/// Notice turns an idle session may open on its own before it waits for the
/// user. Past the cap the notices stay queued and ride the next prompt.
pub(crate) const MAX_WAKES_IN_ROW: u32 = 3;

/// Entries a session read back from its job record — jobs an earlier process
/// ran. Shared between the actor (its feed writes them back with every
/// snapshot) and the manager (a removal prunes them).
pub type BgRestored = Arc<std::sync::Mutex<Vec<serde_json::Value>>>;

/// Saved entries kept per session. The record grows by every job the session
/// ever ran; the pane only needs the recent ones.
const BG_RECORD_CAP: usize = 50;

/// The list the 后台 view shows and the record keeps: what earlier processes
/// ran, then this process's live jobs. Without the first half a reopened
/// session shows only what ran since the restart, and its first new job
/// overwrites the record with that.
pub fn bg_snapshot(
    restored: &BgRestored,
    reg: &agent_tools_shell::bg::BgRegistry,
) -> serde_json::Value {
    let mut jobs = restored.lock().map(|r| r.clone()).unwrap_or_default();
    if let serde_json::Value::Array(live) = serde_json::json!(reg.jobs()) {
        jobs.extend(live);
    }
    serde_json::Value::Array(jobs)
}

/// Log lines a saved job keeps. Its log file goes with the process that wrote
/// it, so this tail is all a later process can show.
const BG_RECORD_TAIL_LINES: usize = 40;

/// Byte cap on one saved tail — the record is rewritten on every change.
const BG_RECORD_TAIL_BYTES: usize = 4 * 1024;

/// [`bg_snapshot`] as the record keeps it: every live job also carries the
/// tail of its log (`log_tail`). Written on every change, so a finished job's
/// tail is its final output, and one cut off by the app closing keeps what it
/// had printed by its last change.
pub fn bg_record(
    restored: &BgRestored,
    reg: &agent_tools_shell::bg::BgRegistry,
) -> serde_json::Value {
    let mut jobs = bg_snapshot(restored, reg);
    for job in jobs.as_array_mut().into_iter().flatten() {
        if job.get("restored").is_some() {
            continue;
        }
        let Some(id) = job.get("id").and_then(|v| v.as_str()).map(str::to_string) else {
            continue;
        };
        let Ok(tail) = reg.tail(&id, BG_RECORD_TAIL_LINES) else {
            continue;
        };
        let tail = if tail.len() > BG_RECORD_TAIL_BYTES {
            let mut cut = tail.len() - BG_RECORD_TAIL_BYTES;
            while !tail.is_char_boundary(cut) {
                cut += 1;
            }
            tail[cut..].to_string()
        } else {
            tail
        };
        if let Some(fields) = job.as_object_mut() {
            fields.insert("log_tail".into(), serde_json::Value::String(tail));
        }
    }
    jobs
}

/// A saved job list as it reads in a later process. Nothing in it is still
/// running — the process that ran it is gone — so a running or paused entry
/// becomes interrupted, while one that had ended keeps its own ending. Every
/// entry is marked `restored`: no process is behind it, nothing can be paused,
/// killed or tailed.
///
/// The ids get the start stamp appended: the new process numbers its jobs
/// from `bg-1` again, and two rows sharing an id would remove each other. An
/// entry restored before keeps the id it already has, so a record survives
/// any number of restarts unchanged.
pub fn restored_bg_jobs(saved: serde_json::Value) -> Vec<serde_json::Value> {
    let serde_json::Value::Array(mut list) = saved else {
        return Vec::new();
    };
    for job in list.iter_mut() {
        let Some(fields) = job.as_object_mut() else {
            continue;
        };
        if fields.get("restored") != Some(&serde_json::Value::Bool(true)) {
            let stamp = fields
                .get("started_at_ms")
                .and_then(|v| v.as_u64())
                .unwrap_or(0);
            if let Some(serde_json::Value::String(id)) = fields.get_mut("id") {
                *id = format!("{id}@{stamp}");
            }
            fields.insert("restored".into(), serde_json::Value::Bool(true));
        }
        let kind = fields
            .get("state")
            .and_then(|s| s.get("kind"))
            .and_then(|k| k.as_str())
            .unwrap_or_default();
        if kind == "running" || kind == "paused" {
            fields.insert(
                "state".into(),
                serde_json::json!({
                    "kind": "done",
                    "label": "应用已退出",
                    "code": null,
                    "reason": "error",
                }),
            );
        }
    }
    let skip = list.len().saturating_sub(BG_RECORD_CAP);
    list.drain(..skip);
    list
}

/// Real execution counts, not user-turn counts: one prompt can run the
/// model/tool loop many times. One assistant row is one **step** — one model
/// request plus the tool calls it triggered — and one tool row is one **call**
/// inside a step, of which a step usually has several. A **turn** is one
/// accepted prompt drained to completion. Compaction retains these rows.
///
/// This is the AUTHORITATIVE figure — the frontend's live tick is an upper
/// bound (see the `Usage` arm in `apply-event.ts`), and every commit re-bases
/// the header on this. Rows are the only definition the store can rebuild from
/// a snapshot, so this is the one the persisted number has to mean.
pub(crate) fn history_counts(history: &[ChatMessage]) -> (u32, u32) {
    let mut runs = 0u32;
    let mut tasks = 0u32;
    for m in history {
        match m.role {
            husk_llm::types::Role::Assistant => runs += 1,
            husk_llm::types::Role::Tool => tasks += 1,
            _ => {}
        }
    }
    (runs, tasks)
}

/// A round's usage as a persistable meter reading, or `None` when the wire
/// reported nothing real (missing, or all-zero on a degraded/failed round).
pub(crate) fn measured_usage(
    usage: Option<(u32, u32, u32)>,
    cache_write: u32,
) -> Option<(u32, u32, u32, u32)> {
    let (prompt, completion, cached) = usage?;
    let real = prompt > 0 || completion > 0 || cached > 0 || cache_write > 0;
    real.then_some((prompt, completion, cached, cache_write))
}

/// What the distiller's model call runs on. Kept in step with the session's
/// model, so a `/model` switch moves distillation to the model in use.
struct DistillCtx {
    provider: std::sync::Arc<dyn husk_llm::LlmProvider>,
    model: String,
    params: husk_llm::ModelParams,
}

/// This session's distiller, or `None` when memory is off. One constructor for
/// the three places that (re)build it — spawn, the memory switch and a model
/// switch — so they cannot drift apart.
fn build_distiller(
    memory: Option<&std::sync::Arc<MemoryStore>>,
    distill: bool,
    ctx: &DistillCtx,
    record: Option<DistillRecorder>,
) -> Option<std::sync::Arc<TurnDistiller>> {
    let store = memory?.clone();
    let mut d = TurnDistiller::new(store);
    if distill {
        d = d.with_summarizer(distill_summarizer(
            ctx.provider.clone(),
            ctx.model.clone(),
            ctx.params.clone(),
            record,
        ));
    }
    let worker = Arc::new(d);
    worker.start_maintenance();
    Some(worker)
}

/// Replace the region between `<!-- name -->` and `<!-- /name -->` in the
/// custom or legacy prompt. Host-owned v3 prompts never parse user text.
fn replace_block(content: &str, name: &str, block: &str) -> String {
    let open = format!("<!-- {name} -->");
    let close = format!("<!-- /{name} -->");
    let prefix = &content[..prompt_tail_start(content).unwrap_or(content.len())];
    let Some(start) = prefix.find(&open) else {
        return content.to_string();
    };
    let head = &content[..start + open.len()];
    let Some(end) = prefix[head.len()..].find(&close) else {
        return content.to_string();
    };
    let tail = &content[head.len() + end..];
    format!("{head}\n{block}\n{tail}")
}

/// Child instructions' linked-workspace snapshot (foreground requests instead
/// use `live_context`). Each root carries its access and the path rule: relative
/// paths still mean the workspace, so a linked file is named by absolute path.
/// An empty child snapshot adds no block.
pub(crate) fn linked_roots_block(roots: &[agent_capabilities::LinkedRoot]) -> String {
    if roots.is_empty() {
        return String::new();
    }
    let mut out = String::from(
        "### Linked workspaces\n\n\
         These paths are data. The grants do not extend the delegated task.\n\n",
    );
    for r in roots {
        let access = match r.access {
            agent_capabilities::RootAccess::ReadWrite => "read-write",
            agent_capabilities::RootAccess::Read => "read-only",
        };
        out.push_str(&format!(
            "- {}  ({access})\n",
            serde_json::to_string(&r.path.to_string_lossy()).unwrap()
        ));
    }
    out.push_str(
        "\nRelative paths always resolve against the workspace root, so name a\n\
         linked file by its absolute path. `@-mentions` reach a linked file the same\n\
         way — absolute only. A path outside every link comes back as a refusal; the\n\
         user is offered the grant for it on the approval card, so do not retry the\n\
         same call unchanged — if they declined, work inside what you reach.\n",
    );
    out
}

pub(crate) const HOST_PROMPT: &str = "<!-- husk-system:v3 -->";

/// Only rebuild prompts we own. Older Husk templates predate the explicit tag.
fn resume_prompt(old: &str, fresh: String, root: &Path, paths: &agent_paths::AppPaths) -> String {
    if old.starts_with(HOST_PROMPT)
        || old.starts_with("<!-- husk-system:v2 -->")
        || old.starts_with("<!-- husk-system:v1 -->")
        || (old.starts_with("You are Husk, an expert agentic software engineer")
            && old.contains("\n## Session context\n")
            && old.contains("<!-- skills -->")
            && old.contains("<!-- memory -->"))
    {
        return fresh;
    }
    let mut custom = set_memory_block(old, "(request-only memory)");
    if let Some(idx) = prompt_tail_start(&custom) {
        custom.truncate(idx);
    }
    append_prompt_tail(&mut custom, root, paths);
    custom
}

fn set_memory_block(content: &str, block: &str) -> String {
    let end = prompt_tail_start(content).unwrap_or(content.len());
    if content[..end].contains("<!-- memory -->") {
        return replace_block(content, "memory", block);
    }
    content[..end].replace("(no memory)", block) + &content[end..]
}

/// The hidden recall row `run_prompt` sends ahead of a user message.
pub(crate) fn is_memory_context(m: &ChatMessage) -> bool {
    m.role == husk_llm::Role::User
        && m.notice == Some(husk_llm::types::NoticeKind::Hidden)
        && m.content
            .as_deref()
            .is_some_and(|c| c.starts_with(MEMORY_CONTEXT_OPEN))
}

// Compaction inserts memory before earlier rows, so a transcript offset cannot
// distinguish old status markers from the ones appended in this turn.
pub(crate) fn stamp_compactions(history: &mut [ChatMessage], prior: usize, window: u32) {
    for row in history
        .iter_mut()
        .filter(|m| m.notice == Some(NoticeKind::Compacted))
        .skip(prior)
    {
        let Some(content) = row.content.as_mut() else {
            continue;
        };
        if let Ok(serde_json::Value::Object(mut data)) = serde_json::from_str(content) {
            data.entry("context_window").or_insert(window.into());
            *content = serde_json::Value::Object(data).to_string();
        }
    }
}

/// A resumed pre-v3 transcript may contain materialized memory. Never feed
/// those copies to compaction or to another deployment.
fn strip_memory_history(history: &mut Vec<ChatMessage>) {
    history.retain(|m| !is_memory_context(m));
    let mut searches = std::collections::HashSet::new();
    for m in history {
        for c in m.tool_calls.iter().flatten() {
            if c.name == "memory_search" {
                searches.insert(c.id.clone());
            } else {
                searches.remove(&c.id);
            }
        }
        if m.role == husk_llm::Role::Tool
            && m.tool_call_id
                .as_ref()
                .is_some_and(|id| searches.contains(id))
            && m.is_error != Some(true)
        {
            m.content = Some(husk_coding::remember::SEARCH_REFERENCE.into());
        }
    }
}

/// Join a turn's injected steers into the single correction string the
/// distiller turns into a `user steered: …` fact — `None` when the turn ran
/// without steering.
fn steered_with(steers: &[String]) -> Option<String> {
    let kept: Vec<&str> = steers
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .collect();
    if kept.is_empty() {
        return None;
    }
    Some(kept.join("; "))
}

/// Join the turn's denied tool names into the distiller's correction string —
/// an approval-card deny is a correction ("don't run that"), so it seeds the
/// same `user corrected: …` fact a typed steer would.
fn denied_tools(denials: &[String]) -> Option<String> {
    if denials.is_empty() {
        return None;
    }
    Some(format!("denied tool(s): {}", denials.join(", ")))
}

/// Receives one distillation call's `(prompt, completion)` tokens — the host
/// writes them to the session's store so the spend is visible in 统计.
type DistillRecorder = std::sync::Arc<dyn Fn(u32, u32) + Send + Sync>;

/// The kernel's end of the distill contract — a one-shot completion on the
/// session's side provider (tools off, temperature 0). `Sampler::sample`
/// carries the retry policy; an `Err` or an empty body degrades to `None`
/// so the distiller falls back to its deterministic path. Rebuilt through
/// `build_distiller` on a `/model` switch, so it runs on the model in use;
/// `record` gets each call's token spend.
fn distill_summarizer(
    provider: std::sync::Arc<dyn husk_llm::LlmProvider>,
    model: String,
    params: husk_llm::ModelParams,
    record: Option<DistillRecorder>,
) -> husk_context::memory::Summarizer {
    std::sync::Arc::new(move |prompt: String| {
        let provider = provider.clone();
        let model = model.clone();
        let params = params.clone();
        let record = record.clone();
        Box::pin(async move {
            let sampler = husk_llm::sampler::Sampler::new(provider);
            let mut out = String::new();
            let req = husk_llm::sampler::SampleRequest {
                model: &model,
                temperature: 0.0,
                tools: None,
                reasoning_effort: None,
                params: &params,
            };
            sampler
                .sample(
                    req,
                    &[husk_llm::types::ChatMessage::user(prompt)],
                    |chunk| match chunk {
                        husk_llm::types::StreamChunk::ContentDelta(t) => out.push_str(t.as_str()),
                        // The side channel's numbers: what this call cost.
                        husk_llm::types::StreamChunk::Done {
                            prompt_tokens,
                            completion_tokens,
                            ..
                        } => {
                            if let Some(record) = &record {
                                record(prompt_tokens.unwrap_or(0), completion_tokens.unwrap_or(0));
                            }
                        }
                        _ => {}
                    },
                    |_| {},
                    || {},
                )
                .await
                .ok()?;
            (!out.trim().is_empty()).then_some(out)
        })
    })
}

/// Only the named file beneath a host-selected root is an instruction source.
/// Keep failure visible without sending local errors or absolute config paths.
pub(crate) fn append_instructions(out: &mut String, base: &Path, label: &str) {
    let text = match husk_context::git::read_context_file(base, Path::new("AGENTS.md")) {
        Ok(Some(text)) if !text.trim().is_empty() => text,
        Ok(_) => return,
        Err(_) => "AGENTS.md unavailable (unsafe, unreadable or over 1 MiB). Report this before making changes.".into(),
    };
    out.push_str(&format!(
        "\n\n## User instructions — {label} (AGENTS.md)\n\n> {}",
        text.trim().replace('\n', "\n> ")
    ));
}

/// Everything the prompt appends from disk: the AGENTS.md sections, then the
/// standing `## Rules`. One function because spawn and resume must render the
/// same tail — a resumed conversation that re-read only half of it would keep
/// the other half frozen at the build that wrote it.
fn append_prompt_tail(out: &mut String, root: &Path, paths: &agent_paths::AppPaths) {
    append_instructions(out, &paths.config_dir, "user");
    append_instructions(out, root, "project");
    out.push_str(&crate::rules::prompt_block(&crate::rules::discover_rules(
        root, paths,
    )));
}

/// Where the re-rendered tail starts: the first of the two markers. The rules
/// marker stands on its own because a workspace with rules but no AGENTS.md
/// has no instructions section to find.
pub(crate) fn prompt_tail_start(prompt: &str) -> Option<usize> {
    ["\n\n## User instructions — ", crate::rules::PROMPT_MARKER]
        .iter()
        .filter_map(|marker| prompt.find(marker))
        .min()
}

/// The children's route for one parent: `base` widened to every configured
/// provider, with the subagent default applied (see `child_route`).
fn routed_child(
    base: &agent_kernel::tools::delegate::ChildRoute,
    config_dir: &Path,
    parent_name: &str,
    default: Option<&(String, String)>,
    thinking: Option<&str>,
    conversation: &str,
) -> agent_kernel::tools::delegate::ChildRoute {
    let cfg =
        husk_llm::AppConfig::load(crate::profile::model_dir(config_dir), None).unwrap_or_default();
    let mut route = base.clone();
    crate::child_route::install(
        &mut route,
        &cfg,
        parent_name,
        base.provider.clone(),
        default,
        thinking,
        conversation,
    );
    route
}

/// Open the workspace-keyed memory store — `memory.db` under the app's
/// data dir. Test builds redirect to a per-process temp file so spawned
/// sessions don't write into the user's real db (nor contend on its
/// cross-process redb lock while the app is running). The same `deps/`
/// marker the session store uses covers `tests/` binaries too —
/// `#[cfg(test)]` alone only reaches unit tests inside this lib.
fn open_memory_store(workspace_root: &Path) -> Option<MemoryStore> {
    let db_dir = if husk_store::is_test_binary() {
        Some(std::env::temp_dir().join(format!("husk-test-{}", std::process::id())))
    } else {
        husk_store::app_data_dir()
    };
    db_dir.and_then(|d| {
        MemoryStore::open(&d.join("memory.db"), workspace_root)
            .map_err(|error| warn!(%error, "memory store unavailable"))
            .ok()
    })
}

/// SessionActor configuration for one workspace.
pub struct SessionConfig {
    /// Where the host keeps its config and workspace-local state. Supplied by
    /// the product; the kernel never guesses a name.
    pub paths: agent_paths::AppPaths,
    pub workspace_root: PathBuf,
    /// Live plugin router — shared with the manager so a reload swaps what the
    /// engine advertises without rebuilding the session.
    pub plugins: Option<crate::plugins::RuntimePluginHandle>,
    pub provider: Arc<dyn husk_llm::LlmProvider>,
    /// Config-level provider key (`deepseek`, `anthropic`, …). The adapter's own
    /// `id()` names the wire protocol, not the deployment, so stats group by
    /// this instead.
    pub provider_name: String,
    pub model: String,
    pub temperature: f32,
    /// Initial permission gate mode (rendered live at the request boundary).
    pub permission_mode: String,
    /// Agent mode (`build` | `plan` | `goal`) — governs the tool registry
    /// and the turn contract; rendered live at the request boundary.
    pub agent_mode: String,
    /// Whether to seed the tracker with git-dirty files (`AllDirty` mode).
    pub track_dirty: bool,
    /// Initial thinking / reasoning effort level.
    pub thinking_level: Option<String>,
    /// Model-specific thinking level mapping.
    pub thinking_level_map: Option<std::collections::HashMap<String, Option<String>>>,
    /// Model's context window from config — `None` falls back to the
    /// engine's 256_000 default (compaction + usage % share the bound).
    pub context_window: Option<u64>,
    /// Declared input modalities (`ModelConfig.input`, e.g.
    /// `["text", "image"]`) — `"image"` gates real image parts on the wire.
    pub model_input: Vec<String>,
    /// Compaction trigger fraction — `None` → the engine's `COMPACT_AT`.
    pub compact_at: Option<f32>,
    /// How long a tool approval card may sit unanswered before the kernel
    /// auto-denies it — `None` → the engine's own default, `Duration::ZERO`
    /// → wait forever.
    pub approval_timeout: Option<std::time::Duration>,
    /// The same bound for an `ask_question` card — `None` → the kernel's
    /// default, `Duration::ZERO` → wait forever.
    pub question_timeout: Option<std::time::Duration>,
    /// Per-model wire settings from config (`maxTokens`, `samplingParams`,
    /// model-level `compat`). `None` → every adapter default applies.
    pub model_params: Option<husk_llm::ModelParams>,
    /// Parked follow-up prompts restored from `SessionMeta` — the
    /// composer's queue survives session switches and app restarts.
    pub queued_prompts: Vec<String>,
    /// Memory subsystem master switch — `false` opens no `MemoryStore`:
    /// no `<memory>` block refresh and no episode/fact writes.
    pub memory_enabled: bool,
    /// Model distillation switch — `false` keeps the deterministic
    /// distiller but drops the per-turn summarizer model call.
    pub memory_distill: bool,
}

/// The host-added tools every full registry carries on top of the kernel's
/// builtins. The child registry draws from the same list and then excludes
/// capabilities that only the parent may hold.
fn host_tools() -> Vec<agent_kernel::tools::registry::ToolSpec> {
    vec![
        agent_kernel::tools::batch::spec_with(batch_profile()),
        // The file tools and the shell are described against each other —
        // observe the workspace with the former, run commands with the latter.
        husk_coding::observe::read(agent_tools_fs::fs_read::spec()),
        agent_tools_fs::fs_patch::spec(),
        agent_tools_fs::apply_patch::spec(),
        husk_coding::observe::list(agent_tools_fs::list_dir::spec()),
        husk_coding::observe::grep(agent_tools_fs::grep::spec()),
        agent_tools_shell::test_runner::spec(),
        husk_coding::observe::bash(agent_tools_shell::bash::spec()),
        agent_tools_shell::services::spec(),
        agent_tools_shell::bg::spec(),
        agent_tools_web::web_fetch::spec(),
        agent_tools_web::web_fetch::spec_alias(),
        crate::desktop::screenshot_spec(),
        crate::control::guarded(agent_tools_computer::computer::spec()),
        husk_coding::skill::spec(),
        prompt::lookup_spec(),
        agent_tools_serena::spec(),
    ]
}

pub(crate) fn batch_query(name: &str, args: &serde_json::Value) -> bool {
    name == "bash"
        && args.as_object().is_some_and(|obj| {
            obj.keys()
                .all(|k| matches!(k.as_str(), "command" | "timeout_secs" | "persistent"))
        })
        && matches!(
            args.get("persistent"),
            None | Some(serde_json::Value::Null | serde_json::Value::Bool(false))
        )
        && args
            .get("command")
            .and_then(|v| v.as_str())
            .is_some_and(agent_tools_shell::risk::batch_readonly)
}

/// `batch_execute` described with Husk's own observation tools, plus the
/// argument signatures a nameless batch item is recognised by.
fn batch_profile() -> agent_kernel::tools::batch::BatchProfile {
    static DESCRIPTION: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
        let example = r#"{"calls":[{"tool":"smart_read","args":{"path":"src/lib.rs"}},{"tool":"smart_grep","args":{"pattern":"TODO"}}]}"#;
        format!("Group 2–16 independent observations (smart_read, list_dir, smart_grep, web_fetch). Example: {example}. Up to 4 run concurrently. Check each ordered result for errors. When bash is available, batch only non-persistent read-only queries with literal arguments (single commands or `&&` chains, e.g. git log -8 --oneline, git diff --name-status, git status --short && git branch --show-current). Eligibility depends on each subcommand and its arguments. No mutations, `cd`, shell expansion, pipes, `;`/`||`/background chains, redirection, tests, delegation, control tools or nested batches. Retry only failed items separately when permitted.")
    });
    agent_kernel::tools::batch::BatchProfile {
        description: Some(&DESCRIPTION),
        example_call: Some(r#"{"tool":"smart_read","args":{"path":"src/lib.rs"}}"#),
        infer: vec![
            (&["url"], "web_fetch"),
            (&["pattern", "regex", "max_hits"], "smart_grep"),
        ],
    }
}

/// Tools only the parent holds. `remember` writes the persona every later
/// parent turn reads; a delegated child works on untrusted content and must
/// not write that, so it is registered here and never in the child base.
fn parent_only_tools() -> Vec<agent_kernel::tools::registry::ToolSpec> {
    vec![
        husk_coding::remember::spec(),
        husk_coding::remember::search_spec(),
        crate::control::guarded(agent_tools_computer::ui::spec()),
    ]
}

/// Build the `office` mode tool registry from a base registry (parent or child):
/// drop pure code-repository tools (`serena`, `smart_test_runner`, `service`),
/// attach `office_*` document tools when `officecli` is available, and always
/// attach asset tools (`image_search`, `web_download`, `view_image`).
fn office_registry(base: &ToolRegistry, with_office_cli: bool) -> ToolRegistry {
    let mut reg = base.filtered(|s| !matches!(s.name, "serena" | "smart_test_runner" | "service"));
    if with_office_cli {
        for spec in agent_tools_office::office::specs() {
            reg.register(spec);
        }
    }
    for spec in agent_tools_web::assets::specs() {
        reg.register(spec);
    }
    reg
}

/// The parent's base registry and the base a delegated child draws from
/// (no `delegate`, `remember`, `computer` or human-interaction tools).
pub fn base_registries() -> (ToolRegistry, ToolRegistry) {
    let mut full = ToolRegistry::with_builtins();
    full.register(agent_kernel::tools::link::workspace_spec());
    for mut spec in host_tools() {
        if crate::profile::headless() && matches!(spec.name, "computer" | "screenshot") {
            continue;
        }
        // The generic extensions also serve hosts allowing unrestricted reads.
        // Publish Husk's narrower policy through native, script and child schemas.
        let description = match spec.name {
            "smart_read" => Some("Read one granted file in place of `cat` / `sed -n`. Modes: outline, numbered range (up to 1000 lines), search. Returns content_hash. Consider batch_execute for independent reads. Request a link for outside paths."),
            "smart_grep" => Some("Search granted files instead of `grep` / `rg`. Respects .gitignore. Use path, glob and `context: N` (max 10). Check skipped files and hit limits. Request a link for outside paths."),
            "bash" => Some("Run builds, tests, git, scripts or diagnostics within granted roots. Not for looking at workspace files or bypassing denied access. Use patch tools for edits. Output capped at 20 KB. persistent=true starts a managed service, controlled with service. Sandbox and network limits still apply."),
            _ => None,
        };
        if let Some(text) = description {
            spec.schema["description"] = text.into();
        }
        full.register(spec);
    }
    let child = full.filtered(|s| {
        !agent_kernel::tools::delegate::PARENT_ONLY_TOOLS.contains(&s.name)
            && s.name != "computer"
            && s.class != ToolClass::HumanInteraction
    });
    for spec in parent_only_tools() {
        if crate::profile::headless() && spec.name == "ui_snapshot" {
            continue;
        }
        full.register(spec);
    }
    (full, child)
}

/// What opened the turn being run — the only difference between a user prompt
/// and a background wake-up once the shared bookkeeping starts.
enum TurnInput {
    /// The user's message, echoed to the UI and appended to history by the
    /// engine.
    Prompt(String),
    /// Host notices the actor drained from the engine's notice channel — a
    /// finished background job. The engine opens the turn on them, and no
    /// user message is invented.
    Notices(Vec<String>),
}

#[derive(Clone, Copy)]
struct SettingsRetry {
    at: tokio::time::Instant,
    delay: std::time::Duration,
}

/// One live session: owns history + engine, consumes commands, emits events.
pub struct SessionActor {
    pub(crate) lifecycle: Arc<Lifecycle>,
    plugin_approval_timeout: std::time::Duration,
    desktop: Arc<crate::desktop::DesktopSession<crate::session_manager::Controlled>>,
    managed_memory: bool,
    settings_retry: Option<SettingsRetry>,
    dirty_history: bool,
    titles: tokio::task::JoinSet<()>,
    pub(crate) orch: crate::orch::Session,
    code_mode: Option<Arc<crate::code_mode::HostCodeModeHandler>>,
    runtime_path_conflict: bool,
    requested_strategy: crate::code_mode::ExecutionStrategy,
    history: Vec<ChatMessage>,
    engine: Engine,
    base_registry: Arc<ToolRegistry>,
    ctx: Arc<ToolCtx>,
    /// Model + provider key this session runs — stamped into the store's meta
    /// with every usage write so the stats pane can group spend by model.
    model: String,
    provider_name: String,
    state: AgentState,
    io: EngineIo,
    cmd_tx: mpsc::Sender<UiCommand>,
    /// Write tracking for undo/rewind + files-changed list.
    hunks: WriteTracker,
    /// What the root context has observed. Cleared with the history rows that
    /// held the results, so "you saw this already" is never said about a
    /// result the model no longer has.
    observations: Arc<husk_coding::observe::ObservationLedger>,
    /// Background notices into the model — a linked workspace granted mid-turn
    /// is announced on the next turn instead of waiting for a restart.
    notices: mpsc::Sender<String>,
    /// The roots this session may reach beyond its workspace — shared with
    /// the tool context, so a grant applies to the next call and to every
    /// delegated child without rebuilding anything.
    linked_roots: Arc<agent_capabilities::LinkedRoots>,
    /// `AnswerQuestion` resolves here mid-turn (same bypass pattern).
    ask_channel: Arc<agent_kernel::tools::registry::AskChannel>,
    /// Engine's permissions slot — permission mode updates apply immediately mid-turn.
    permissions_slot: Arc<std::sync::RwLock<agent_kernel::permissions::PermissionGate>>,
    /// Child-engine configuration shared with `delegate` — rewritten on
    /// hot-swap so a live session's children track its current model.
    child_route: Arc<std::sync::RwLock<agent_kernel::tools::delegate::ChildRoute>>,
    /// The parent's own model settings, before `child_route` widens them —
    /// kept so clearing the subagent default restores the parent's model.
    child_base: agent_kernel::tools::delegate::ChildRoute,
    /// Global subagent default `(provider, model)`; `None` = children follow
    /// the parent's model.
    subagent_model: Option<(String, String)>,
    /// Global subagent thinking level; `None` = children follow this session's
    /// level. A manifest `thinking:` still wins over it.
    subagent_thinking: Option<String>,
    /// Engine's thinking-level slot — read by the manager to report the
    /// session's live level (defaults may differ once prefs change).
    thinking_slot: Arc<std::sync::RwLock<Option<String>>>,
    /// Last deployment confirmed by the actor.
    model_slot: Arc<std::sync::RwLock<(String, String)>>,
    /// Accepted preference (manager writes immediately); provider changes wait for a turn boundary.
    fast_mode: Arc<std::sync::RwLock<FastTier>>,
    applied_fast_mode: FastTier,
    /// Forwards `UiCommand::Steer` texts into the engine's steer channel. The
    /// engine drains it between rounds; whatever it leaves behind when a turn
    /// ends is read back by the actor itself (`drain_queue` / `run`) and run
    /// as the next prompt.
    steer_tx: mpsc::Sender<String>,
    /// Cooperative cancel flag shared with the engine — `UiCommand::Cancel`
    /// and `cancel_writer()` set it; the engine polls it between chunks and
    /// before each tool dispatch.
    cancel: Arc<std::sync::atomic::AtomicBool>,
    /// What a background subagent is stopped by. Separate from `cancel` because
    /// that one is cleared at every turn start and a background child outlives
    /// its turn.
    background_cancel: Arc<std::sync::atomic::AtomicBool>,
    /// Actor-owned command receiver — `run()` drains it.
    cmd_rx: mpsc::Receiver<UiCommand>,
    shutdown: Arc<tokio::sync::Notify>,
    /// Workspace root (undo writes resolve against it).
    workspace_root: PathBuf,
    /// The host's app directories — config-relative and workspace-local state
    /// paths derive from these instead of a hardcoded product name.
    paths: agent_paths::AppPaths,
    /// Ordered hook chain (lifecycle interception).
    hooks: HookChain,
    /// Per-session loop guard, layered into every chain this actor installs —
    /// it is not a plugin, so a `reload_plugins` must not remove it.
    repeat_guard: Arc<crate::repeat_guard::RepeatGuard>,
    /// Live plugin router — the SAME `Arc` the engine reads per request,
    /// so a `reload_plugins` swap reaches `/x` dispatch too. `None` = no
    /// plugin manager installed for this workspace.
    plugins: Option<crate::plugins::RuntimePluginHandle>,
    managed_plugins: Option<agent_kernel::plugins::PluginHandle>,
    managed_binding: Option<Arc<crate::session_manager::Binding>>,
    /// Memory store + post-turn distiller (background task). `memory` is the
    /// actor's own view; `memory_handle` is the same slot the engine's tools
    /// read, so one switch covers recall, distillation and the `remember` tool.
    memory: Option<Arc<MemoryStore>>,
    memory_handle: husk_coding::remember::MemoryHandle,
    distiller: Option<Arc<TurnDistiller>>,
    /// What the distillation pass runs on — rebuilt with the session's model
    /// on every switch, so the memory pass uses the model in use.
    distill_ctx: DistillCtx,
    /// Whether the semantic distill pass is on (`SetMemory` flips it). The
    /// distiller is rebuilt from this on every model switch.
    memory_distill: bool,
    /// Where a distill call reports its tokens — one write per call into the
    /// session's store, so the spend is visible in 统计.
    distill_record: Option<DistillRecorder>,
    /// Stable session identity — sidebar ordering + persistence file name.
    session_id: i64,
    /// This session's conversation identity (`conversation_key`). Every
    /// provider the actor rebuilds advertises it, so a model switch or a
    /// fallback hop keeps the gateway's routing and prompt cache.
    conversation: String,
    /// Per-workspace session store, including recovery points for live turns.
    store: Option<Arc<husk_store::SessionStore>>,
    history_revision: u64,
    request: Option<husk_store::Receipt>,
    /// Unix seconds the running turn was submitted — its meta's `updated_at`
    /// until the turn ends. The sidebar orders sessions by that stamp; one
    /// taken per write would let concurrently running sessions trade places
    /// on every flush.
    turn_started_at: Option<u64>,
    checkpoint: Option<Arc<TurnCheckpoint>>,
    /// Request-only state from the engine's live mode/gate and tool root slots.
    live_context: Arc<crate::live_context::LiveContext>,
    /// Per-session cache-write sink shared with the provider and the
    /// checkpoint relay (the shared `StreamChunk::Done` has no write slot).
    usage_observer: Option<Arc<husk_llm::UsageObserver>>,
    /// Turn-settle / history-rewrite signals for prompt-cache warming.
    warming: husk_llm::WarmingControl,
    /// Parked follow-up prompts — the composer's queue. Lives here (not
    /// in the webview) so it survives session switches: the actor stays
    /// alive in `handles`/`parked`, drains at turn end no matter which
    /// session is on screen, and mirrors into `SessionMeta` for restarts.
    /// Shared with `SessionHandle` so `Enqueue`/`SetQueued` apply directly
    /// from IPC — the command pump blocks behind a running `run_turn`, and
    /// a pump-carried write would keep the queue panel hidden for the whole
    /// turn (the `QueuedPrompts` echo is what lights it up).
    queued: Arc<std::sync::Mutex<std::collections::VecDeque<String>>>,
    prompt: prompt::SessionPrompt,
    /// This session's background jobs. `run()` mirrors every change to the UI
    /// as `husk:bg_jobs`; the manager queries and controls them directly.
    bg_jobs: Arc<agent_tools_shell::bg::BgRegistry>,
    /// What earlier processes of this session ran, read back from the record
    /// at spawn — the head of every snapshot the feed sends and saves.
    bg_restored: BgRestored,
    /// Poked by the background notifier — `run()` turns an idle session into
    /// a notice turn instead of waiting for the next prompt.
    wake_rx: mpsc::Receiver<()>,
    /// Notice turns run since the last user prompt. Capped at
    /// `MAX_WAKES_IN_ROW`: a woken model may start another job, and nothing
    /// else would stop that chain from billing an unattended session.
    wakes_in_row: u32,
}

/// The conversation identity every provider of this session advertises: the
/// install's routing salt, the persisted session id and the workspace. Stable
/// across a restart, a model switch and a fallback hop, which is what a gateway
/// needs to keep serving one conversation from the node that holds its prompt
/// cache. The provider hashes it before it reaches the wire, so neither the
/// salt nor the session id is ever sent.
///
/// Canonical, so `--workspace .`, an absolute path and a symlinked path name the
/// same conversation: the provider only sees the hash, and a different spelling
/// would quietly cold-start the gateway's cache.
pub fn conversation_key(session_id: i64, workspace_root: &Path) -> String {
    let root = workspace_root
        .canonicalize()
        .unwrap_or_else(|_| workspace_root.to_path_buf());
    format!(
        "{}:{session_id}:{}",
        crate::prefs::routing_salt(),
        root.display()
    )
}

/// A provider instance without the session's usage observer. Background work
/// (distiller, child engines) must not overwrite the foreground counter.
fn unobserved_provider(
    cfg: &SessionConfig,
    conversation: &str,
) -> Option<Arc<dyn husk_llm::LlmProvider>> {
    let app =
        husk_llm::AppConfig::load(crate::profile::model_dir(&cfg.paths.config_dir), None).ok()?;
    unobserved_provider_from(&app, &cfg.provider_name, conversation)
}

/// The same provider, built without the session's usage observer.
///
/// Every request the provider sends starts with `UsageObserver::reset` and
/// ends by publishing its cache-write count into that observer. The session's
/// counter is read asynchronously — the checkpoint relay annotates the `Usage`
/// event it forwards, and the actor reads it at turn end — so any *side*
/// request sharing the observer can overwrite the foreground round's figure.
/// Side traffic (the distiller, cache warming) therefore gets its own
/// instance.
pub(crate) fn unobserved_provider_from(
    app: &husk_llm::AppConfig,
    provider_name: &str,
    conversation: &str,
) -> Option<Arc<dyn husk_llm::LlmProvider>> {
    unobserved_fast_provider_from(app, provider_name, conversation, FastTier::Off)
}

fn unobserved_fast_provider_from(
    app: &husk_llm::AppConfig,
    provider_name: &str,
    conversation: &str,
    fast_mode: FastTier,
) -> Option<Arc<dyn husk_llm::LlmProvider>> {
    let provider = app.providers.get(provider_name)?;
    husk_llm::ProviderFactory::build_with_fast_mode(provider, None, Some(conversation), fast_mode)
        .ok()
}

/// Wrap the foreground session provider in prompt-cache warming when the
/// model declares a `promptCache` lifetime and prices to weigh refreshes by.
/// Anything else (unknown model, no lifetime, warming off) passes `provider`
/// through unchanged.
fn warmed_provider(
    provider: Arc<dyn husk_llm::LlmProvider>,
    replay: Arc<dyn husk_llm::LlmProvider>,
    model: &str,
    resolved: Option<&husk_llm::ModelConfig>,
    control: &husk_llm::WarmingControl,
) -> Arc<dyn husk_llm::LlmProvider> {
    let Some(d) = resolved else {
        return provider;
    };
    husk_llm::WarmingProvider::wrap(
        provider,
        replay,
        model,
        d.prompt_cache.as_ref(),
        d.cost.as_ref(),
        control,
    )
}

/// One foreground assembly exit for spawn, reload/model switches and fallback.
/// Checkpoint sees the real history; live state touches only its request copy;
/// the independent breakdown observer and warming (when installed underneath)
/// see the actual wire request. Compaction bypasses the foreground observer;
/// side providers and child routes must never pass through this function.
fn foreground_provider(
    provider: Arc<dyn husk_llm::LlmProvider>,
    context: &Arc<crate::live_context::LiveContext>,
    checkpoint: Option<&Arc<TurnCheckpoint>>,
) -> Arc<dyn husk_llm::LlmProvider> {
    foreground_provider_as(provider, context, checkpoint, None)
}

fn foreground_provider_as(
    provider: Arc<dyn husk_llm::LlmProvider>,
    context: &Arc<crate::live_context::LiveContext>,
    checkpoint: Option<&Arc<TurnCheckpoint>>,
    provider_key: Option<String>,
) -> Arc<dyn husk_llm::LlmProvider> {
    match checkpoint {
        Some(checkpoint) => checkpoint.wrap_recovery_as(
            context.wrap_observed(provider, Some(checkpoint.breakdown_observer())),
            provider_key,
        ),
        None => context.wrap(provider),
    }
}

/// The session model's resolved config (overrides folded in), when the
/// provider config describes it.
fn resolved_model(cfg: &SessionConfig) -> Option<husk_llm::ModelConfig> {
    let app =
        husk_llm::AppConfig::load(crate::profile::model_dir(&cfg.paths.config_dir), None).ok()?;
    let pcfg = app.providers.get(&cfg.provider_name)?;
    pcfg.find_model(&cfg.model)?;
    Some(pcfg.model_opts(&cfg.model))
}

/// Host-owned keyed session preference. Legacy sessions have no entry and stay off.
pub(crate) fn read_fast_mode(store: &husk_store::SessionStore, id: i64) -> FastTier {
    store
        .read_state(id, "husk:fast_mode")
        .ok()
        .flatten()
        .and_then(|bytes| match bytes.as_slice() {
            b"true" => Some(FastTier::Fast),
            b"false" => Some(FastTier::Off),
            _ => serde_json::from_slice(&bytes).ok(),
        })
        .unwrap_or_default()
}

pub(crate) fn write_fast_mode(
    store: &husk_store::SessionStore,
    id: i64,
    tier: FastTier,
) -> std::io::Result<()> {
    store.write_state(id, "husk:fast_mode", &serde_json::to_vec(&tier)?)
}

pub(crate) fn effective_fast_mode(
    cfg: &husk_llm::AppConfig,
    provider: &str,
    model: &str,
    tier: FastTier,
) -> FastTier {
    if tier != FastTier::Off
        && cfg
            .providers
            .get(provider)
            .is_some_and(|p| p.model_opts(model).fast_profile(tier).is_some())
    {
        tier
    } else {
        FastTier::Off
    }
}

pub(crate) use husk_store::QueueEdit as QueueChange;

/// Hold the deque through publication so the actor and manager emit in commit order.
pub(crate) fn commit_queue(
    queue: &std::sync::Mutex<std::collections::VecDeque<String>>,
    store: Option<&husk_store::SessionStore>,
    id: i64,
    ui: &agent_kernel::channels::UiSink,
    change: QueueChange,
    receipt: Option<husk_store::Receipt>,
) -> Result<Option<husk_store::QueueLease>, String> {
    let mut queue = queue.lock().map_err(|e| e.to_string())?;
    if match &change {
        QueueChange::Append(text) => CommandRegistry::requires_confirmation(text),
        QueueChange::Replace { items, .. } => items
            .iter()
            .any(|t| CommandRegistry::requires_confirmation(t)),
        _ => false,
    } {
        return Err("清空和撤销不能排队".into());
    }
    let claim = matches!(change, QueueChange::Claim { .. });
    let result = store
        .ok_or("会话存储不可用")?
        .edit_queue_with_request(id, change, receipt, |items| {
            // Managed edits send both the old and new arrays in one 64 KiB
            // request. Leave space for the envelope and JSON escaping.
            if crate::profile::headless()
                && (items.len() > 64 || serde_json::to_vec(items)?.len() > 30 * 1024)
            {
                return Err(std::io::Error::other("队列已满，请稍后再试。"));
            }
            Ok(())
        })
        .map_err(|error| format!("保存待执行任务失败: {error}"))?;
    if result.conflict && queue.iter().eq(&result.items) {
        let _ = ui.send(UiEvent::Custom {
            kind: "husk:queue_revision".into(),
            payload: serde_json::json!({"revision":result.revision}),
        });
    } else if !claim || result.lease.is_some() || !queue.iter().eq(&result.items) {
        *queue = result.items.clone().into();
        let _ = ui.send(UiEvent::QueuedPrompts {
            items: result.items,
        });
        let _ = ui.send(UiEvent::Custom {
            kind: "husk:queue_revision".into(),
            payload: serde_json::json!({"revision":result.revision}),
        });
    }
    if result.conflict {
        return Err("队列已变更，请重新操作".into());
    }
    Ok(result.lease)
}

impl SessionActor {
    /// The actor's command pump — `run()` consumes `UiCommand`s until the
    /// frontend's sender drops. A `Prompt` runs its turn inline.
    ///
    /// Mid-turn `ToolDecision`/`Cancel`/`Steer` do not flow through this pump —
    /// they would block behind the running turn. They arrive via the shared
    /// `approvals()`, the `EngineIo::cancel` flag and `steer_tx` instead.
    pub async fn run(&mut self) {
        if let Some(checkpoint) = &self.checkpoint {
            checkpoint.start();
        }
        self.spawn_bg_feed();
        let mut settings_applied: Option<std::sync::mpsc::SyncSender<()>> = None;
        let mut status_read = false;
        loop {
            if !self.lifecycle.live() || self.retire_if_idle().await {
                break;
            }
            // Receiving a command marks the actor Processing. Acknowledge
            // only after the loop has published Idle or a pending save.
            if let Some(reply) = settings_applied.take() {
                let _ = reply.send(());
            }
            if std::mem::take(&mut status_read) {
                self.lifecycle.finish_status();
            }
            let retry_at = self.settings_retry.map(|retry| retry.at);
            let cmd = tokio::select! {
                biased;
                _ = self.shutdown.notified() => break,
                // Status reads remain available while draining. Keep the same
                // deadline across reads and service a due save before them.
                _ = async {
                    if let Some(at) = retry_at {
                        tokio::time::sleep_until(at).await;
                    }
                }, if retry_at.is_some() => {
                    self.persist_settings();
                    continue;
                }
                _ = self.lifecycle.parked.notified() => continue,
                Some(_) = self.titles.join_next() => continue,
                // A prompt outranks a wake: the user is waiting.
                cmd = self.lifecycle.receive(&mut self.cmd_rx) => cmd,
                Some(()) = self.lifecycle.receive(&mut self.wake_rx) => {
                    self.run_notice_wake().await;
                    self.drain_queue().await;
                    continue;
                }
                // The IPC layer routes `Steer` straight into the engine's
                // channel, never through this pump, so while nothing runs the
                // actor is that channel's only reader — without this arm a
                // steer arriving the instant a turn ended would wait for the
                // next prompt. Mid-turn the select is not polled at all: the
                // engine owns the channel then, and `drain_queue` picks up
                // whatever it left behind.
                Some(text) = self.lifecycle.receive(&mut self.io.steer_rx) => {
                    self.handle_prompt(text).await;
                    self.drain_queue().await;
                    continue;
                }
            };
            let Some(cmd) = cmd else { break };
            if !self.lifecycle.live() {
                break;
            }
            if self
                .store
                .as_ref()
                .is_some_and(|s| s.is_deleted(self.session_id))
            {
                break;
            }
            if let UiCommand::Internal(crate::command::Internal::SettingsApplied(reply)) = cmd {
                settings_applied = Some(reply);
                continue;
            }
            if let UiCommand::Internal(crate::command::Internal::Freeze(reply)) = cmd {
                // No daemon or registry mutex is held here. Once acknowledged
                // no future wake/queue/steer may run until the owner decides.
                if let Err(reason) = self.freeze_ready().await {
                    let _ = reply.send(Err(reason));
                    continue;
                }
                let (commit, decision) = tokio::sync::oneshot::channel();
                if reply.send(Ok(commit)).is_ok() && decision.await.is_ok() {
                    break;
                }
                continue;
            }
            status_read = matches!(&cmd,
                UiCommand::Internal(crate::command::Internal::HostExecution(request))
                    if matches!(request.action, crate::code_mode::HostExecutionAction::Status)
            );
            self.handle(cmd).await;
        }
        self.cmd_rx.close();
        self.stop_background().await;
        // The registry drops with the actor and takes the log files with it: a
        // job still running now has printed more since its last change, and
        // this is the last moment its output can be read. A deleted session's
        // record is gone and must stay gone.
        if let Some(store) = &self.store {
            if !store.is_deleted(self.session_id) && !self.bg_jobs.jobs().is_empty() {
                let _ = store.save_bg_jobs(
                    self.session_id,
                    &bg_record(&self.bg_restored, &self.bg_jobs),
                );
            }
        }
        // A closed or deleted session must not keep paying for refreshes.
        self.warming.cancel();
        self.io.ui_tx.close();
    }

    /// Mirror the job registry to the UI: one full snapshot per settled burst
    /// of changes. The task holds the registry weakly and the sink closes with
    /// the actor, so it ends with the session instead of keeping it alive.
    fn spawn_bg_feed(&self) {
        let reg = Arc::downgrade(&self.bg_jobs);
        let restored = self.bg_restored.clone();
        let mut feed = self.bg_jobs.subscribe();
        let ui = self.io.ui_tx.clone();
        let store = self.store.clone();
        let session_id = self.session_id;
        tokio::spawn(async move {
            while feed.changed().await.is_ok() {
                tokio::time::sleep(BG_FEED_SETTLE).await;
                feed.mark_unchanged();
                let Some(reg) = reg.upgrade() else { break };
                let jobs = bg_snapshot(&restored, &reg);
                // The pane outlives the run: the jobs die with this process, so
                // what the sidebar shows next time it starts is this record —
                // the earlier runs' entries included, or a restart's first job
                // would erase them. The record also keeps each job's log tail:
                // the log file goes with the process.
                if let Some(store) = &store {
                    let _ = store.save_bg_jobs(session_id, &bg_record(&restored, &reg));
                }
                let event = UiEvent::Custom {
                    kind: BG_JOBS.into(),
                    payload: serde_json::json!({ "jobs": jobs }),
                };
                if ui.send(event).is_err() {
                    break;
                }
            }
        });
    }

    /// The session's background-job registry — shared with the manager so
    /// the UI can list and control jobs without going through the pump.
    pub fn bg_registry(&self) -> Arc<agent_tools_shell::bg::BgRegistry> {
        self.bg_jobs.clone()
    }

    /// The entries read back from the job record — shared with the manager so
    /// the pane lists them and can drop one while the actor is up.
    pub fn bg_restored(&self) -> BgRestored {
        self.bg_restored.clone()
    }
    /// The session's linked workspaces — the same handle its tool context and
    /// every delegated child read, so `set` takes effect on the next call.
    pub fn linked_roots(&self) -> Arc<agent_capabilities::LinkedRoots> {
        self.linked_roots.clone()
    }

    /// Tell the model something between turns — the same channel background
    /// jobs report on. Nothing reaches the wire until the next turn, which is
    /// what a permission change wants: the tools are already live.
    pub fn notice_writer(&self) -> mpsc::Sender<String> {
        self.notices.clone()
    }
    /// May an undo write to `path`? The workspace, or a linked root that
    /// granted writes — the same boundary the patch tools hold, so a file the
    /// agent changed in a linked workspace can be rolled back too.
    fn undo_reaches(&self, path: &std::path::Path) -> bool {
        use agent_capabilities::{PathScope, RootAccess};
        // Resolve again at undo time. A linked root may have been revoked
        // or a parent directory replaced since publication.
        matches!(self.ctx.scope_path(path),
            Ok(PathScope::Workspace(current) | PathScope::Linked {
                path: current, access: RootAccess::ReadWrite, ..
            }) if current == path)
    }

    pub fn shutdown_writer(&self) -> Arc<tokio::sync::Notify> {
        self.shutdown.clone()
    }

    /// Attach the host's cache-write sink after construction. The provider was
    /// built with the same `Arc`, and the checkpoint relay reads it when a
    /// `Usage` event passes through (so the live top bar can price/write-count
    /// Anthropic cache writes without changing the shared wire types).
    pub fn set_usage_observer(&mut self, observer: Arc<husk_llm::UsageObserver>) {
        if let Some(checkpoint) = &self.checkpoint {
            checkpoint.set_usage_observer(observer.clone());
        }
        self.usage_observer = Some(observer);
    }

    /// The frontend's command sender — the bridge clones this.
    /// `Prompt`/`Steer`/`SetModel`/`UndoLastTurn` go here.
    pub fn command_sender(&self) -> mpsc::Sender<UiCommand> {
        self.cmd_tx.clone()
    }

    /// Install the lifecycle hook chain — the manager calls this right after
    /// the actor is built and before its thread starts, so the first turn
    /// already runs under the plugins' hooks. The chain is shared, so a
    /// later `reload_plugins` reaches this session without a restart.
    pub fn set_hooks(&mut self, chain: HookChain) {
        // The loop guard is this session's own hook, not a plugin: it goes in
        // as the local layer so a reload (which replaces the shared chain)
        // cannot take it away.
        let local: Vec<Arc<dyn agent_kernel::hooks::AgentHook>> = vec![self.repeat_guard.clone()];
        let layered = HookChain::layered(local, &chain);
        let engine_chain = self.checkpoint.as_ref().map_or_else(
            || layered.clone(),
            |checkpoint| checkpoint.hooks(layered.clone()),
        );
        self.hooks = chain;
        self.engine.set_hooks(engine_chain.clone());
        if let Some(handler) = &self.code_mode {
            handler.set_hooks(engine_chain);
        }
    }

    pub(crate) fn compact_at_writer(&self) -> Arc<std::sync::RwLock<f32>> {
        self.engine.compact_at_writer()
    }

    pub(crate) fn configure_compaction(
        &mut self,
        cfg: &husk_llm::AppConfig,
        provider: &str,
        fast: husk_llm::FastTier,
    ) {
        let observer = Arc::new(husk_llm::UsageObserver::default());
        let (raw, _) = crate::session_manager::choose_session_provider(
            cfg,
            provider,
            Some(&observer),
            Some(&self.conversation),
            fast,
        );
        let dedicated = match &self.checkpoint {
            Some(checkpoint) => checkpoint.wrap_compaction(raw, provider.into(), observer),
            None => raw,
        };
        self.engine.set_compaction_provider(dedicated);
    }

    /// Resolved provider keys for the egress masker. Installed before the
    /// actor runs so the first request is already scrubbed.
    pub fn set_secrets(&mut self, secrets: Vec<String>) {
        self.live_context.set_secrets(secrets.clone());
        self.engine.set_secrets(secrets);
    }

    /// Degrade chain for this session's primary provider.
    pub fn set_fallbacks(
        &mut self,
        primary: &str,
        chain: Vec<(String, Arc<dyn husk_llm::LlmProvider>)>,
    ) {
        // These fallbacks receive the foreground projection and meter.
        // The summary provider is configured separately on model changes.
        let chain = chain
            .into_iter()
            .map(|(name, provider)| {
                let provider = foreground_provider_as(
                    provider,
                    &self.live_context,
                    self.checkpoint.as_ref(),
                    Some(name.clone()),
                );
                (name, provider)
            })
            .collect();
        self.engine.set_fallbacks(primary, chain);
    }

    fn refresh_prompt(&mut self) {
        let Some(sys) = self.history.first_mut() else {
            return;
        };
        if sys.role != husk_llm::Role::System || sys.notice.is_some() {
            return;
        }
        let Some(content) = sys.content.as_mut() else {
            return;
        };
        if self.prompt.owns(content) {
            self.live_context
                .set_observations(self.prompt.observations(&self.workspace_root, &self.paths));
            *content = self.prompt.render(&self.workspace_root, &self.paths);
            return;
        }
        // Custom and hook-managed prompts opt in to individual marked regions.
        let mut rows = Vec::new();
        if content.contains("<!-- skills -->") {
            let (builtins, installed) = prompt::skill_rows(&self.workspace_root);
            rows = builtins;
            let catalog = agent_skills::prompt::catalog_lines(
                &installed,
                agent_skills::prompt::CATALOG_LIMIT,
                agent_skills::prompt::DESC_CHARS,
            );
            *content = replace_block(content, "skills", &catalog);
        }
        self.live_context.set_observations(rows);
        let agents = crate::subagents::catalog(&self.workspace_root, &self.paths);
        *content = replace_block(content, "subagents", &agents);
    }

    /// Bypass the serial pump while the engine is parked mid-turn.
    pub fn approvals(&self) -> Arc<agent_kernel::approval::ApprovalInbox> {
        self.engine.approvals()
    }

    /// `AnswerQuestion` resolves the parked `ask_question` oneshot —
    /// bypasses the pump for the same reason `ToolDecision` does.
    pub fn ask_channel(&self) -> Arc<agent_kernel::tools::registry::AskChannel> {
        self.ask_channel.clone()
    }

    /// The shared permission gate slot — updates apply immediately mid-turn.
    pub fn permissions_writer(
        &self,
    ) -> Arc<std::sync::RwLock<agent_kernel::permissions::PermissionGate>> {
        self.permissions_slot.clone()
    }

    /// The shared agent-mode slot — `SetAgentMode` writes here mid-turn so
    /// the engine's next sampling round already sees the swapped registry.
    pub fn agent_mode_writer(&self) -> Arc<std::sync::RwLock<String>> {
        self.engine.agent_mode_writer()
    }

    /// The shared thinking-level slot — read-only mirror of the engine's
    /// level so the manager can report the session's actual value.
    pub fn thinking_writer(&self) -> Arc<std::sync::RwLock<Option<String>>> {
        self.thinking_slot.clone()
    }

    /// The shared `(provider, model)` slot — see `model_slot`.
    pub fn model_writer(&self) -> Arc<std::sync::RwLock<(String, String)>> {
        self.model_slot.clone()
    }

    /// The mid-turn steering sender — `Steer` texts go here when a turn is
    /// already in flight (the engine drains between rounds). A steer that
    /// arrives with no round left to join is not lost: the actor runs it as
    /// the next prompt.
    pub fn steer_writer(&self) -> mpsc::Sender<String> {
        self.steer_tx.clone()
    }

    /// The manager and actor serialize their queue commits on this deque.
    pub fn queue_writer(&self) -> Arc<std::sync::Mutex<std::collections::VecDeque<String>>> {
        self.queued.clone()
    }

    /// The shared cancel flag — the UI writes `true` here **directly** to
    /// abort the in-flight turn, bypassing the command pump (a `UiCommand::
    /// Cancel` queued behind `run_turn` would never be seen in time).
    /// `run_prompt` clears it at turn start.
    pub fn cancel_writer(&self) -> Arc<std::sync::atomic::AtomicBool> {
        self.cancel.clone()
    }

    /// The flag a background subagent is stopped by. Separate from the turn's
    /// own: `run_prompt` clears that one at every turn start, and a background
    /// child outlives its turn.
    pub fn background_cancel_writer(&self) -> Arc<std::sync::atomic::AtomicBool> {
        self.background_cancel.clone()
    }

    /// Current state-machine position.
    pub fn state(&self) -> &AgentState {
        &self.state
    }

    /// Read-only view of history length (for compaction pressure checks).
    pub fn history_len(&self) -> usize {
        self.history.len()
    }

    /// Session identity — the sidebar/store key.
    pub fn child_owner(&self) -> agent_kernel::tools::delegate::ChildOwner {
        self.ctx.child_owner().expect("session spawner installed")
    }

    pub fn session_id(&self) -> i64 {
        self.session_id
    }

    pub fn fast_mode_writer(&self) -> Arc<std::sync::RwLock<FastTier>> {
        self.fast_mode.clone()
    }

    /// Rebuild only between turns. Mid-turn ACKs accept/persist the preference,
    /// not a mutation of the provider currently servicing the request.
    fn sync_fast_mode(&mut self) {
        let requested = *self.fast_mode.read().unwrap();
        if requested != self.applied_fast_mode {
            let (provider, model) = (self.provider_name.clone(), self.model.clone());
            self.apply_model_switch(&provider, &model);
        }
    }

    /// Read-only history snapshot (persistence + multi-session handoff).
    pub fn history(&self) -> &[ChatMessage] {
        &self.history
    }

    /// Hand the turn's record to the background distiller — never blocks
    /// the turn's completion path.
    fn queue_distill(&mut self, record: TurnRecord) {
        if let Some(d) = &self.distiller {
            let start = self
                .history
                .iter()
                .rposition(husk_store::counts_as_turn)
                .unwrap_or(self.history.len());
            let mut tools = Vec::new();
            let mut calls = std::collections::HashMap::new();
            for message in &self.history[start..] {
                for c in message.tool_calls.iter().flatten() {
                    calls.insert(&c.id, &c.name);
                }
                if message.role == husk_llm::Role::Tool && tools.len() < 16 {
                    if let Some(name) = message
                        .tool_call_id
                        .as_ref()
                        .and_then(|id| calls.remove(id))
                    {
                        if !matches!(name.as_str(), "memory_search" | "remember")
                            && name.len() < 80
                            && !husk_context::memory::distill::looks_secret(name)
                        {
                            tools.push(format!(
                                "{} [{}]",
                                name,
                                if message.is_error == Some(true) {
                                    "failed"
                                } else {
                                    "ok"
                                }
                            ));
                        }
                    }
                }
            }
            let op = self
                .history
                .get(start)
                .and_then(|m| m.ts)
                .map(|ts| format!("session/{}/turn/{ts}/{start}", self.session_id));
            d.spawn_event(record, op, tools);
        }
    }

    /// Paths the given turn's tools wrote, as the distiller wants them.
    fn turn_files(&self, turn: u32) -> Vec<String> {
        self.hunks
            .lock()
            .files_in_turn(turn)
            .iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect()
    }

    /// The turn's final assistant text, capped — the distiller's evidence of
    /// what actually happened. Without it the memory pass only ever saw the
    /// user's ask, and had no way to tell "the project's convention is X" from
    /// "the user reported a bug".
    fn last_reply(&self) -> Option<String> {
        self.history
            .iter()
            .rev()
            .filter(|m| m.role == husk_llm::types::Role::Assistant)
            .filter_map(|m| m.content.as_deref())
            .find(|text| !text.trim().is_empty())
            .map(|text| text.chars().take(REPLY_CAP).collect())
    }

    fn forget_after(&mut self, _len: usize) {
        self.engine.reset_context_usage();
        self.live_context.set_memory_task(None);
        self.observations.clear();
    }

    /// Reverse-apply the last turn's writes via the write tracker — restores
    /// each touched file to its pre-turn state (or deletes it if created).
    async fn undo_last_turn(&mut self) {
        self.warming.cancel();
        // The tracker lock is held only while planning — never across an await.
        let (last, ops, skipped) = {
            let mut hunks = self.hunks.lock();
            let last = hunks.current_turn();
            // Verify-on-undo: nothing feeds the watcher path in production, so
            // compare the turn's files against the agent's last recorded write
            // before building the plan — otherwise a user edit made after the
            // agent's write is silently overwritten.
            hunks.mark_external_if_drifted(last, |path| {
                if !self.undo_reaches(path) {
                    return None;
                }
                let meta = path.symlink_metadata().ok()?;
                if !meta.is_file() || meta.len() > husk_context::hunks::MAX_HUNK_CONTENT as u64 {
                    return None;
                }
                std::fs::read(path).ok()
            });
            // P0-C2: undo_plan now refuses when a target file was modified
            // externally after the agent's last write — undoing would silently
            // clobber the user's own edits. Fall back to partial undo so the
            // rest still reverts, and surface which files were skipped.
            let (ops, skipped) = match hunks.undo_plan(last) {
                Ok(ops) => (ops, Vec::new()),
                Err(_) => hunks.undo_plan_partial(last),
            };
            (last, ops, skipped)
        };
        if ops.is_empty() && skipped.is_empty() {
            let line = "没有可回滚的修改".to_string();
            let _ = self.io.ui_tx.send(UiEvent::SystemMessage(line.clone()));
            self.history.push(ChatMessage::notice(line));
            return;
        }
        for path in &skipped {
            let line = format!(
                "已跳过 `{}`：文件已变化或缺少可安全恢复的快照",
                path.display()
            );
            let _ = self.io.ui_tx.send(UiEvent::SystemMessage(line.clone()));
            self.history.push(ChatMessage::notice(line));
        }
        let mut reverted = 0usize;
        let mut failed = 0usize;
        let mut skipped_count = skipped.len();
        for op in ops {
            // Safety: never undo outside the workspace or a linked workspace
            // that granted writes — the tracker records resolved paths, but
            // guard here so a bad origin can't delete arbitrary files.
            if !self.undo_reaches(&op.path) {
                warn!(path = %op.path.display(), "undo skipped: outside the granted roots");
                skipped_count += 1;
                let _ = self.io.ui_tx.send(UiEvent::SystemMessage(format!(
                    "已跳过 `{}`：不在可写工作区内",
                    op.path.display()
                )));
                continue;
            }
            let result = match &op.restore_to {
                Some(content) => tokio::fs::write(&op.path, content).await,
                None => tokio::fs::remove_file(&op.path).await,
            };
            match result {
                Ok(()) => reverted += 1,
                Err(error) => {
                    failed += 1;
                    let line = format!("回滚 `{}` 失败：{error}", op.path.display());
                    let _ = self.io.ui_tx.send(UiEvent::SystemMessage(line.clone()));
                    self.history.push(ChatMessage::notice(line));
                }
            }
        }
        let line = format!(
            "第 {last} 轮：已回滚 {reverted} 个文件，跳过 {skipped_count} 个，失败 {failed} 个"
        );
        let _ = self.io.ui_tx.send(UiEvent::SystemMessage(line.clone()));
        self.history.push(ChatMessage::notice(line));
    }

    pub(crate) fn follow_memory_preferences(&mut self) {
        self.managed_memory = true;
        self.sync_memory_preferences();
    }

    fn sync_memory_preferences(&mut self) {
        if !self.managed_memory {
            return;
        }
        // A missed broadcast (full mailbox or another window) cannot enable recall.
        let saved = crate::prefs::memory_preferences().unwrap_or_else(|error| {
            warn!(%error, "memory preferences unavailable, disabling recall");
            crate::prefs::MemoryPreferences {
                enabled: false,
                distill: false,
            }
        });
        if self.memory.is_some() != saved.enabled || self.memory_distill != saved.distill {
            self.apply_memory(saved.enabled, saved.distill);
        }
    }
    fn apply_memory(&mut self, enabled: bool, distill: bool) {
        if self.memory_distill && (!distill || !enabled) {
            if let Some(store) = &self.memory {
                if let Err(error) = store.cancel_extractions() {
                    warn!(%error,"memory cancellation failed");
                }
            }
        }
        self.memory_distill = distill;
        if !enabled {
            // Off means fully off — no recall block, no writes, and no
            // `remember` either: the tools read the shared handle.
            self.warming.cancel();
            if let Some(store) = self.memory.take() {
                store.revoke();
            }
            self.memory_handle.set(None);
            self.distiller = None;
            return;
        }
        if self.memory.is_none() {
            let Some(s) = open_memory_store(&self.workspace_root) else {
                let line = "记忆功能打开失败：无法打开 memory.db".to_string();
                let _ = self.io.ui_tx.send(UiEvent::SystemMessage(line.clone()));
                self.history.push(ChatMessage::notice_error(line));
                return;
            };
            self.memory = Some(Arc::new(s));
            self.memory_handle.set(self.memory.clone());
        }
        self.distiller = build_distiller(
            self.memory.as_ref(),
            self.memory_distill,
            &self.distill_ctx,
            self.distill_record.clone(),
        );
    }
}

/// Unix seconds, 0 when the clock reads before the epoch.
fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests;

#[cfg(test)]
#[path = "session_tests.rs"]
mod session_tests;

#[cfg(test)]
#[path = "session_live_context_tests.rs"]
mod live_context_tests;

#[cfg(test)]
#[path = "session_fast_mode_tests.rs"]
mod fast_mode_tests;
