//! `commands.rs` — slash-command registry.
//!
//! Input starting with `/` is intercepted before the ReAct loop, so a command
//! costs no tokens. Skills resolve to a `FeedToAgent` with the body inlined;
//! `try_run` returns `Some(result)` on a match and the session turns it into
//! state changes or messages without touching the LLM.
//!
//! `expand_user_tokens` also handles `@path` and mid-text `$skill` mentions: the
//! composer leaves the literal token in the text and the kernel inlines the
//! file's content or the skill's instructions before the prompt reaches history.

use std::path::{Path, PathBuf};

use agent_ipc::UiEvent;
use husk_llm::types::ChatMessage;

const MAX_MENTION_BYTES: usize = 32 * 1024;

/// What a command produced — the session maps it to side effects.
#[derive(Debug)]
pub enum CommandResult {
    /// Local echo — append as a system message, no LLM call.
    Reply(String),
    /// Session control — reset/switch-model/undo…
    Control(ControlOp),
    /// A plugin's `tool:<name>` slash command — the session resolves the
    /// args and dispatches through the plugin router (async, so it can't
    /// live in `dispatch` itself). `tool` is the wire name (`id__tool`),
    /// `name` the command the user typed (for error echo — the wire name
    /// is meaningless to them).
    PluginTool {
        tool: String,
        name: String,
        args: String,
    },
    /// Wrap the result into a normal prompt and continue the turn.
    FeedToAgent(String),
}

/// State-changing commands the session executes.
#[derive(Debug)]
pub enum ControlOp {
    /// `/clear` — wipe history back to the system prompt.
    ClearHistory,
    /// `/compact` — force a compaction pass.
    Compact,
    /// `/undo` — reverse the last turn's writes (HunkTracker).
    UndoLastTurn,
    /// `/model <provider>/<model>` — hot-swap for the next turn.
    SetModel { provider: String, model: String },
}

/// Context a command needs — session passes itself in pieces.
pub struct CommandCtx<'a> {
    pub history: &'a mut Vec<ChatMessage>,
    pub permission_mode: &'a str,
    pub workspace_root: &'a std::path::Path,
    /// Persistent memory handle — `/remember`, `/forget`, `/memory` operate
    /// on the persona k/v table. `None` when the session has no store.
    pub memory: Option<&'a husk_context::memory::MemoryStore>,
    /// Enabled plugins' declared slash commands — a snapshot the session
    /// refreshes per dispatch (plugins can reload mid-session).
    pub plugin_commands: &'a [agent_plugin::PluginCommand],
    /// Emit a UI event (status/system message) — the shared sink keeps the
    /// ctx `Send` so `handle` futures can `tokio::spawn`.
    pub ui_tx: &'a agent_kernel::channels::UiSink,
    /// The session's linked workspaces. `@path` reaches them too (by absolute
    /// path only — a relative token always names the workspace).
    pub linked_roots: &'a [agent_capabilities::LinkedRoot],
}

/// The registry — built-ins first; plugin commands register under
/// `plugin_id:name`.
pub struct CommandRegistry;

impl CommandRegistry {
    pub fn requires_confirmation(text: &str) -> bool {
        matches!(text.trim(), "/clear" | "/undo")
    }

    pub fn can_steer(text: &str) -> bool {
        let token = text.split_whitespace().next().unwrap_or_default();
        !token.strip_prefix(['/', '$']).is_some_and(|name| {
            !name.is_empty()
                && name
                    .chars()
                    .all(|c| c.is_alphanumeric() || "_.-:".contains(c))
        })
    }

    /// Intercept a `/x` or `$x` input. Returns `Some(result)` when it was a
    /// command, `None` when the text should fall through to the LLM
    /// (unknown `/x`/`$x` gets a hint but still feeds through as a prompt —
    /// the contract). `$` is a skill-only trigger: `$name` never matches
    /// built-ins, so `$clear` can't wipe history.
    pub async fn try_run(text: &str, ctx: &mut CommandCtx<'_>) -> Option<CommandResult> {
        let t = text.trim();
        let (name, args) = t
            .split_once(char::is_whitespace)
            .map(|(n, a)| (n, a.trim()))
            .unwrap_or((t, ""));
        if let Some(cmd) = name.strip_prefix('/') {
            return Some(Self::dispatch(cmd, args, t, ctx));
        }
        // `$skill` — dollar trigger resolves ONLY against the skill dirs.
        if let Some(skill_name) = name.strip_prefix('$') {
            let skills = crate::skill::Catalog::new(ctx.workspace_root);
            if let Ok(skill) = skills.load(skill_name, Some(args)) {
                return Some(CommandResult::FeedToAgent(agent_skills::prompt::for_user(
                    &skill,
                    &format!("${skill_name}"),
                )));
            }
            let line = format!("`${skill_name}` 不是可用技能 — 已作为普通消息发送");
            let _ = ctx.ui_tx.send(UiEvent::SystemMessage(line.clone()));
            ctx.history.push(ChatMessage::notice(line));
            return Some(CommandResult::FeedToAgent(expand_user_tokens(
                t,
                ctx.workspace_root,
                ctx.linked_roots,
            )));
        }
        // Plain prompt — still expand `@path`/`$skill` mentions so the
        // model sees file contents / skill instructions, not bare tokens.
        let expanded = expand_user_tokens(t, ctx.workspace_root, ctx.linked_roots);
        if expanded != t {
            return Some(CommandResult::FeedToAgent(expanded));
        }
        None
    }

    /// `/x` dispatch — built-ins, plugin commands, then workspace skills.
    fn dispatch(name: &str, args: &str, original: &str, ctx: &mut CommandCtx<'_>) -> CommandResult {
        if matches!(
            name,
            "clear" | "compact" | "undo" | "skills" | "memory" | "diff"
        ) && !args.is_empty()
        {
            return CommandResult::Reply(format!("用法：/{name}，请移除多余内容或附件"));
        }
        if matches!(name, "remember" | "forget" | "model")
            && args.lines().any(|l| {
                l.starts_with("<attached-file ")
                    || l.starts_with("<attached-image ")
                    || l.starts_with("[attached binary:")
            })
        {
            return CommandResult::Reply(format!("/{name} 不支持附件"));
        }
        match name {
            "clear" => CommandResult::Control(ControlOp::ClearHistory),
            "compact" => CommandResult::Control(ControlOp::Compact),
            "undo" => CommandResult::Control(ControlOp::UndoLastTurn),
            // Memory surface — the user-facing half of the persona table the
            // `remember` tool and the turn distiller also write.
            "remember" => {
                let Some(m) = ctx.memory else {
                    return CommandResult::Reply("memory store unavailable".into());
                };
                let text = args.trim();
                if text.is_empty() {
                    return CommandResult::Reply(
                        "usage: /remember <durable note or preference>".into(),
                    );
                }
                // Same gate as the `remember` tool: a pasted credential would be
                // injected into every later prompt.
                if husk_context::memory::distill::looks_secret(text) {
                    return CommandResult::Reply(
                        "refused: this looks like a credential — memory keeps preferences \
                         and project facts, never secrets."
                            .into(),
                    );
                }
                // Keys are user/agent-visible labels — `/remember` takes the
                // lowest free `note<N>` so `/forget <key>` can address it.
                match m.remember_note(text) {
                    Ok(key) => CommandResult::Reply(format!(
                        "remembered `{key}` — `/forget {key}` removes it"
                    )),
                    Err(e) => CommandResult::Reply(format!("memory write failed: {e}")),
                }
            }
            "forget" => {
                let Some(m) = ctx.memory else {
                    return CommandResult::Reply("memory store unavailable".into());
                };
                let key = args.trim();
                if key.is_empty() || key.contains(char::is_whitespace) {
                    return CommandResult::Reply(
                        "usage: /forget <key> — `/memory` lists keys".into(),
                    );
                }
                match m.remove_persona(key) {
                    Ok(true) => CommandResult::Reply(format!("forgot `{key}`")),
                    Ok(false) => CommandResult::Reply(format!("no memory named `{key}`")),
                    Err(e) => CommandResult::Reply(format!("memory write failed: {e}")),
                }
            }
            "memory" => {
                let Some(m) = ctx.memory else {
                    return CommandResult::Reply("memory store unavailable".into());
                };
                let persona = m.all_persona().unwrap_or_default();
                let mut out = String::from("── persona ──\n");
                if persona.is_empty() {
                    out.push_str(
                        "(empty — `/remember <note>` or the agent's `remember` tool adds one)\n",
                    );
                } else {
                    for p in &persona {
                        out.push_str(&format!("`{}`: {}\n", p.key, p.value));
                    }
                }
                CommandResult::Reply(out)
            }
            "skills" => CommandResult::Reply(
                crate::skill::Catalog::new(ctx.workspace_root).catalog_listing(),
            ),
            "model" => {
                let target = match args.split_once(char::is_whitespace) {
                    Some((p, m)) if !p.contains('/') => Some((p, m.trim_start())),
                    _ => args.split_once('/'),
                };
                let Some((provider, model)) = target.filter(|(p, m)| {
                    !p.is_empty() && !m.is_empty() && !m.contains(char::is_whitespace)
                }) else {
                    return CommandResult::Reply("usage: /model <provider>/<model>".into());
                };
                CommandResult::Control(ControlOp::SetModel {
                    provider: provider.into(),
                    model: model.into(),
                })
            }
            "diff" => CommandResult::Reply("请在桌面输入框打开「改动」".into()),
            "browser" => {
                if !crate::browser::agent_enabled() {
                    return CommandResult::Reply(
                        "请先在「设置 › 浏览器」中启用浏览器并允许智能体操作网页。".into(),
                    );
                }
                if args.is_empty() {
                    return CommandResult::Reply("用法：/browser <要执行的任务>".into());
                }
                CommandResult::FeedToAgent(format!(
                    "/browser {}",
                    expand_user_tokens(args, ctx.workspace_root, ctx.linked_roots)
                ))
            }
            "computer" | "电脑控制" => computer_command(
                crate::desktop::settings().enabled,
                args,
                ctx.workspace_root,
                ctx.linked_roots,
            ),
            _ => {
                // Plugin-declared commands — a manifest's `capabilities.commands`
                // resolves before the skill fallback: an explicit declaration
                // wins over a heuristic skill load. Both spellings match —
                // `/id:name` (collision-safe) and bare `/name` (first enabled
                // plugin's wins when several declare the same name).
                if let Some(pc) = ctx
                    .plugin_commands
                    .iter()
                    .find(|c| c.qualified() == name)
                    .or_else(|| ctx.plugin_commands.iter().find(|c| c.name == name))
                {
                    if let Some(tool) = pc.action.strip_prefix("tool:") {
                        return CommandResult::PluginTool {
                            tool: agent_plugin::wire_tool_name(&pc.plugin_id, tool),
                            name: name.to_string(),
                            args: args.to_string(),
                        };
                    }
                    if let Some(prompt) = pc.action.strip_prefix("prompt:") {
                        // Keep a self-contained snapshot for retry. The desktop folds
                        // this block back to the qualified command and typed arguments.
                        let fence = backtick_fence(prompt);
                        let body = format!(
                            "The user invoked the `/{}` plugin command. Follow these instructions:\n{fence}\n{prompt}\n{fence}\n\n{args}",
                            pc.qualified()
                        );
                        return CommandResult::FeedToAgent(body);
                    }
                    return CommandResult::Reply(format!(
                        "`/{name}` declared an unrecognized action `{}` — expected `tool:` or `prompt:`",
                        pc.action
                    ));
                }
                // Skill fallback — `/{name}` resolves against the workspace +
                // user skill dirs; the skill body is inlined into the turn
                // so the model follows it as instructions.
                let skills = crate::skill::Catalog::new(ctx.workspace_root);
                if let Ok(skill) = skills.load(name, Some(args)) {
                    CommandResult::FeedToAgent(agent_skills::prompt::for_user(
                        &skill,
                        &format!("/{name}"),
                    ))
                } else {
                    // Unknown /x → hint + fall through as a normal prompt.
                    let line = format!("`/{name}` 不是命令或技能，将按普通消息处理");
                    let _ = ctx.ui_tx.send(UiEvent::SystemMessage(line.clone()));
                    ctx.history.push(ChatMessage::notice(line));
                    CommandResult::FeedToAgent(expand_user_tokens(
                        original,
                        ctx.workspace_root,
                        ctx.linked_roots,
                    ))
                }
            }
        }
    }
}

pub use husk_device::control::original_device_prompt;
use husk_device::control::{COMPUTER_PROMPT_PREFIX, MANAGED_DESKTOP_PREFIX};

/// Build the `/computer` command outcome without touching global settings so
/// unit tests can cover enabled/disabled states deterministically.
fn computer_command(
    enabled: bool,
    args: &str,
    workspace_root: &Path,
    linked_roots: &[agent_capabilities::LinkedRoot],
) -> CommandResult {
    if !enabled {
        return CommandResult::Reply(
            "电脑控制已在设置中禁用，请先在「设置 › 电脑控制」中启用。".into(),
        );
    }
    let task = args.trim();
    if task.is_empty() {
        return CommandResult::Reply("用法：/computer <要执行的任务>".into());
    }
    let expanded = expand_user_tokens(task, workspace_root, linked_roots);
    // Device guidance follows the visible tool schema. Keep it out of user history.
    CommandResult::FeedToAgent(format!("/computer {expanded}"))
}

/// Strip expanded command/skill preambles, inlined file blocks, attachments,
/// and raw leading command tokens so provisional titles and title requests
/// reflect the user's actual request instead of internal command syntax.
pub(crate) fn user_intent_text(raw: &str) -> String {
    let raw = raw.strip_prefix(MANAGED_DESKTOP_PREFIX).unwrap_or(raw);
    let mut text = raw.trim();
    if let Some(rest) = text.strip_prefix(COMPUTER_PROMPT_PREFIX) {
        text = rest.trim();
    } else if let Some(after) = text.strip_prefix("The user invoked the `") {
        if let Some((token, snapshot)) =
            after.split_once("` plugin command. Follow these instructions:\n")
        {
            // The snapshot uses a fence longer than every run in the template.
            // Truncated previews must not expose the template either.
            text = snapshot
                .split_once('\n')
                .filter(|(fence, _)| fence.len() >= 3 && fence.bytes().all(|b| b == b'`'))
                .and_then(|(fence, rest)| rest.split_once(&format!("\n{fence}\n\n")))
                .map(|(_, args)| args.trim())
                .filter(|args| !args.is_empty())
                .unwrap_or_else(|| token.trim_start_matches('/'));
        } else if let Some((token, body)) =
            after.split_once("` skill. Follow its instructions exactly.\n\n---\n")
        {
            text = body
                .rsplit_once("Skill arguments: ")
                .map(|(_, args)| args.trim())
                .unwrap_or_else(|| token.trim_start_matches(['/', '$']));
        }
    }
    let text = collapse_inlined_blocks(text);
    let trimmed = text.trim();
    if let Some((head, rest)) = trimmed.split_once(char::is_whitespace) {
        let rest = rest.trim();
        let is_raw_command = matches!(
            head,
            "/computer"
                | "/电脑控制"
                | "/browser"
                | "/compact"
                | "/clear"
                | "/undo"
                | "/remember"
                | "/forget"
                | "/model"
                | "/diff"
                | "/skills"
                | "/memory"
        ) || head
            .strip_prefix('/')
            .is_some_and(|name| name.contains(':') && !name.is_empty())
            || head.strip_prefix('$').is_some_and(|name| {
                name.chars()
                    .next()
                    .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
                    && name
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || "_.-".contains(c))
            });
        if is_raw_command && !rest.is_empty() {
            return rest.to_owned();
        }
    }
    trimmed.to_owned()
}

fn collapse_inlined_blocks(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut lines = text.lines();
    while let Some(line) = lines.next() {
        let trimmed = line.trim();
        // Skip `<workspace-file path="...">` / `<attached-file path="...">` fenced blocks.
        if let Some(path) = trimmed
            .strip_prefix("`<workspace-file path=\"")
            .and_then(|s| s.strip_suffix("\">`"))
            .or_else(|| {
                trimmed
                    .strip_prefix("<attached-file path=\"")
                    .and_then(|s| s.strip_suffix("\">"))
            })
        {
            let fence = lines.next().map(str::trim).unwrap_or_default();
            if fence.len() >= 3 && fence.bytes().all(|b| b == b'`') {
                for inner in lines.by_ref() {
                    if inner.trim() == fence {
                        break;
                    }
                }
                if !out.is_empty() && !out.ends_with(' ') && !out.ends_with('\n') {
                    out.push(' ');
                }
                out.push('@');
                out.push_str(path);
                continue;
            }
        }
        // Drop attachment markers.
        if (trimmed.starts_with("<attached-image path=\"") && trimmed.ends_with("/>"))
            || (trimmed.starts_with("[attached ") && trimmed.ends_with(']'))
        {
            continue;
        }
        // Drop inline `<skill name="...">` wrappers expanded by `expand_user_tokens`.
        if let Some(name) = trimmed
            .strip_prefix("`<skill name=\"")
            .and_then(|s| s.strip_suffix("\">`"))
        {
            let next = lines.next().unwrap_or_default();
            if next.starts_with("The user invoked the `")
                && next.contains("` skill. Follow its instructions exactly.")
            {
                if !out.is_empty() && !out.ends_with(' ') && !out.ends_with('\n') {
                    out.push(' ');
                }
                out.push_str(name);
                // Consume the remainder of the injected skill instructions.
                for _ in lines.by_ref() {}
                break;
            }
            out.push_str(line);
            out.push('\n');
            out.push_str(next);
            out.push('\n');
            continue;
        }
        if !out.is_empty() && !out.ends_with('\n') {
            out.push('\n');
        }
        out.push_str(line);
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Return a backtick fence strictly longer than any backtick run in `text`
/// (minimum 3), so files containing Markdown code fences cannot prematurely
/// close `<workspace-file>` blocks.
fn backtick_fence(text: &str) -> String {
    let mut longest = 0usize;
    let mut run = 0usize;
    for b in text.bytes() {
        if b == b'`' {
            run += 1;
            if run > longest {
                longest = run;
            }
        } else {
            run = 0;
        }
    }
    "`".repeat((longest + 1).max(3))
}

fn plugin_reference(word: &str) -> Option<&str> {
    word.strip_prefix("@plugin:").filter(|s| {
        !s.is_empty()
            && s.len() <= 64
            && s.bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
    })
}

pub(crate) fn plugin_references(text: &str) -> impl Iterator<Item = &str> {
    text.split_whitespace().filter_map(plugin_reference)
}

/// Parse only original tokens. File contents and skill bodies are opaque,
/// including when they contain references to other files or procedures.
fn expand_user_tokens(
    text: &str,
    root: &Path,
    linked: &[agent_capabilities::LinkedRoot],
) -> String {
    if !text.contains(['@', '$']) {
        return text.to_owned();
    }
    let root_canon = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    let mut out = String::with_capacity(text.len());
    for part in text.split_inclusive(char::is_whitespace) {
        let word = part.trim_end();
        let suffix = &part[word.len()..];
        if let Some(token) = word.strip_prefix('$').filter(|v| !v.is_empty()) {
            // A skill name can't start with a digit/paren — `$5`, `$(x)`
            // skip the filesystem lookup entirely.
            let looks_like_name = token
                .chars()
                .next()
                .is_some_and(|c| c.is_alphabetic() || c == '_');
            let resolved = looks_like_name
                .then(|| crate::skill::Catalog::new(root).load(token, None).ok())
                .flatten();
            if let Some(skill) = resolved {
                out.push_str(&format!(
                    "\n\n`<skill name=\"{token}\">`\n{}\n",
                    agent_skills::prompt::for_user(&skill, &format!("${token}"))
                ));
            } else {
                out.push_str(word);
            }
        } else if let Some(id) = plugin_reference(word) {
            out.push_str(&format!("【使用插件 {id} 的可用工具（{id}__ 前缀）】"));
        } else if let Some(token) = word
            .strip_prefix('@')
            .filter(|v| !v.is_empty() && !v.starts_with('@'))
        {
            append_file(&mut out, token, &root_canon, linked);
        } else {
            out.push_str(word);
        }
        out.push_str(suffix);
    }
    out
}

fn append_file(
    out: &mut String,
    token: &str,
    root_canon: &Path,
    linked: &[agent_capabilities::LinkedRoot],
) {
    // Resolve inside the workspace, or inside a linked workspace for an
    // absolute token — that is the only way to name a file the workspace
    // root cannot reach. A relative token always means the workspace.
    // `..`/`.` are normalized lexically first so a non-existent escape
    // target is still caught (canonicalize fails on missing files).
    let rel = Path::new(token);
    let mut norm = PathBuf::new();
    let mut escapes = rel.is_absolute();
    for comp in rel.components() {
        use std::path::Component::*;
        match comp {
            ParentDir => {
                if !norm.pop() {
                    escapes = true;
                }
            }
            CurDir => {}
            Normal(c) => norm.push(c),
            RootDir | Prefix(_) => escapes = true,
        }
    }
    let canon = if rel.is_absolute() {
        rel.canonicalize().unwrap_or_else(|_| rel.to_path_buf())
    } else {
        let joined = root_canon.join(&norm);
        joined.canonicalize().unwrap_or_else(|_| joined.clone())
    };
    let in_workspace = !escapes && canon.starts_with(root_canon);
    let in_linked = linked.iter().any(|r| canon.starts_with(&r.path));
    if !in_workspace && !in_linked {
        out.push_str(&format!("`@{token}` (outside workspace — not inlined)"));

        return;
    }
    let read_bounded = || -> std::io::Result<(Vec<u8>, u64)> {
        use std::io::Read as _;
        let file = std::fs::File::open(&canon)?;
        let total = file.metadata()?.len();
        let mut buf = Vec::with_capacity((total as usize).min(MAX_MENTION_BYTES + 1));
        file.take((MAX_MENTION_BYTES + 1) as u64)
            .read_to_end(&mut buf)?;
        Ok((buf, total))
    };
    match read_bounded() {
        Ok((bytes, total)) if !bytes.contains(&0) => {
            let truncated = bytes.len() > MAX_MENTION_BYTES || total as usize > MAX_MENTION_BYTES;
            let cut = if bytes.len() > MAX_MENTION_BYTES {
                let mut n = MAX_MENTION_BYTES;
                // Back off at most 3 bytes to avoid splitting a multi-byte UTF-8 sequence.
                while n > 0 && (bytes[n] & 0b1100_0000) == 0b1000_0000 {
                    n -= 1;
                }
                &bytes[..n]
            } else {
                &bytes[..]
            };
            let body = String::from_utf8_lossy(cut);
            let trunc = if truncated {
                let dropped = total.saturating_sub(cut.len() as u64);
                format!("\n… ({dropped} bytes truncated)")
            } else {
                String::new()
            };
            let fence = backtick_fence(&body);
            out.push_str(&format!(
                "\n\n`<workspace-file path=\"{token}\">`\n{fence}\n{body}{trunc}\n{fence}\n"
            ));
        }
        Ok(_) => {
            out.push_str(&format!("`@{token}` (binary file — not inlined)"));
        }
        Err(_) => {
            out.push_str(&format!("`@{token}` (not found — left as literal)"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Write a `.agents/skills/<name>/SKILL.md` into a tempdir workspace.
    fn skill_ws() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_path_buf();
        std::fs::create_dir_all(root.join(".agents/skills/review")).unwrap();
        std::fs::write(
            root.join(".agents/skills/review/SKILL.md"),
            "---\nname: review\ndescription: review code carefully\n---\n\nLook for bugs.\n",
        )
        .unwrap();
        // A no-front-matter skill — name falls back to the directory.
        std::fs::create_dir_all(root.join(".agents/skills/deploy")).unwrap();
        std::fs::write(root.join(".agents/skills/deploy/SKILL.md"), "ship it\n").unwrap();
        std::fs::write(root.join("main.rs"), "fn main() {}\n").unwrap();
        (dir, root)
    }

    /// The scanner is metadata-only now — the body arrives from the loader,
    /// frontmatter stripped. This asserts the split holds end to end.
    #[test]
    fn metadata_carries_the_summary_and_the_loader_carries_the_body() {
        let (_d, root) = skill_ws();
        let skills = agent_skills::scanner::scan_skills(&root);
        assert_eq!(skills.len(), 2);

        let manager = crate::skill::Catalog::new(&root);
        let review = manager.load("review", None).unwrap();
        assert_eq!(review.description, "review code carefully");
        assert!(review.body.contains("Look for bugs."));
        assert!(
            !review.body.contains("name:"),
            "front-matter must not reach the body"
        );

        // A no-front-matter skill still loads (name from the directory).
        let deploy = manager.load("deploy", None).unwrap();
        assert!(deploy.body.contains("ship it"));

        // …and the metadata path never read either body.
        let meta = skills.iter().find(|s| s.name == "deploy").unwrap();
        assert_eq!(meta.description, "");
        assert_eq!(meta.path.file_name().unwrap(), "SKILL.md");
    }

    #[tokio::test]
    async fn slash_skill_feeds_agent_with_body() {
        let (_d, root) = skill_ws();
        let (tx, _rx) = agent_kernel::channels::UiSink::channel();
        let mut hist = Vec::new();
        let mut ctx = CommandCtx {
            history: &mut hist,
            permission_mode: "default",
            workspace_root: &root,
            linked_roots: &[],
            memory: None,
            plugin_commands: &[],
            ui_tx: &tx,
        };
        let res = CommandRegistry::try_run("/review", &mut ctx).await.unwrap();
        match res {
            CommandResult::FeedToAgent(p) => {
                assert!(p.contains("`/review` skill"));
                assert!(p.contains("Look for bugs."));
            }
            _ => panic!("expected FeedToAgent, got {res:?}"),
        }
    }

    #[tokio::test]
    async fn bundled_skill_commands_share_the_catalog() {
        let (_dir, root) = skill_ws();
        let (tx, _rx) = agent_kernel::channels::UiSink::channel();
        let mut history = Vec::new();
        let mut ctx = CommandCtx {
            history: &mut history,
            permission_mode: "default",
            workspace_root: &root,
            linked_roots: &[],
            memory: None,
            plugin_commands: &[],
            ui_tx: &tx,
        };
        let CommandResult::Reply(names) =
            CommandRegistry::try_run("/skills", &mut ctx).await.unwrap()
        else {
            panic!("expected skill list");
        };
        for (name, heading) in [
            ("computer-control", "# Computer control"),
            ("browser-control", "# Browser control"),
        ] {
            assert!(names.contains(name));
            for command in [
                format!("/{name}"),
                format!("${name}"),
                format!("use ${name}"),
            ] {
                let CommandResult::FeedToAgent(text) =
                    CommandRegistry::try_run(&command, &mut ctx).await.unwrap()
                else {
                    panic!("expected skill expansion");
                };
                assert!(text.contains(heading));
            }
        }
    }

    #[tokio::test]
    async fn slash_skill_passes_args() {
        let (_d, root) = skill_ws();
        let (tx, _rx) = agent_kernel::channels::UiSink::channel();
        let mut hist = Vec::new();
        let mut ctx = CommandCtx {
            history: &mut hist,
            permission_mode: "default",
            workspace_root: &root,
            linked_roots: &[],
            memory: None,
            plugin_commands: &[],
            ui_tx: &tx,
        };
        let res = CommandRegistry::try_run("/review src/", &mut ctx)
            .await
            .unwrap();
        match res {
            CommandResult::FeedToAgent(p) => assert!(p.contains("Skill arguments: src/")),
            _ => panic!("expected FeedToAgent"),
        }
    }

    #[tokio::test]
    async fn unknown_slash_falls_back_to_prompt() {
        let (_d, root) = skill_ws();
        let (tx, _rx) = agent_kernel::channels::UiSink::channel();
        let mut hist = Vec::new();
        let mut ctx = CommandCtx {
            history: &mut hist,
            permission_mode: "default",
            workspace_root: &root,
            linked_roots: &[],
            memory: None,
            plugin_commands: &[],
            ui_tx: &tx,
        };
        let res = CommandRegistry::try_run("/nonexistent", &mut ctx)
            .await
            .unwrap();
        match res {
            CommandResult::FeedToAgent(p) => assert_eq!(p, "/nonexistent"),
            _ => panic!("expected FeedToAgent"),
        }
    }

    #[tokio::test]
    async fn at_mention_inlines_file_content() {
        let (_d, root) = skill_ws();
        let (tx, _rx) = agent_kernel::channels::UiSink::channel();
        let mut hist = Vec::new();
        let mut ctx = CommandCtx {
            history: &mut hist,
            permission_mode: "default",
            workspace_root: &root,
            linked_roots: &[],
            memory: None,
            plugin_commands: &[],
            ui_tx: &tx,
        };
        let res = CommandRegistry::try_run("check @main.rs please", &mut ctx)
            .await
            .unwrap();
        match res {
            CommandResult::FeedToAgent(p) => {
                assert!(p.contains("fn main() {}"), "inlined body missing: {p}");
                assert!(p.contains("path=\"main.rs\""));
            }
            _ => panic!("expected FeedToAgent"),
        }
    }

    #[test]
    fn inserted_content_is_never_expanded_as_user_input() {
        let (_dir, root) = skill_ws();
        std::fs::write(
            root.join(".agents/skills/deploy/SKILL.md"),
            "inspect @main.rs",
        )
        .unwrap();
        std::fs::write(root.join("input.txt"), "$review @main.rs").unwrap();
        let text = expand_user_tokens("use $deploy and @input.txt", &root, &[]);
        assert_eq!(text.matches("@main.rs").count(), 2);
        assert!(!text.contains("fn main") && !text.contains("Look for bugs"));
    }

    #[test]
    fn mid_text_skill_ref_inlines_body() {
        let (_d, root) = skill_ws();
        let out = expand_user_tokens("用 $review 检查这段代码", &root, &[]);
        assert!(out.contains("<skill name=\"review\">"), "{out}");
        assert!(out.contains("Look for bugs."), "{out}");
        assert!(out.contains("invoked the `$review` skill"), "{out}");
        // The token is consumed — no stray `$review` remains.
        assert!(!out.contains(" $review "), "{out}");
    }

    #[test]
    fn skill_refs_stay_literal_when_shell_or_unknown() {
        let (_d, root) = skill_ws();
        let t = "echo $HOME 和 $5 和 $(cmd) 和 $unknown";
        assert_eq!(expand_user_tokens(t, &root, &[]), t);
    }

    #[test]
    fn user_tokens_expand_both_kinds_in_a_single_pass() {
        let (_d, root) = skill_ws();
        let out = expand_user_tokens("用 $review 检查 @main.rs", &root, &[]);
        assert!(out.contains("<skill name=\"review\">"), "{out}");
        assert!(out.contains("path=\"main.rs\""), "{out}");
    }

    /// An absolute token may name a file in a linked workspace; a relative one
    /// never does, and an absolute token outside every root stays literal.
    #[test]
    fn at_mentions_reach_linked_workspaces_by_absolute_path() {
        let (_d, root) = skill_ws();
        let elsewhere = tempfile::tempdir().unwrap();
        let linked = elsewhere.path().canonicalize().unwrap();
        std::fs::write(linked.join("kernel.rs"), "fn linked() {}\n").unwrap();
        let roots = [agent_capabilities::LinkedRoot {
            path: linked.clone(),
            access: agent_capabilities::RootAccess::Read,
        }];
        let abs = linked.join("kernel.rs");
        let out = expand_user_tokens(&format!("look at @{}", abs.display()), &root, &roots);
        assert!(out.contains("fn linked()"), "{out}");

        let out = expand_user_tokens(&format!("look at @{}", abs.display()), &root, &[]);
        assert!(out.contains("outside workspace — not inlined"), "{out}");

        let out = expand_user_tokens("look at @kernel.rs", &root, &roots);
        assert!(out.contains("not found — left as literal"), "{out}");
    }

    #[tokio::test]
    async fn at_mention_escapes_are_blocked() {
        let (_d, root) = skill_ws();
        let (tx, _rx) = agent_kernel::channels::UiSink::channel();
        let mut hist = Vec::new();
        let mut ctx = CommandCtx {
            history: &mut hist,
            permission_mode: "default",
            workspace_root: &root,
            linked_roots: &[],
            memory: None,
            plugin_commands: &[],
            ui_tx: &tx,
        };
        let res = CommandRegistry::try_run("read @../outside.txt", &mut ctx)
            .await
            .unwrap();
        match res {
            CommandResult::FeedToAgent(p) => {
                assert!(p.contains("outside workspace"), "escape not blocked: {p}");
            }
            _ => panic!("expected FeedToAgent"),
        }
    }

    #[tokio::test]
    async fn email_like_at_is_left_alone() {
        let (_d, root) = skill_ws();
        let (tx, _rx) = agent_kernel::channels::UiSink::channel();
        let mut hist = Vec::new();
        let mut ctx = CommandCtx {
            history: &mut hist,
            permission_mode: "default",
            workspace_root: &root,
            linked_roots: &[],
            memory: None,
            plugin_commands: &[],
            ui_tx: &tx,
        };
        // `a@b` — the `@` isn't at a token boundary, so no expansion and the
        // text falls through unchanged (None → normal prompt path).
        assert!(CommandRegistry::try_run("mail a@b.com", &mut ctx)
            .await
            .is_none());
    }

    #[test]
    fn scan_finds_claude_and_pi_skill_dirs() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join(".claude/skills/review")).unwrap();
        std::fs::write(
            root.join(".claude/skills/review/SKILL.md"),
            "---\nname: claude-review\n---\nbody\n",
        )
        .unwrap();
        std::fs::create_dir_all(root.join(".pi/skills/harness")).unwrap();
        std::fs::write(root.join(".pi/skills/harness/SKILL.md"), "pi body\n").unwrap();

        let skills = agent_skills::scanner::scan_skills(&root);
        assert!(skills.iter().any(|s| s.name == "claude-review"));
        // No front-matter → falls back to the directory name.
        assert!(skills.iter().any(|s| s.name == "harness"));
        assert!(!skills.iter().any(|s| s.global));
    }

    #[tokio::test]
    async fn dollar_trigger_dispatches_skill_only() {
        let (_d, root) = skill_ws();
        let (tx, _rx) = agent_kernel::channels::UiSink::channel();
        let mut hist = Vec::new();
        let mut ctx = CommandCtx {
            history: &mut hist,
            permission_mode: "default",
            workspace_root: &root,
            linked_roots: &[],
            memory: None,
            plugin_commands: &[],
            ui_tx: &tx,
        };
        // `$review` resolves the workspace skill…
        let res = CommandRegistry::try_run("$review src/", &mut ctx)
            .await
            .unwrap();
        match res {
            CommandResult::FeedToAgent(p) => {
                assert!(p.contains("`$review` skill"));
                assert!(p.contains("Look for bugs."));
                assert!(p.contains("Skill arguments: src/"));
            }
            _ => panic!("expected FeedToAgent, got {res:?}"),
        }
        // …but never a built-in — `$clear` is NOT `/clear`.
        let res = CommandRegistry::try_run("$clear", &mut ctx).await.unwrap();
        match res {
            CommandResult::FeedToAgent(p) => assert_eq!(p, "$clear"),
            _ => panic!("$clear must not dispatch the /clear built-in"),
        }
    }

    /// `/remember` writes a persona note under an auto `note<N>` key,
    /// `/memory` renders it, `/forget` removes it — the user-facing surface
    /// of the same table the `remember` tool and distiller write.
    #[tokio::test]
    async fn remember_refuses_a_credential_note() {
        let dir = tempfile::tempdir().unwrap();
        let store =
            husk_context::memory::MemoryStore::open(&dir.path().join("m.db"), dir.path()).unwrap();
        let (_d, root) = skill_ws();
        let (tx, _rx) = agent_kernel::channels::UiSink::channel();
        let mut hist = Vec::new();
        let mut ctx = CommandCtx {
            history: &mut hist,
            permission_mode: "default",
            workspace_root: &root,
            linked_roots: &[],
            memory: Some(&store),
            plugin_commands: &[],
            ui_tx: &tx,
        };

        let res = CommandRegistry::try_run(
            "/remember sk-proj-abcdefghijklmnopqrstuvwxyz0123456789",
            &mut ctx,
        )
        .await
        .unwrap();
        match res {
            CommandResult::Reply(r) => assert!(r.contains("credential"), "{r}"),
            _ => panic!("expected Reply"),
        }
        assert!(
            store.all_persona().unwrap().is_empty(),
            "credential was stored"
        );
    }

    #[tokio::test]
    async fn remember_memory_forget_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let store =
            husk_context::memory::MemoryStore::open(&dir.path().join("m.db"), dir.path()).unwrap();
        let (_d, root) = skill_ws();
        let (tx, _rx) = agent_kernel::channels::UiSink::channel();
        let mut hist = Vec::new();
        let mut ctx = CommandCtx {
            history: &mut hist,
            permission_mode: "default",
            workspace_root: &root,
            linked_roots: &[],
            memory: Some(&store),
            plugin_commands: &[],
            ui_tx: &tx,
        };

        for input in [
            "/clear example",
            "/undo\t说明",
            "/compact /remember yes",
            "/model test",
            "/model test/",
            "/remember note\n\n<attached-file path=\"example\">\n```\ntext\n```",
            "/remember\n\n<attached-image path=\"example\"/>",
            "/remember note\n\n[attached binary: example — binary file, not inlined]",
        ] {
            assert!(
                matches!(
                    CommandRegistry::try_run(input, &mut ctx).await,
                    Some(CommandResult::Reply(_))
                ),
                "{input}"
            );
        }
        assert!(store.all_persona().unwrap().is_empty());
        let res = CommandRegistry::try_run("/remember\n用中文回答", &mut ctx)
            .await
            .unwrap();
        match res {
            CommandResult::Reply(r) => assert!(r.contains("note1"), "{r}"),
            _ => panic!("expected Reply"),
        }

        // A second note takes the next free index.
        CommandRegistry::try_run("/remember 少写注释", &mut ctx)
            .await
            .unwrap();
        let keys: Vec<String> = store
            .all_persona()
            .unwrap()
            .into_iter()
            .map(|p| p.key)
            .collect();
        assert_eq!(keys, vec!["note1".to_string(), "note2".to_string()]);

        let res = CommandRegistry::try_run("/memory", &mut ctx).await.unwrap();
        match res {
            CommandResult::Reply(r) => {
                assert!(r.contains("`note1`: 用中文回答"), "{r}");
                assert!(r.contains("`note2`: 少写注释"), "{r}");
            }
            _ => panic!("expected Reply"),
        }

        let res = CommandRegistry::try_run("/forget note1", &mut ctx)
            .await
            .unwrap();
        match res {
            CommandResult::Reply(r) => assert!(r.contains("forgot"), "{r}"),
            _ => panic!("expected Reply"),
        }
        assert_eq!(store.persona("note1").unwrap(), None);

        // Deleting note1 frees its index — the next /remember reuses note1.
        CommandRegistry::try_run("/remember 再来一条", &mut ctx)
            .await
            .unwrap();
        assert_eq!(store.persona("note1").unwrap().as_deref(), Some("再来一条"));
    }

    /// Empty args and missing keys degrade to usage hints, never panics.
    #[tokio::test]
    async fn remember_forget_usage_errors() {
        let dir = tempfile::tempdir().unwrap();
        let store =
            husk_context::memory::MemoryStore::open(&dir.path().join("m.db"), dir.path()).unwrap();
        let (_d, root) = skill_ws();
        let (tx, _rx) = agent_kernel::channels::UiSink::channel();
        let mut hist = Vec::new();
        let mut ctx = CommandCtx {
            history: &mut hist,
            permission_mode: "default",
            workspace_root: &root,
            linked_roots: &[],
            memory: Some(&store),
            plugin_commands: &[],
            ui_tx: &tx,
        };
        let res = CommandRegistry::try_run("/remember", &mut ctx)
            .await
            .unwrap();
        match res {
            CommandResult::Reply(r) => assert!(r.contains("usage"), "{r}"),
            _ => panic!("expected Reply"),
        }
        let res = CommandRegistry::try_run("/forget nosuch", &mut ctx)
            .await
            .unwrap();
        match res {
            CommandResult::Reply(r) => assert!(r.contains("no memory"), "{r}"),
            _ => panic!("expected Reply"),
        }
    }

    #[test]
    fn steering_does_not_turn_a_queued_command_into_plain_text() {
        for text in [
            "/clear",
            " /remember\none",
            "/some:plugin args",
            "$review plan",
        ] {
            assert!(!CommandRegistry::can_steer(text), "{text}");
        }
        for text in ["ordinary", "/usr/bin/true", "explain /clear"] {
            assert!(CommandRegistry::can_steer(text), "{text}");
        }
    }

    fn plugin_cmds() -> Vec<agent_plugin::PluginCommand> {
        vec![
            agent_plugin::PluginCommand {
                plugin_id: "wasm-textutils".into(),
                name: "slugify".into(),
                description: "slug".into(),
                action: "tool:slugify".into(),
            },
            agent_plugin::PluginCommand {
                plugin_id: "docs".into(),
                name: "guide".into(),
                description: "guide".into(),
                action: "prompt:Read the docs.".into(),
            },
        ]
    }

    #[tokio::test]
    async fn slash_plugin_tool_command_returns_plugin_tool() {
        let (_d, root) = skill_ws();
        let (tx, _rx) = agent_kernel::channels::UiSink::channel();
        let mut hist = Vec::new();
        let cmds = plugin_cmds();
        let mut ctx = CommandCtx {
            history: &mut hist,
            permission_mode: "default",
            workspace_root: &root,
            linked_roots: &[],
            memory: None,
            plugin_commands: &cmds,
            ui_tx: &tx,
        };
        match CommandRegistry::try_run("/slugify hello world", &mut ctx)
            .await
            .unwrap()
        {
            CommandResult::PluginTool { tool, args, .. } => {
                // The wire name is `id__tool` — `dispatch_tool_call`
                // resolves it, a model call spelled the same way does too.
                assert_eq!(tool, "wasm-textutils__slugify");
                assert_eq!(args, "hello world");
            }
            _ => panic!("expected PluginTool"),
        }
    }

    #[tokio::test]
    async fn slash_plugin_qualified_and_prompt_forms() {
        let (_d, root) = skill_ws();
        let (tx, _rx) = agent_kernel::channels::UiSink::channel();
        let mut hist = Vec::new();
        let cmds = plugin_cmds();
        let mut ctx = CommandCtx {
            history: &mut hist,
            permission_mode: "default",
            workspace_root: &root,
            linked_roots: &[],
            memory: None,
            plugin_commands: &cmds,
            ui_tx: &tx,
        };
        // `/id:name` — the collision-safe spelling.
        match CommandRegistry::try_run("/wasm-textutils:slugify hi", &mut ctx)
            .await
            .unwrap()
        {
            CommandResult::PluginTool { tool, .. } => {
                assert_eq!(tool, "wasm-textutils__slugify")
            }
            _ => panic!("expected PluginTool"),
        }
        // `prompt:` action — body + typed args feed the agent.
        match CommandRegistry::try_run("/guide section-2", &mut ctx)
            .await
            .unwrap()
        {
            CommandResult::FeedToAgent(p) => {
                assert_eq!(
                    p,
                    "The user invoked the `/docs:guide` plugin command. Follow these instructions:\n```\nRead the docs.\n```\n\nsection-2"
                );
            }
            _ => panic!("expected FeedToAgent"),
        }
    }

    #[test]
    fn computer_command_preserves_intent_and_guards_empty_or_disabled() {
        let (_d, root) = skill_ws();
        match computer_command(false, "打开浏览器", &root, &[]) {
            CommandResult::Reply(msg) => assert!(msg.contains("设置 › 电脑控制")),
            _ => panic!("expected Reply when disabled"),
        }
        match computer_command(true, "   ", &root, &[]) {
            CommandResult::Reply(msg) => assert!(msg.contains("/computer")),
            _ => panic!("expected usage Reply when empty"),
        }
        match computer_command(true, "打开系统设置", &root, &[]) {
            CommandResult::FeedToAgent(prompt) => {
                assert_eq!(prompt, "/computer 打开系统设置");
                assert_eq!(original_device_prompt(&prompt), prompt);
                let legacy = format!("{COMPUTER_PROMPT_PREFIX}打开系统设置");
                assert_eq!(original_device_prompt(&legacy), prompt);
                assert_eq!(user_intent_text(&legacy), "打开系统设置");
                assert_eq!(user_intent_text(&prompt), "打开系统设置");
            }
            _ => panic!("expected FeedToAgent with task"),
        }
    }

    #[test]
    fn user_intent_text_strips_commands_preambles_and_inlined_blocks() {
        assert_eq!(user_intent_text("/computer 打开系统设置"), "打开系统设置");
        assert_eq!(user_intent_text("/browser 搜索资料"), "搜索资料");
        assert_eq!(
            user_intent_text("The user invoked the `/demo:brief` plugin command. Follow these instructions:\n````\nprivate\n```\nexample\n````\n\n整理纪要"),
            "整理纪要"
        );
        assert_eq!(
            user_intent_text("/demo:review 检查 auth.ts"),
            "检查 auth.ts"
        );
        assert_eq!(user_intent_text("$review 检查边界条件"), "检查边界条件");
        assert_eq!(
            user_intent_text(
                "The user invoked the `$review` skill. Follow its instructions exactly.\n\n---\n# Body\n\nSkill arguments: 检查 auth.ts"
            ),
            "检查 auth.ts"
        );
        assert_eq!(
            user_intent_text(
                "The user invoked the `/review` skill. Follow its instructions exactly.\n\n---\n# Body"
            ),
            "review"
        );
        assert_eq!(
            user_intent_text(
                "看下这个\n\n`<workspace-file path=\"src/main.rs\">`\n```\nfn main() {}\n```\n<attached-image path=\"/ws/.husk/a.png\" name=\"a.png\" />"
            ),
            "看下这个 @src/main.rs"
        );
        assert_eq!(
            user_intent_text("请帮我查看 /usr/local/bin 目录"),
            "请帮我查看 /usr/local/bin 目录"
        );
    }
}
