//! Stop a turn that is stuck repeating itself.
//!
//! Interactive sessions run without a tool-round cap on purpose: a real
//! refactor takes hundreds of round-trips, and the kernel's cap ends those
//! mid-edit. What a cap was actually catching is not "many calls" but "the
//! same call, over and over, with the same answer" — a model that re-runs a
//! failing command without changing anything, or re-reads a file it already
//! has. That is a loop, and it is cheap to recognise exactly: the same tool,
//! the same arguments, the same output.
//!
//! Remember a bounded set of interleaved reads. A possible mutation
//! invalidates other observations, since their answers may have changed.
//!
//! It is a host hook rather than a policy rule because only the hook seam sees
//! a call's arguments *and* its result; `TurnPolicy::before_dispatch` gets the
//! tool name alone.

use std::sync::Mutex;

use agent_kernel::hooks::AgentHook;
use agent_llm::types::ToolCall;
use async_trait::async_trait;
use xxhash_rust::xxh3::xxh3_64;

/// How many identical outcomes are tolerated before the next identical call
/// is refused. Four executions of one call is enough to establish that
/// nothing is moving; a fifth adds nothing but tokens.
const REPEAT_LIMIT: u32 = 3;

#[derive(Default)]
struct Inner {
    recent: std::collections::VecDeque<(String, u64, u32)>,
}

// Ignore timings on protocol headers, never timestamps or numbers in the body.
fn digest(call: &ToolCall, output: &str) -> u64 {
    if call.name != "batch_execute" {
        return xxh3_64(output.as_bytes());
    }
    let mut hash = xxhash_rust::xxh3::Xxh3::new();
    for line in output.split_inclusive('\n') {
        let stable = if line.starts_with("[batch_execute — ") {
            line.rsplit_once(" · ")
                .map(|(prefix, _)| prefix)
                .unwrap_or(line)
        } else if line.starts_with("── [") && line.trim_end().ends_with("ms) ──") {
            line.rsplit_once(" · ")
                .map(|(prefix, _)| prefix)
                .unwrap_or(line)
        } else {
            line
        };
        hash.update(stable.as_bytes());
        hash.update(&[0]);
    }
    hash.digest()
}

/// One per session, shared with the engine's hook chain through an `Arc`.
#[derive(Default)]
pub struct RepeatGuard(Mutex<Inner>);

impl RepeatGuard {
    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The streak the guard is watching — for tests and diagnostics.
    pub fn repeats(&self) -> u32 {
        self.lock().recent.back().map_or(0, |r| r.2)
    }
}

fn call_key(call: &ToolCall) -> String {
    format!("{}\u{0}{}", call.name, call.arguments)
}

/// Enough of the arguments for the model to recognise the call it is stuck
/// on, without pasting a whole file body back into the context.
fn args_preview(call: &ToolCall) -> String {
    const CAP: usize = 200;
    let mut out: String = call.arguments.chars().take(CAP).collect();
    if call.arguments.chars().count() > CAP {
        out.push('…');
    }
    out
}

#[async_trait]
impl AgentHook for RepeatGuard {
    fn id(&self) -> &str {
        "husk:repeat-guard"
    }

    /// A new user message is a new intent: whatever was being retried before
    /// it may be exactly what the user wants tried again.
    async fn on_user_input(&self, _input: &str) -> anyhow::Result<agent_kernel::hooks::HookAction> {
        *self.lock() = Inner::default();
        Ok(agent_kernel::hooks::HookAction::Continue)
    }

    async fn before_tool_execute(
        &self,
        _ctx: &agent_kernel::tools::registry::ToolCtx,
        call: &mut ToolCall,
    ) -> anyhow::Result<()> {
        let key = call_key(call);
        let inner = self.lock();
        if let Some((_, _, repeats)) = inner
            .recent
            .iter()
            .find(|(k, _, n)| *k == key && *n >= REPEAT_LIMIT)
        {
            return Err(anyhow::anyhow!(
                "已拒绝：`{} {}` 已经用同样的参数执行了 {} 次，每次返回完全相同的结果，再执行一次也不会有变化。\
                 换一个办法（改参数、先弄清失败原因，或用别的工具拿到同样的信息）；\
                 如果这条命令/读取就是卡住的原因，停在这里把阻塞告诉用户。",
                call.name,
                args_preview(call),
                repeats + 1
            ));
        }
        Ok(())
    }

    async fn after_tool_execute(
        &self,
        _ctx: &agent_kernel::tools::registry::ToolCtx,
        call: &ToolCall,
        output: &mut String,
    ) -> anyhow::Result<()> {
        let key = call_key(call);
        let digest = digest(call, output);
        let mut inner = self.lock();
        let repeats = inner
            .recent
            .iter()
            .position(|r| r.0 == key)
            .and_then(|pos| inner.recent.remove(pos))
            .filter(|r| r.1 == digest)
            .map_or(0, |r| r.2.saturating_add(1));
        if !matches!(
            call.name.as_str(),
            "smart_read" | "list_dir" | "smart_grep" | "web_fetch" | "batch_execute"
        ) && !super::session::batch_query(
            &call.name,
            &serde_json::from_str(&call.arguments).unwrap_or_default(),
        ) {
            inner.recent.clear();
        }
        if inner.recent.len() >= 32 {
            inner.recent.pop_front();
        }
        inner.recent.push_back((key, digest, repeats));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(name: &str, args: &str) -> ToolCall {
        ToolCall {
            id: "1".into(),
            name: name.into(),
            arguments: args.into(),
        }
    }

    /// The same call with the same answer is refused once the streak is long
    /// enough — and the refusal happens *before* the call runs again.
    #[tokio::test]
    async fn a_loop_is_refused_after_repeated_identical_results() {
        let ctx = agent_kernel::tools::registry::ToolCtx::new();
        let guard = RepeatGuard::default();
        let mut c = call("bash", r#"{"command":"cargo test"}"#);
        for _ in 0..=REPEAT_LIMIT {
            assert!(guard.before_tool_execute(&ctx, &mut c).await.is_ok());
            let mut out = "error[E0308]: mismatched types".to_string();
            guard.after_tool_execute(&ctx, &c, &mut out).await.unwrap();
        }
        let err = guard
            .before_tool_execute(&ctx, &mut c)
            .await
            .unwrap_err()
            .to_string();
        assert!(err.contains("cargo test"), "{err}");
        assert!(
            err.contains("没有任何变化") || err.contains("完全相同"),
            "{err}"
        );
    }

    /// A different answer means the workspace moved — the streak is gone, so
    /// edit-then-retest is never mistaken for a loop.
    #[tokio::test]
    async fn a_changed_result_clears_the_streak() {
        let ctx = agent_kernel::tools::registry::ToolCtx::new();
        let guard = RepeatGuard::default();
        let mut c = call("bash", r#"{"command":"cargo test"}"#);
        for _ in 0..=REPEAT_LIMIT {
            guard.before_tool_execute(&ctx, &mut c).await.unwrap();
            let mut out = "fail".to_string();
            guard.after_tool_execute(&ctx, &c, &mut out).await.unwrap();
        }
        let mut out = "ok".to_string();
        guard.after_tool_execute(&ctx, &c, &mut out).await.unwrap();
        assert_eq!(guard.repeats(), 0);
        assert!(guard.before_tool_execute(&ctx, &mut c).await.is_ok());
    }

    /// A different call in between — the edit a retry would be waiting for —
    /// also clears it.
    #[tokio::test]
    async fn another_call_in_between_clears_the_streak() {
        let ctx = agent_kernel::tools::registry::ToolCtx::new();
        let guard = RepeatGuard::default();
        let mut test = call("bash", r#"{"command":"cargo test"}"#);
        for _ in 0..=REPEAT_LIMIT {
            guard.before_tool_execute(&ctx, &mut test).await.unwrap();
            let mut out = "fail".to_string();
            guard
                .after_tool_execute(&ctx, &test, &mut out)
                .await
                .unwrap();
        }
        let mut patch = call("fuzzy_patch", r#"{"path":"src/lib.rs"}"#);
        guard.before_tool_execute(&ctx, &mut patch).await.unwrap();
        let mut written = "patched".to_string();
        guard
            .after_tool_execute(&ctx, &patch, &mut written)
            .await
            .unwrap();
        assert!(guard.before_tool_execute(&ctx, &mut test).await.is_ok());
    }

    #[tokio::test]
    async fn interleaved_reads_and_variable_batch_times_cannot_reset_the_guard() {
        let ctx = agent_kernel::tools::registry::ToolCtx::new();
        let guard = RepeatGuard::default();
        let mut batch = call("batch_execute", "{}");
        for i in 0..=REPEAT_LIMIT {
            let mut out = format!("[batch_execute — 1 calls · 1 ok · 0 failed · {i}.0s]\n── [0] smart_read (ok · {i}ms) ──\nbody");
            guard
                .after_tool_execute(&ctx, &batch, &mut out)
                .await
                .unwrap();
            guard
                .after_tool_execute(&ctx, &call("smart_read", "{}"), &mut "x".into())
                .await
                .unwrap();
        }
        assert!(guard.before_tool_execute(&ctx, &mut batch).await.is_err());
        guard
            .after_tool_execute(&ctx, &batch, &mut "changed".into())
            .await
            .unwrap();
        assert!(guard.before_tool_execute(&ctx, &mut batch).await.is_ok());
    }
}
