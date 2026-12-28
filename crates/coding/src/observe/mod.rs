//! Observation routing — the runtime half of "look with the file tools, run
//! with the shell".
//!
//! What each tool is for lives with the tool, in `agent-tools-fs` and
//! `agent-tools-shell`: their descriptions name the shell command each one
//! replaces, and `smart_grep` carries `context` natively so a hit and its
//! surroundings no longer need two tools. What a description cannot say is
//! anything about *this* conversation. This module adds exactly that, after
//! the result and without ever changing it:
//!
//! - [`ObservationLedger`] remembers digests of what each call returned, so a
//!   call repeated verbatim is marked as identical to its earlier output, a
//!   file whose `content_hash` moved is marked stale, and a failure repeated
//!   unchanged is marked as such;
//! - a `bash` command that only read, searched or listed workspace files gets
//!   a routing note — the command itself still runs untouched.
//!
//! Nothing is refused and nothing is withheld: every call runs the real tool
//! and returns its whole output, so a stale ledger can at worst add a note.

mod ledger;
mod shell;

pub use ledger::ObservationLedger;
pub use shell::{shell_observation, ObservationKind, ShellObservation};

use std::sync::Arc;

use agent_capabilities::WorkspaceCtx;
use agent_kernel::tools::registry::{Args, ExecFn, ToolCtx, ToolError, ToolResult, ToolSpec};
use futures::FutureExt;

/// `smart_read`, annotated when a read repeats or its file changed.
pub fn read(inner: ToolSpec) -> ToolSpec {
    let pass = inner.exec.clone();
    let exec: ExecFn = Arc::new(move |args: Args, ctx: Arc<ToolCtx>| {
        let pass = pass.clone();
        async move {
            let key = call_key("smart_read", &args);
            let result = pass(args, ctx.clone()).await;
            let mut out = settle(&ctx, &key, result)?;
            note_file_change(&ctx, &mut out.content);
            Ok(out)
        }
        .boxed()
    });
    ToolSpec { exec, ..inner }
}

/// `smart_grep`, annotated when a search repeats verbatim.
pub fn grep(inner: ToolSpec) -> ToolSpec {
    let pass = inner.exec.clone();
    let exec: ExecFn = Arc::new(move |args: Args, ctx: Arc<ToolCtx>| {
        let pass = pass.clone();
        async move {
            let key = call_key("smart_grep", &args);
            let result = pass(args, ctx.clone()).await;
            settle(&ctx, &key, result)
        }
        .boxed()
    });
    ToolSpec { exec, ..inner }
}

/// `list_dir`, annotated when a listing repeats verbatim.
pub fn list(inner: ToolSpec) -> ToolSpec {
    let pass = inner.exec.clone();
    let exec: ExecFn = Arc::new(move |args: Args, ctx: Arc<ToolCtx>| {
        let pass = pass.clone();
        async move {
            let key = call_key("list_dir", &args);
            let result = pass(args, ctx.clone()).await;
            settle(&ctx, &key, result)
        }
        .boxed()
    });
    ToolSpec { exec, ..inner }
}

/// `bash` with a note after a command that only looked at workspace files.
/// The command runs untouched and its exit status is the tool's.
pub fn bash(inner: ToolSpec) -> ToolSpec {
    let pass = inner.exec.clone();
    let exec: ExecFn = Arc::new(move |args: Args, ctx: Arc<ToolCtx>| {
        let pass = pass.clone();
        async move {
            let command = args
                .get("command")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let persistent = args.get("persistent").and_then(|v| v.as_bool()) == Some(true);
            let mut out = pass(args, ctx.clone()).await?;
            if persistent {
                return Ok(out);
            }
            let Ok(root) = ctx.root().map(|r| r.to_path_buf()) else {
                return Ok(out);
            };
            let Some(observation) = shell_observation(&command, &root) else {
                return Ok(out);
            };
            let ledger = ctx.ext.get::<ObservationLedger>();
            let repeat = ledger
                .as_ref()
                .is_some_and(|l| l.record_ok(&format!("bash {command}"), &out.content));
            let unchanged = observation.file.as_ref().and_then(|file| {
                let known = ledger.as_ref()?.file_hash(file)?;
                let now = ledger::content_hash(&std::fs::read_to_string(file).ok()?);
                (known == now).then(|| {
                    file.strip_prefix(&root)
                        .unwrap_or(file)
                        .display()
                        .to_string()
                })
            });
            let note = routing_note(&ctx, &observation, unchanged.as_deref(), repeat);
            if !note.is_empty() {
                out.content.push('\n');
                out.content.push_str(&note);
            }
            Ok(out)
        }
        .boxed()
    });
    ToolSpec { exec, ..inner }
}

/// ACP enables serde_json's preserve_order feature across the binary.
/// Normalize object keys only for comparison, preserving array order.
fn call_key(tool: &str, args: &Args) -> String {
    let mut args = args.clone();
    args.sort_all_objects();
    format!("{tool} {args}")
}

/// Record the outcome in the ledger and annotate it: a repeated identical
/// output, a repeated identical failure, a path the file tools cannot reach.
fn settle(
    ctx: &ToolCtx,
    key: &str,
    result: Result<ToolResult, ToolError>,
) -> Result<ToolResult, ToolError> {
    let ledger = ctx.ext.get::<ObservationLedger>();
    match result {
        Ok(mut out) => {
            if ledger.is_some_and(|l| l.record_ok(key, &out.content)) {
                out.content
                    .push_str(crate::tool_catalog::PROMPTS.repeat.as_str());
            }
            Ok(out)
        }
        Err(e) => {
            // An out-of-scope path is a *question* the engine answers with a
            // grant card — flattening it into `Failed` here would hide the
            // variant and the card would never appear.
            if let ToolError::OutOfScope { .. } = &e {
                return Err(e);
            }
            let mut message = e.to_string();
            if matches!(e, ToolError::PathEscape(_)) && available(ctx, "link_workspace") {
                message.push_str(crate::tool_catalog::PROMPTS.escape.as_str());
            }
            if ledger.is_some_and(|l| l.record_err(key, &e.to_string())) {
                message.push_str(crate::tool_catalog::PROMPTS.failed.as_str());
            }
            Err(ToolError::Failed(message))
        }
    }
}

/// After a `smart_read`: if the file's hash moved since the last read, say so
/// — every excerpt of it seen before is stale.
fn note_file_change(ctx: &ToolCtx, content: &mut String) {
    let Some(ledger) = ctx.ext.get::<ObservationLedger>() else {
        return;
    };
    let Some((path, hash)) = read_header(content).map(|(p, h)| (p.to_string(), h.to_string()))
    else {
        return;
    };
    let Ok(resolved) = ctx.resolve(&path) else {
        return;
    };
    if let Some(old) = ledger.record_file(resolved, &hash) {
        content.push_str(
            &crate::tool_catalog::PROMPTS
                .changed
                .replace("{old}", &old)
                .replace("{hash}", &hash),
        );
    }
}

/// `smart_read`'s first line: `<path>  (content_hash: <hash>)`.
fn read_header(content: &str) -> Option<(&str, &str)> {
    let first = content.lines().next()?;
    let (path, rest) = first.rsplit_once("  (content_hash: ")?;
    Some((path, rest.strip_suffix(')')?))
}

fn available(ctx: &ToolCtx, name: &str) -> bool {
    let present = ctx
        .active_registry
        .read()
        .unwrap()
        .as_ref()
        .is_some_and(|r| r.spec(name).is_some());
    present && crate::policy::exclusion(ctx, name).is_none()
}

fn routing_note(
    ctx: &ToolCtx,
    observation: &ShellObservation,
    unchanged: Option<&str>,
    repeat: bool,
) -> String {
    let p = &*crate::tool_catalog::PROMPTS;
    if repeat {
        return p.bash_repeat.clone();
    }
    if let Some(file) = unchanged.filter(|_| available(ctx, "smart_read")) {
        return p.unchanged.replace("{file}", file);
    }
    let tools: Vec<_> = observation
        .kinds
        .iter()
        .filter_map(|k| {
            let (name, text) = match k {
                ObservationKind::Read => ("smart_read", &p.read),
                ObservationKind::Search => ("smart_grep", &p.search),
                ObservationKind::List => ("list_dir", &p.list),
            };
            available(ctx, name).then_some(text.as_str())
        })
        .collect();
    if tools.is_empty() {
        return String::new();
    }
    p.routing.replace("{tools}", &tools.join(" / ")).replace(
        "{batch}",
        if available(ctx, "batch_execute") {
            &p.batch
        } else {
            ""
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_read_header_yields_path_and_hash() {
        assert_eq!(
            read_header("src/a b.rs  (content_hash: 00ff)\n   1 │ x"),
            Some(("src/a b.rs", "00ff"))
        );
        assert_eq!(read_header("no header"), None);
    }

    #[test]
    fn equal_arguments_give_equal_keys_in_any_order() {
        let a: Args = serde_json::from_str(r#"{"path":"a.rs","start":1,"end":9}"#).unwrap();
        let b: Args = serde_json::from_str(r#"{"end":9,"start":1,"path":"a.rs"}"#).unwrap();
        assert_eq!(call_key("smart_read", &a), call_key("smart_read", &b));
    }
}
