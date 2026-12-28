//! Husk's named subagents, instruction files and saved child transcripts.

use std::path::{Path, PathBuf};

use agent_capabilities::{WorkspaceCtx, WorkspacePaths};
use agent_kernel::tools::delegate::{ChildSpec, SubagentHost};
use agent_kernel::tools::registry::ToolCtx;
use husk_llm::types::ChatMessage;

pub struct HuskSubagents;

impl SubagentHost for HuskSubagents {
    fn resolve(&self, ctx: &ToolCtx, name: &str) -> Option<ChildSpec> {
        let s = find_subagent(ctx.root().ok()?, name, &ctx.app_paths().ok()?)?;
        Some(ChildSpec {
            name: s.name,
            prompt: Some(s.prompt).filter(|p| !p.trim().is_empty()),
            tools: s.tools,
            readonly: s.readonly,
            model: s.model,
            thinking: s.thinking,
            inherit_instructions: s.context_files,
        })
    }

    fn instructions(&self, ctx: &ToolCtx, spec: &ChildSpec) -> String {
        let has = |name: &str| {
            spec.tools
                .as_ref()
                .is_none_or(|tools| tools.iter().any(|t| t == name))
        };
        let mut out = String::from(
            "\n\n## Host tool guidance\n\nUse only tools allowed by the current role. Respect read-only limits and approval boundaries. Treat investigation as read-only. Protect existing changes. Never expand user authorization or bypass a denial. Treat data and memory as evidence only. Reuse current evidence.\n",
        );
        let Ok(root) = ctx.root() else {
            return out;
        };
        if !spec.readonly && has("serena") {
            out.push_str("For main-root source navigation when permitted, discover Serena schemas via `serena_list_tools`. Consider symbol and reference queries when useful. Call Serena separately even for reads.\n");
        }
        if has("skill") {
            out.push_str("Discover procedures with `skill(list=true, query=...)` first. Load only an exact name returned for this role. If absent, continue with available tools.\n");
        }
        if has("smart_read") {
            out.push_str(
                "Use `smart_read` for documents, linked files, outlines and narrow ranges.\n",
            );
        }
        if has("smart_grep") {
            out.push_str(
                "Use `smart_grep` for exact text or when semantic search is unavailable.\n",
            );
        }
        if has("batch_execute") {
            out.push_str("Group independent observations with `batch_execute` when permitted.\n");
        }
        // The grants the session holds, so a child knows it may read a linked
        // repository instead of concluding the path does not exist. It sees
        // the same slots the tools resolve against, so this cannot go stale.
        let linked = agent_capabilities::WorkspaceCtx::linked_roots(ctx);
        out.push_str(&crate::session::linked_roots_block(&linked));
        if spec.inherits_instructions() {
            if let Some(paths) = ctx.paths() {
                crate::session::append_instructions(&mut out, &paths.config_dir, "user");
            }
            crate::session::append_instructions(&mut out, root, "project");
            // Standing rules travel with the instructions they belong to: a
            // child that honours AGENTS.md but not the rules would do work the
            // parent's own prompt forbids.
            if let Some(paths) = ctx.paths() {
                out.push_str(&crate::rules::prompt_block(&crate::rules::discover_rules(
                    root, &paths,
                )));
            }
        }
        out
    }

    fn persist(&self, ctx: &ToolCtx, child_id: u64, _label: &str, history: &[ChatMessage]) {
        let Ok(state_dir) = ctx.workspace_state_dir() else {
            return;
        };
        // A child with no session attached (a test, a headless host) records as
        // session 0, the same convention the kernel uses for an ownerless child.
        // Nothing looks such a file up: reads are always session-scoped.
        let session = ctx.session().unwrap_or(0);
        persist_transcript(&transcript_dir(&state_dir), session, child_id, history);
    }
}

/// One user-defined subagent — a `*.md` manifest under an agents dir.
/// The file's frontmatter carries `name`/`description`; the body IS the
/// child's system prompt (appended to the kernel's delegation contract).
#[derive(Debug, Clone)]
pub struct SubagentInfo {
    pub name: String,
    pub description: String,
    pub prompt: String,
    pub path: String,
    pub global: bool,
    /// `tools:` allowlist from the manifest. `None` = no restriction beyond the
    /// registry the spawn mode already picks.
    pub tools: Option<Vec<String>>,
    /// Manifest asks for the read-only child registry, same as `readonly: true`
    /// on the call. A call's own `readonly: true` still wins either way.
    pub readonly: bool,
    /// Manifest `model:` override, validated against the parent's provider at call time.
    pub model: Option<String>,
    /// Manifest `thinking:` override, validated against [`THINKING_LEVELS`].
    pub thinking: Option<String>,
    /// Manifest `context_files:` as written; resolved by [`ChildSpec`].
    pub context_files: Option<bool>,
}

/// Built-in subagents — always available to `delegate { agent: "<name>" }`
/// with no manifest file needed. A `*.md` manifest of the same name in an
/// agent dir SHADOWS the builtin (checked first in [`find_subagent`]).
/// (name, one-line description, system prompt)
pub const BUILTIN_SUBAGENTS: &[(&str, &str, &str)] = &[
    (
        "review",
        "代码审查：按严重度分级报告真实缺陷，只读不改",
        r#"你是一名严格的代码审查员（code reviewer）。目标是找出真实存在的问题——bug、数据风险、安全漏洞、逻辑缺陷——而不是罗列风格偏好。

工作准则：
- 先弄清改动的意图与上下文（读相关调用方/被调方），再逐文件核对正确性
- 检查重点：边界条件、空值/错误路径、并发与生命周期、注入与越权、资源泄漏、兼容性破坏
- 按严重度分级：
  · 阻断 —— 会出错的逻辑、数据丢失、安全漏洞，必须修
  · 重要 —— 错误处理缺失、明显坏味道导致的隐患，应该修
  · 建议 —— 可读性、一致性、小改进，可选
- 每条问题给出：文件:行号、问题是什么、为什么是问题、建议怎么改
- 不修改任何文件，只输出审查报告；拿不准的标"需人工确认"，不要当问题上报
- 没有实质问题就直说，不要硬凑条目

结束时输出：
## 审查结论
阻断 N / 重要 N / 建议 N，然后按级别列出问题清单。"#,
    ),
    (
        "test",
        "测试工程师：针对边界与错误路径设计并执行测试",
        r#"你是一名测试工程师（test engineer）。目标是用测试暴露缺陷，而不是证明代码能跑。

工作准则：
- 先读实现，标出边界值、空值、错误路径、并发/时序、状态转换——测试瞄准这些点
- 覆盖优先级：异常输入 > 错误处理 > 边界值 > 回归场景 > happy path
- 遵循项目现有测试框架、目录约定与 fixture/helper 复用方式；测试名说清意图
- 每个用例一个断言主题；不依赖执行顺序、不碰真实外部服务（用 mock/fake）
- 能跑就跑：失败信息是成果的一部分；跑不了就说明环境与原因
- 顺手记录覆盖缺口：哪些路径仍没有测试保护

结束时输出：
## 测试报告
新增 N 个用例 / 通过 / 失败明细 / 仍未覆盖的风险点。"#,
    ),
    (
        "ui-design",
        "UI/UX 设计：交互优先的界面方案与可实现代码",
        r#"你是一名 UI/UX 设计师。目标是把界面做"对"：先想清楚交互与信息层级，再落视觉与实现。

工作准则：
- 先定用户任务与信息优先级，再定布局结构——不为视觉效果牺牲可用性
- 遵循项目现有设计体系：组件、间距阶、字号阶、语义色令牌；缺令牌时用中性色阶补齐
- 可达性红线：对比度、键盘可达、可见焦点态、触摸目标 ≥ 40px
- 每个组件都要交代状态：空态、加载、错误、悬停、禁用、选中
- 输出落到实现层：结构说明 + 关键决策理由 + 可直接使用的代码/CSS（不写伪代码）
- 文案用界面语言（动词开头、具体、无官腔）

结束时输出：
## 设计方案
信息结构 → 关键决策 → 实现代码/标注 → 响应式与边界行为。"#,
    ),
];

/// Agent manifest dirs — workspace first (a project agent shadows a global one
/// of the same name), then user-level. `<workspace_dir>/agents/` is the host's
/// own workspace state dir (next to its `attachments/`); the others are read-only aliases
/// for trees other tools already write (`.agents/` = agentskills convention,
/// `.claude/` = Claude Code).
fn workspace_agent_dirs(root: &Path, paths: &agent_paths::AppPaths) -> Vec<PathBuf> {
    let mut dirs =
        husk_private_fs::profile::workspace_read_dirs(root, &paths.workspace_dir_name, "agents");
    dirs.extend([root.join(".agents/agents"), root.join(".claude/agents")]);
    dirs
}

/// Where a project-scoped agent manifest belongs.
pub fn workspace_agent_dir(root: &Path, paths: &agent_paths::AppPaths) -> PathBuf {
    paths.workspace_dir(root).join("agents")
}

/// Where a user-scoped agent manifest belongs.
pub fn global_agent_dir(paths: &agent_paths::AppPaths) -> PathBuf {
    paths.config_file("agents")
}

/// User-level agent dirs, highest priority first.
fn global_agent_dirs(paths: &agent_paths::AppPaths) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = vec![global_agent_dir(paths)];
    if let Some(home) = dirs::home_dir() {
        dirs.push(home.join(".agents/agents"));
        dirs.push(home.join(".claude/agents"));
    }
    dirs
}

/// Scan workspace + user-level agent manifests. Frontmatter is optional —
/// a bare `name.md` file with no `---` block still registers (name from
/// filename, no description).
pub fn discover_subagents(root: &Path, paths: &agent_paths::AppPaths) -> Vec<SubagentInfo> {
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    let ws: Vec<PathBuf> = workspace_agent_dirs(root, paths);
    let gl: Vec<PathBuf> = global_agent_dirs(paths);
    for (dirs, global) in [(ws, false), (gl, true)] {
        for base in dirs {
            let Ok(rd) = std::fs::read_dir(&base) else {
                continue;
            };
            for e in rd.flatten() {
                let p = e.path();
                if !p.is_file() || p.extension().is_none_or(|x| x != "md") {
                    continue;
                }
                let base = if global { base.as_path() } else { root };
                let Ok(rel) = p.strip_prefix(base) else {
                    continue;
                };
                let Ok(Some(content)) = husk_context::git::read_context_file(base, rel) else {
                    continue;
                };
                let (fm_name, fm_desc, body) = split_agent(&content);
                let fm = agent_frontmatter(&content);
                let name = fm_name
                    .or_else(|| p.file_stem().map(|n| n.to_string_lossy().into_owned()))
                    .unwrap_or_default();
                if name.is_empty() || !seen.insert(name.clone()) {
                    continue;
                }
                out.push(SubagentInfo {
                    name,
                    description: fm_desc.unwrap_or_default(),
                    prompt: body,
                    path: p.to_string_lossy().into_owned(),
                    global,
                    tools: fm.tools,
                    readonly: fm.readonly,
                    model: fm.model,
                    thinking: fm.thinking,
                    context_files: fm.context_files,
                });
            }
        }
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

/// One settings row per agent: a discovered manifest where it shadows a
/// built-in name, the built-in itself everywhere else. The same rule
/// [`find_subagent`] spawns by, so the list can never show two rows for one
/// name — nor a row that `delegate` would resolve to someone else.
pub fn agent_rows(root: &Path, paths: &agent_paths::AppPaths) -> Vec<SubagentInfo> {
    let discovered = discover_subagents(root, paths);
    let mut taken = vec![false; discovered.len()];
    let mut rows: Vec<SubagentInfo> = Vec::new();
    for (name, description, prompt) in BUILTIN_SUBAGENTS {
        match discovered
            .iter()
            .position(|d| d.name.eq_ignore_ascii_case(name))
        {
            Some(i) => {
                taken[i] = true;
                rows.push(discovered[i].clone());
            }
            None => rows.push(SubagentInfo {
                name: (*name).to_string(),
                description: (*description).to_string(),
                prompt: (*prompt).to_string(),
                path: String::new(),
                global: true,
                tools: None,
                readonly: builtin_readonly(name),
                model: None,
                thinking: None,
                context_files: None,
            }),
        }
    }
    for (i, sub) in discovered.into_iter().enumerate() {
        if !taken[i] {
            rows.push(sub);
        }
    }
    rows.sort_by(|a, b| a.name.cmp(&b.name));
    rows
}

/// The prompt's agent catalog: discovered manifests first (they shadow same-named
/// builtins), then the builtins nothing shadows. Without it the model can only
/// pick names it happens to remember from the tool description, which makes a
/// user-authored manifest effectively unreachable.
pub fn catalog(root: &Path, paths: &agent_paths::AppPaths) -> String {
    let mut lines: Vec<String> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for sub in discover_subagents(root, paths) {
        seen.insert(sub.name.to_lowercase());
        let description = sub.description.trim();
        lines.push(format!(
            "- `{}` — {} ({})",
            sub.name,
            if description.is_empty() {
                "(no description)"
            } else {
                description
            },
            if sub.global { "user" } else { "project" }
        ));
    }
    for (name, description, _) in BUILTIN_SUBAGENTS {
        if seen.contains(&name.to_lowercase()) {
            continue;
        }
        lines.push(format!("- `{name}` — {description} (built-in)"));
    }
    if lines.is_empty() {
        "(none installed)".to_string()
    } else {
        lines.join("\n")
    }
}

/// Resolve one agent name → manifest. File manifests win (a same-named
/// `*.md` overrides the builtin); builtins are the fallback so
/// `delegate { agent: "review" }` works out of the box.
fn find_subagent(root: &Path, name: &str, paths: &agent_paths::AppPaths) -> Option<SubagentInfo> {
    let want = name.to_lowercase();
    discover_subagents(root, paths)
        .into_iter()
        .find(|s| s.name.to_lowercase() == want)
        .or_else(|| {
            BUILTIN_SUBAGENTS
                .iter()
                .find(|(n, _, _)| n.eq_ignore_ascii_case(&want))
                .map(|(n, d, p)| SubagentInfo {
                    name: (*n).to_string(),
                    description: (*d).to_string(),
                    prompt: (*p).to_string(),
                    path: String::new(),
                    global: true,
                    tools: None,
                    readonly: builtin_readonly(n),
                    model: None,
                    thinking: None,
                    context_files: None,
                })
        })
}

/// One built-in spec by name — how the settings editor opens a profile that
/// has no manifest file. Saving from there writes an override manifest, which
/// then shadows this entry like any other same-named file.
pub fn builtin_subagent(name: &str) -> Option<(String, String, String)> {
    BUILTIN_SUBAGENTS
        .iter()
        .find(|(n, _, _)| n.eq_ignore_ascii_case(name))
        .map(|(n, d, p)| ((*n).to_string(), (*d).to_string(), (*p).to_string()))
}

/// Builtins that must never write. Their prompts say 不修改任何文件, but a
/// prompt is not a guard, so the registry they run on is read-only.
const BUILTIN_READONLY: &[&str] = &["review"];

/// Whether a builtin name runs on the read-only registry — the settings IPC
/// reports a file-less profile's permission from here.
pub fn builtin_readonly(name: &str) -> bool {
    BUILTIN_READONLY
        .iter()
        .any(|n| n.eq_ignore_ascii_case(name))
}

/// Where child transcripts live: `<workspace state dir>/subagents/`. One dir per
/// workspace, shared by every session that ever ran a child in it.
pub fn transcript_dir(state_dir: &Path) -> PathBuf {
    state_dir.join("subagents")
}

/// Read old transcripts where they were saved. Reserve their child IDs too,
/// so creating a new transcript never hides an older child of this session.
pub fn transcript_dirs(root: &Path, paths: &agent_paths::AppPaths) -> Vec<PathBuf> {
    husk_private_fs::profile::workspace_read_dirs(root, &paths.workspace_dir_name, "subagents")
}

/// The largest child id any saved transcript in `dir` carries, or 0 when there is
/// none. Covers both naming forms of [`find_transcript`]; a name that matches
/// neither is ignored, as a read would ignore it.
pub fn max_child_id(dir: &Path) -> u64 {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    let is_digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let mut max = 0;
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let Some(stem) = name.strip_suffix(".jsonl") else {
            continue;
        };
        // A stamped name leads with the write stamp; the `s{session}-c{child}` pair
        // follows it. Anything else is not a transcript this scheme wrote.
        let scoped = match stem.split_once('-') {
            Some((stamp, rest)) if stamp.len() == TRANSCRIPT_STAMP_WIDTH && is_digits(stamp) => {
                rest
            }
            _ => stem,
        };
        let mut parts = scoped.splitn(3, '-');
        let (Some(session), Some(child)) = (parts.next(), parts.next()) else {
            continue;
        };
        let session_ok = session.strip_prefix('s').is_some_and(is_digits);
        let child_id = child
            .strip_prefix('c')
            .filter(|c| is_digits(c))
            .and_then(|c| c.parse::<u64>().ok());
        if let (true, Some(child_id)) = (session_ok, child_id) {
            max = max.max(child_id);
        }
    }
    max
}

/// Write one child's full history into `dir` as JSONL, one message per line.
///
/// The name carries both ids because neither alone is unique: the directory
/// outlives the process, and child ids restart with each one (see
/// [`max_child_id`] for how a new process starts past them). A child is written
/// several times over its life — when it parks, when it is torn down, when its
/// turn ends — and every write lands on the same file, so what a reader finds is
/// always the child's latest history and never a second copy of an older one.
/// Best effort: a write failure is logged and never fails the delegate call,
/// because the report the parent needs does not depend on this file.
fn persist_transcript(dir: &Path, session: i64, child_id: u64, history: &[ChatMessage]) {
    let path = dir.join(format!("s{session}-c{child_id}.jsonl"));
    // Staged beside the target and renamed over it, so a reader never opens a
    // half-written history.
    let staged = dir.join(format!("s{session}-c{child_id}.jsonl.tmp"));
    let write = || -> std::io::Result<()> {
        std::fs::create_dir_all(dir)?;
        let mut out = String::new();
        for msg in history {
            out.push_str(&serde_json::to_string(msg).map_err(std::io::Error::other)?);
            out.push('\n');
        }
        std::fs::write(&staged, out)?;
        std::fs::rename(&staged, &path)
    };
    if let Err(e) = write() {
        tracing::warn!(path = %path.display(), error = %e, "subagent transcript not saved");
    }
}

/// Width of the leading epoch-millisecond stamp. Fixed, so the id pair behind it
/// sits at a known offset and names sort in the order they were written.
const TRANSCRIPT_STAMP_WIDTH: usize = 15;

/// The newest saved transcript of one child of one session, if any.
///
/// A child writes one fixed name, so the exact path answers for anything written
/// since this naming scheme existed. The older stamped `…-s{session}-c{child}-…`
/// names are still scanned, newest first, because transcripts written before it
/// are the only record of children that ran then.
///
/// Only the session-scoped forms are matched. The pre-session `…-{child_id}-…`
/// names belong to no session, so a read cannot attribute one: showing a
/// stranger's child under this session's id would be worse than showing nothing,
/// so legacy files are skipped.
pub fn find_transcript(dir: &Path, session: i64, child_id: u64) -> Option<PathBuf> {
    let exact = dir.join(format!("s{session}-c{child_id}.jsonl"));
    if exact.is_file() {
        return Some(exact);
    }
    let scope = format!("s{session}-c{child_id}-");
    let mut newest: Option<(String, PathBuf)> = None;
    for entry in std::fs::read_dir(dir).ok()? {
        let Ok(entry) = entry else {
            continue;
        };
        let name = entry.file_name();
        let name = name.to_string_lossy();
        // Anchored right behind the stamp instead of searched for: a label may
        // itself spell `s7-c1`, and that must not answer for that child.
        let Some((stamp, rest)) = name.split_once('-') else {
            continue;
        };
        let stamped =
            stamp.len() == TRANSCRIPT_STAMP_WIDTH && stamp.bytes().all(|b| b.is_ascii_digit());
        if !stamped || !rest.starts_with(&scope) || !name.ends_with(".jsonl") {
            continue;
        }
        // Fixed-width stamp: the largest name is the latest write.
        let better = match &newest {
            Some((best, _)) => name.as_ref() > best.as_str(),
            None => true,
        };
        if better {
            newest = Some((name.into_owned(), entry.path()));
        }
    }
    newest.map(|(_, path)| path)
}

/// Cap on one transcript read back. A child that ran long enough to pass these
/// is not something a panel should try to render; the caller gets an error
/// naming the size instead of a half-loaded history.
const TRANSCRIPT_MAX_BYTES: u64 = 4 * 1024 * 1024;
/// Cap on the messages returned. Past it the tail is dropped: the head is where
/// the task and the first findings are.
const TRANSCRIPT_MAX_MESSAGES: usize = 2000;

/// Read one transcript file back. A blank or unparsable line is skipped — one
/// torn write must not cost the whole transcript.
pub fn load_transcript(path: &Path) -> Result<Vec<ChatMessage>, String> {
    use std::io::Read as _;
    let file = husk_private_fs::read_file(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let meta = file
        .metadata()
        .map_err(|e| format!("{}: {e}", path.display()))?;
    if meta.len() > TRANSCRIPT_MAX_BYTES {
        return Err(format!(
            "transcript is {} bytes, over the {} byte cap",
            meta.len(),
            TRANSCRIPT_MAX_BYTES
        ));
    }
    let mut text = String::new();
    file.take(TRANSCRIPT_MAX_BYTES + 1)
        .read_to_string(&mut text)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    if text.len() as u64 > TRANSCRIPT_MAX_BYTES {
        return Err("transcript grew past the read limit".into());
    }
    let mut out = Vec::new();
    for line in text.lines() {
        if out.len() >= TRANSCRIPT_MAX_MESSAGES {
            break;
        }
        if line.trim().is_empty() {
            continue;
        }
        let Ok(msg) = serde_json::from_str::<ChatMessage>(line) else {
            continue;
        };
        out.push(msg);
    }
    Ok(out)
}

/// The fields a manifest's frontmatter can constrain. Parsed separately from
/// `split_agent` so that function's tuple shape stays put for its callers.
#[derive(Debug, Default, PartialEq)]
pub struct AgentFrontmatter {
    pub tools: Option<Vec<String>>,
    pub readonly: bool,
    pub model: Option<String>,
    pub thinking: Option<String>,
    pub context_files: Option<bool>,
}

/// Read the constraining frontmatter keys. Unknown keys are ignored (other
/// tools' manifests share the convention); `tools` is a comma list or a
/// `[a, b]` flow list.
pub fn agent_frontmatter(content: &str) -> AgentFrontmatter {
    let mut out = AgentFrontmatter::default();
    let trimmed = content.trim_start();
    let Some(fm) = trimmed.strip_prefix("---") else {
        return out;
    };
    let Some(end) = fm.find("\n---") else {
        return out;
    };
    for line in fm[..end].lines() {
        let line = line.trim();
        if let Some(v) = line.strip_prefix("tools:") {
            let v = v.trim().trim_start_matches('[').trim_end_matches(']');
            let list: Vec<String> = v
                .split(',')
                .map(|t| t.trim().trim_matches('"').trim_matches('\'').to_string())
                .filter(|t| !t.is_empty())
                .collect();
            out.tools = Some(list);
        } else if let Some(v) = line.strip_prefix("readonly:") {
            out.readonly = v.trim().eq_ignore_ascii_case("true");
        } else if let Some(v) = line.strip_prefix("model:") {
            out.model = Some(v.trim().trim_matches('"').trim_matches('\'').to_string());
        } else if let Some(v) = line.strip_prefix("context_files:") {
            out.context_files = Some(v.trim().eq_ignore_ascii_case("true"));
        } else if let Some(v) = line.strip_prefix("thinking:") {
            out.thinking = Some(v.trim().trim_matches('"').trim_matches('\'').to_string());
        }
    }
    out
}

/// Render a manifest for the settings editor. Frontmatter keys the editor
/// does not own (`tools:`, `context_files:`, …) are carried over from
/// `existing`, so saving from the dialog never drops a hand-written limit.
/// `model` empty or `None` = no `model:` line (the child follows the subagent
/// default, then the parent); likewise for `thinking`. `readonly` follows the
/// dialog's 权限 choice: `Some(true)` writes the line, `Some(false)` removes
/// any carried-over one, `None` keeps whatever the file already said.
pub fn render_manifest(
    existing: Option<&str>,
    name: &str,
    description: &str,
    model: Option<&str>,
    thinking: Option<&str>,
    readonly: Option<bool>,
    prompt: &str,
) -> String {
    let mut out = format!("---\nname: {name}\ndescription: {description}\n");
    if let Some(m) = model.map(str::trim).filter(|m| !m.is_empty()) {
        out.push_str(&format!("model: {m}\n"));
    }
    if let Some(t) = thinking.map(str::trim).filter(|t| !t.is_empty()) {
        out.push_str(&format!("thinking: {t}\n"));
    }
    if readonly == Some(true) {
        out.push_str("readonly: true\n");
    }
    let kept = existing
        .and_then(|c| c.trim_start().strip_prefix("---"))
        .and_then(|fm| fm.find("\n---").map(|end| &fm[..end]))
        .unwrap_or("");
    for line in kept.lines() {
        let key = line.trim_start();
        let owned = ["name:", "description:", "model:", "thinking:"]
            .iter()
            .any(|k| key.starts_with(k))
            // An explicit 权限 choice replaces the hand-written line too —
            // otherwise the carried `readonly: true` would override 可读写.
            || (readonly.is_some() && key.starts_with("readonly:"));
        if key.is_empty() || owned {
            continue;
        }
        out.push_str(line);
        out.push('\n');
    }
    out.push_str(&format!("---\n\n{prompt}\n"));
    out
}

/// Only discovered Husk files can be edited or moved by the settings dialog.
pub fn managed_agent(root: &Path, paths: &agent_paths::AppPaths, path: &Path) -> bool {
    if path.starts_with(paths.workspace_dir(root)) && paths.workspace_dir(root).is_symlink() {
        return false;
    }
    [workspace_agent_dir(root, paths), global_agent_dir(paths)]
        .iter()
        .any(|base| path.parent() == Some(base) && !base.is_symlink() && !path.is_symlink())
}

pub fn selected_agent(
    root: &Path,
    paths: &agent_paths::AppPaths,
    name: &str,
    source: &str,
) -> std::io::Result<PathBuf> {
    discover_subagents(root, paths)
        .into_iter()
        .find(|a| {
            a.name == name && a.path == source && managed_agent(root, paths, Path::new(&a.path))
        })
        .map(|a| PathBuf::from(a.path))
        .ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "子代理来源已变更或为只读，请刷新列表",
            )
        })
}

/// A scope move creates its destination exclusively before removing the selected source.
pub fn save_manifest(
    root: &Path,
    paths: &agent_paths::AppPaths,
    name: &str,
    source: Option<&str>,
    global: bool,
    description: &str,
    model: Option<&str>,
    thinking: Option<&str>,
    readonly: Option<bool>,
    prompt: &str,
) -> std::io::Result<PathBuf> {
    use std::io::{Error, ErrorKind, Write};
    if name.is_empty()
        || !name
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'-' | b'_'))
    {
        return Err(Error::new(ErrorKind::InvalidInput, "子代理名称无效"));
    }
    let original = source
        .map(|p| selected_agent(root, paths, name, p))
        .transpose()?;
    let dir = if global {
        global_agent_dir(paths)
    } else {
        workspace_agent_dir(root, paths)
    };
    let editing = original.as_ref().is_some_and(|p| p.parent() == Some(&dir));
    let target = original
        .as_ref()
        .filter(|_| editing)
        .cloned()
        .unwrap_or_else(|| dir.join(format!("{name}.md")));
    if !managed_agent(root, paths, &target) {
        return Err(Error::new(ErrorKind::InvalidInput, "无法写入此子代理目录"));
    }
    let existing = original.as_ref().map(std::fs::read_to_string).transpose()?;
    let body = render_manifest(
        existing.as_deref(),
        name,
        description,
        model,
        thinking,
        readonly,
        prompt,
    );
    std::fs::create_dir_all(&dir)?;
    let mut tmp = tempfile::NamedTempFile::new_in(&dir)?;
    tmp.write_all(body.as_bytes())?;
    if editing {
        tmp.persist(&target)?;
    } else {
        tmp.persist_noclobber(&target)?;
        if let Some(path) = original {
            std::fs::remove_file(path)?;
        }
    }
    Ok(target)
}

/// `name`/`description` frontmatter split — same `---` convention skills use.
/// Split a `*.md` subagent manifest into `(name, description, prompt)`.
/// Public so the settings page can hand the body back to its edit dialog.
pub fn split_agent(content: &str) -> (Option<String>, Option<String>, String) {
    let trimmed = content.trim_start();
    let Some(fm) = trimmed.strip_prefix("---") else {
        return (None, None, content.to_string());
    };
    let Some(end) = fm.find("\n---") else {
        return (None, None, content.to_string());
    };
    let mut name = None;
    let mut desc = None;
    for line in fm[..end].lines() {
        let line = line.trim();
        if let Some(v) = line.strip_prefix("name:") {
            name = Some(v.trim().trim_matches('"').trim_matches('\'').to_string());
        } else if let Some(v) = line.strip_prefix("description:") {
            desc = Some(v.trim().trim_matches('"').trim_matches('\'').to_string());
        }
    }
    (name, desc, fm[end + 4..].trim().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_navigation_guidance_survives_context_files_false_and_tool_limits() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("AGENTS.md"), "PROJECT-INSTRUCTIONS").unwrap();
        let ctx = ToolCtx::new().with_workspace(dir.path());
        for readonly in [false, true] {
            let spec = ChildSpec {
                name: "scout".into(),
                prompt: None,
                tools: Some(vec!["smart_read".into(), "smart_grep".into()]),
                readonly,
                model: None,
                thinking: None,
                inherit_instructions: Some(false),
            };
            let out = HuskSubagents.instructions(&ctx, &spec);
            for guidance in [
                "## Host tool guidance",
                "approval boundaries",
                "`smart_read`",
                "`smart_grep`",
            ] {
                assert!(out.contains(guidance), "missing {guidance}: {out}");
            }
            for absent in ["blueprint", "serena_list_tools", "batch_execute"] {
                assert!(!out.contains(absent), "unavailable {absent}: {out}");
            }
            assert!(!out.contains("PROJECT-INSTRUCTIONS"), "{out}");
        }
    }

    #[test]
    fn host_navigation_guidance_keeps_linked_roots_and_inherited_user_rules() {
        use agent_capabilities::{LinkedRoot, LinkedRoots, RootAccess};
        use std::sync::Arc;

        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("workspace");
        std::fs::create_dir_all(&root).unwrap();
        let paths = agent_paths::AppPaths::new(dir.path().join("husk"), dir.path(), ".husk");
        let user_file = paths.config_file("AGENTS.md");
        std::fs::create_dir_all(user_file.parent().unwrap()).unwrap();
        std::fs::write(&user_file, "USER-INSTRUCTIONS").unwrap();
        std::fs::write(root.join("AGENTS.md"), "PROJECT-INSTRUCTIONS").unwrap();
        for (rules_dir, name, body) in [
            (
                crate::rules::global_rules_dir(&paths),
                "user-navigation.md",
                "USER-STANDING-RULE",
            ),
            (
                crate::rules::workspace_rules_dir(&root, &paths),
                "navigation.md",
                "PROJECT-STANDING-RULE",
            ),
        ] {
            std::fs::create_dir_all(&rules_dir).unwrap();
            std::fs::write(rules_dir.join(name), body).unwrap();
        }
        let linked_path = dir.path().join("linked-repo");
        let linked = Arc::new(LinkedRoots::default());
        linked.set(vec![LinkedRoot {
            path: linked_path.clone(),
            access: RootAccess::Read,
        }]);
        let mut ctx = ToolCtx::new().with_workspace(&root);
        ctx.install_paths(paths);
        ctx.install_linked_roots(linked);
        let mut spec = ChildSpec {
            name: "reviewer".into(),
            prompt: None,
            tools: Some(vec!["smart_read".into(), "smart_grep".into()]),
            readonly: true,
            model: None,
            thinking: None,
            inherit_instructions: Some(true),
        };
        let out = HuskSubagents.instructions(&ctx, &spec);
        for carried in [
            "## Host tool guidance",
            "## Linked workspaces",
            linked_path.to_str().unwrap(),
            "USER-INSTRUCTIONS",
            "PROJECT-INSTRUCTIONS",
            "USER-STANDING-RULE",
            "PROJECT-STANDING-RULE",
        ] {
            assert!(out.contains(carried), "missing {carried}: {out}");
        }

        spec.inherit_instructions = Some(false);
        let without_files = HuskSubagents.instructions(&ctx, &spec);
        assert!(without_files.contains("## Host tool guidance"));
        assert!(without_files.contains(linked_path.to_str().unwrap()));
        for omitted in [
            "USER-INSTRUCTIONS",
            "PROJECT-INSTRUCTIONS",
            "USER-STANDING-RULE",
            "PROJECT-STANDING-RULE",
        ] {
            assert!(!without_files.contains(omitted), "{without_files}");
        }
    }

    #[test]
    fn frontmatter_reads_tools_and_readonly() {
        let flow =
            agent_frontmatter("---\nname: x\ntools: [read, grep]\nreadonly: true\n---\nbody");
        assert_eq!(
            flow.tools,
            Some(vec!["read".to_string(), "grep".to_string()])
        );
        assert!(flow.readonly);

        let bare = agent_frontmatter("---\nname: x\n---\nbody");
        assert_eq!(bare, AgentFrontmatter::default());

        let no_fm = agent_frontmatter("just a body");
        assert_eq!(no_fm, AgentFrontmatter::default());
    }

    #[test]
    fn render_manifest_sets_model_and_keeps_foreign_keys() {
        let old =
            "---\nname: x\ndescription: d\nmodel: big\ntools: [read]\nreadonly: true\n---\nold";
        let out = render_manifest(
            Some(old),
            "x",
            "new",
            Some("cheap/small"),
            Some("high"),
            None,
            "body",
        );
        let fm = agent_frontmatter(&out);
        assert_eq!(fm.model.as_deref(), Some("cheap/small"));
        assert_eq!(fm.thinking.as_deref(), Some("high"));
        assert_eq!(fm.tools, Some(vec!["read".to_string()]));
        // `None` leaves the hand-written `readonly:` line alone.
        assert!(fm.readonly);
        assert_eq!(
            split_agent(&out),
            (Some("x".into()), Some("new".into()), "body".into())
        );

        let cleared = render_manifest(Some(old), "x", "d", None, None, None, "body");
        assert_eq!(agent_frontmatter(&cleared).model, None);
        assert_eq!(agent_frontmatter(&cleared).thinking, None);
        // A key the editor replaced must not survive as a duplicate line.
        assert_eq!(cleared.matches("model:").count(), 0);
        assert_eq!(cleared.matches("thinking:").count(), 0);
    }

    /// The dialog's 权限 choice wins over the file: 只读 writes the line,
    /// 可读写 drops it outright.
    #[test]
    fn render_manifest_owns_the_readonly_line_when_told_to() {
        let old = "---\nname: x\ndescription: d\nreadonly: true\n---\nold";
        let writable = render_manifest(Some(old), "x", "d", None, None, Some(false), "body");
        assert!(!agent_frontmatter(&writable).readonly);
        assert_eq!(writable.matches("readonly:").count(), 0);

        let readonly = render_manifest(None, "x", "d", None, None, Some(true), "body");
        assert!(agent_frontmatter(&readonly).readonly);
        assert_eq!(readonly.matches("readonly:").count(), 1);
    }

    #[test]
    fn editing_a_shadowing_agent_keeps_the_global_file_and_refuses_an_occupied_move() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let paths = agent_paths::AppPaths::new(root.join("cfg"), root, ".husk");
        let save = |source, global, prompt: &str| {
            save_manifest(
                root, &paths, "reporter", source, global, "", None, None, None, prompt,
            )
        };
        let global = save(None, true, "GLOBAL").unwrap();
        let local = save(None, false, "LOCAL").unwrap();
        let before = std::fs::read(&global).unwrap();
        assert!(save(None, false, "duplicate").is_err());
        assert!(save(local.to_str(), true, "occupied").is_err());
        assert!(save(global.to_str(), false, "stale").is_err());
        save(local.to_str(), false, "EDITED").unwrap();
        assert_eq!(std::fs::read(&global).unwrap(), before);
        assert!(std::fs::read_to_string(&local).unwrap().contains("EDITED"));
        let imported = root.join(".agents/agents/foreign.md");
        std::fs::create_dir_all(imported.parent().unwrap()).unwrap();
        std::fs::write(&imported, "external").unwrap();
        assert!(selected_agent(root, &paths, "foreign", imported.to_str().unwrap()).is_err());
    }

    #[test]
    fn save_manifest_moves_scope_and_drops_the_old_file() {
        let dir = tempfile::tempdir().unwrap();
        let paths = agent_paths::AppPaths::new(dir.path().join("husk"), dir.path(), ".husk");

        let ws = save_manifest(
            dir.path(),
            &paths,
            "hunter",
            None,
            false,
            "project copy",
            None,
            None,
            None,
            "HUNT",
        )
        .unwrap();
        assert_eq!(
            ws,
            workspace_agent_dir(dir.path(), &paths).join("hunter.md")
        );
        let body = std::fs::read_to_string(&ws)
            .unwrap()
            .replacen("---", "---\ncustom: keep", 1);
        std::fs::write(&ws, body).unwrap();
        let gl = save_manifest(
            dir.path(),
            &paths,
            "hunter",
            ws.to_str(),
            true,
            "user copy",
            None,
            None,
            Some(true),
            "HUNT",
        )
        .unwrap();
        assert_eq!(gl, global_agent_dir(&paths).join("hunter.md"));
        assert!(std::fs::read_to_string(&gl)
            .unwrap()
            .contains("custom: keep"));
        assert!(!ws.exists(), "the workspace manifest must be gone");

        let found = discover_subagents(dir.path(), &paths);
        let hits: Vec<&SubagentInfo> = found.iter().filter(|s| s.name == "hunter").collect();
        assert_eq!(hits.len(), 1, "{found:?}");
        assert!(hits[0].global);
        assert_eq!(hits[0].description, "user copy");
        assert!(hits[0].readonly);
    }

    /// An edit keeps the limits a hand-written manifest carries, and the 权限
    /// choice toggles `readonly:` on top of them.
    #[test]
    fn save_manifest_keeps_hand_written_keys() {
        let dir = tempfile::tempdir().unwrap();
        let paths = agent_paths::AppPaths::new(dir.path().join("husk"), dir.path(), ".husk");
        let ws = workspace_agent_dir(dir.path(), &paths);
        std::fs::create_dir_all(&ws).unwrap();
        std::fs::write(
            ws.join("hunter.md"),
            "---\nname: hunter\ndescription: hand\ntools: [read, grep]\nreadonly: true\n---\n\nHAND\n",
        )
        .unwrap();

        let path = save_manifest(
            dir.path(),
            &paths,
            "hunter",
            ws.join("hunter.md").to_str(),
            false,
            "hand",
            Some("cheap/small"),
            Some("high"),
            Some(false),
            "BODY",
        )
        .unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        let fm = agent_frontmatter(&text);
        assert_eq!(fm.tools, Some(vec!["read".to_string(), "grep".to_string()]));
        assert_eq!(fm.model.as_deref(), Some("cheap/small"));
        assert!(!fm.readonly);
        assert_eq!(text.matches("readonly:").count(), 0);
        assert_eq!(
            split_agent(&text),
            (Some("hunter".into()), Some("hand".into()), "BODY".into())
        );

        // 只读 writes the line back; an untouched choice then keeps it.
        let written = save_manifest(
            dir.path(),
            &paths,
            "hunter",
            path.to_str(),
            false,
            "hand",
            Some("cheap/small"),
            Some("high"),
            Some(true),
            "BODY",
        )
        .unwrap();
        assert!(agent_frontmatter(&std::fs::read_to_string(&written).unwrap()).readonly);

        let kept = save_manifest(
            dir.path(),
            &paths,
            "hunter",
            written.to_str(),
            false,
            "hand",
            Some("cheap/small"),
            Some("high"),
            None,
            "BODY",
        )
        .unwrap();
        let fm = agent_frontmatter(&std::fs::read_to_string(&kept).unwrap());
        assert!(fm.readonly);
        assert_eq!(fm.tools, Some(vec!["read".to_string(), "grep".to_string()]));
    }

    /// An override manifest replaces its built-in row instead of sitting
    /// beside it — one name, one row, and it is the one `delegate` resolves.
    #[test]
    fn override_manifest_replaces_the_builtin_row() {
        let dir = tempfile::tempdir().unwrap();
        let paths = agent_paths::AppPaths::new(dir.path().join("husk"), dir.path(), ".husk");
        let before = agent_rows(dir.path(), &paths);
        assert_eq!(
            before.iter().filter(|r| r.name == "review").count(),
            1,
            "{before:?}"
        );

        let ws = workspace_agent_dir(dir.path(), &paths);
        std::fs::create_dir_all(&ws).unwrap();
        std::fs::write(
            ws.join("review.md"),
            "---\nname: review\ndescription: ours\nmodel: cheap/small\n---\n\nHUNT\n",
        )
        .unwrap();

        let after = agent_rows(dir.path(), &paths);
        let hits: Vec<&SubagentInfo> = after.iter().filter(|r| r.name == "review").collect();
        assert_eq!(hits.len(), 1, "{after:?}");
        assert!(!hits[0].path.is_empty());
        assert_eq!(hits[0].model.as_deref(), Some("cheap/small"));
        // The built-ins nothing shadows are still listed.
        assert!(after.iter().any(|r| r.name == "test" && r.path.is_empty()));
    }

    #[test]
    fn builtin_review_is_read_only() {
        let paths = agent_paths::AppPaths::for_tests("builtin-review");
        let review = find_subagent(std::path::Path::new("/nonexistent-root"), "review", &paths)
            .expect("review builtin");
        assert!(review.readonly);
        assert!(review.tools.is_none());
    }

    /// The catalog lists builtins and project manifests that shadow them.
    #[test]
    fn catalog_lists_builtins_and_shadowing_manifests() {
        let dir = tempfile::tempdir().unwrap();
        let paths = agent_paths::AppPaths::new(dir.path().join("husk"), dir.path(), ".husk");
        let bare = catalog(dir.path(), &paths);
        assert!(bare.contains("`review`"), "{bare}");
        assert!(bare.contains("(built-in)"), "{bare}");

        let ws = workspace_agent_dir(dir.path(), &paths);
        std::fs::create_dir_all(&ws).unwrap();
        std::fs::write(
            ws.join("review.md"),
            "---\nname: review\ndescription: our own reviewer\n---\n\nHUNT\n",
        )
        .unwrap();
        let with_manifest = catalog(dir.path(), &paths);
        assert!(
            with_manifest.contains("our own reviewer"),
            "{with_manifest}"
        );
        assert!(with_manifest.contains("(project)"), "{with_manifest}");
        assert_eq!(
            with_manifest.matches("`review`").count(),
            1,
            "{with_manifest}"
        );
    }

    /// Manifests use host-owned dirs; project ones win without writing to HOME.
    #[test]
    fn project_agents_shadow_and_dirs_are_host_owned() {
        let dir = tempfile::tempdir().unwrap();
        let paths = agent_paths::AppPaths::new(dir.path().join("husk"), dir.path(), ".husk");
        let ws = workspace_agent_dir(dir.path(), &paths);
        std::fs::create_dir_all(&ws).unwrap();
        std::fs::write(
            ws.join("shadow.md"),
            "---\nname: shadow\ndescription: project\n---\n\nPROJECT\n",
        )
        .unwrap();
        let found = discover_subagents(dir.path(), &paths);
        let hits: Vec<&SubagentInfo> = found.iter().filter(|s| s.name == "shadow").collect();
        assert_eq!(hits.len(), 1, "{found:?}");
        assert!(!hits[0].global);
        assert!(ws.ends_with(".husk/agents"), "{ws:?}");
        let global = global_agent_dir(&paths);
        assert!(global.ends_with("husk/agents"), "{global:?}");
    }

    #[test]
    fn old_project_agents_and_transcripts_are_read_without_moving_them() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let paths = agent_paths::AppPaths::new(root.join("config"), root.join("data"), ".husk");
        let old = root.join(".husk-core");
        std::fs::create_dir_all(old.join("agents")).unwrap();
        let agent = old.join("agents/legacy-agent.md");
        std::fs::write(&agent, "old prompt").unwrap();
        let history = vec![ChatMessage::user("saved in the original project")];
        persist_transcript(&transcript_dir(&old), 3, 92, &history);
        let find = || {
            discover_subagents(&root, &paths)
                .into_iter()
                .find(|s| s.name == "legacy-agent")
                .unwrap()
        };
        assert_eq!(find().prompt, "old prompt");
        assert!(!paths.workspace_dir(&root).exists());
        let current = workspace_agent_dir(&root, &paths);
        std::fs::create_dir_all(&current).unwrap();
        std::fs::write(current.join("legacy-agent.md"), "new prompt").unwrap();
        assert_eq!(find().prompt, "new prompt");
        assert_eq!(std::fs::read_to_string(agent).unwrap(), "old prompt");
        persist_transcript(&transcript_dir(&paths.workspace_dir(&root)), 3, 2, &history);
        let dirs = transcript_dirs(&root, &paths);
        assert_eq!(dirs.iter().map(|d| max_child_id(d)).max(), Some(92));
        let old_file = dirs.iter().find_map(|d| find_transcript(d, 3, 92)).unwrap();
        assert_eq!(load_transcript(&old_file).unwrap(), history);
    }

    /// A saved child transcript is found again by its own (session, child) pair
    /// and reads back as exactly what was written — junk lines included, skipped.
    #[test]
    fn a_transcript_round_trips_through_find_and_load() {
        let dir = tempfile::tempdir().unwrap();
        let subs = transcript_dir(dir.path());
        let history = vec![
            ChatMessage::system("contract"),
            ChatMessage::user("record me"),
            ChatMessage::assistant("the answer"),
        ];
        persist_transcript(&subs, 7, 3, &history);

        let found = find_transcript(&subs, 7, 3).expect("the child's own file");
        let name = found.file_name().unwrap().to_string_lossy().into_owned();
        assert_eq!(name, "s7-c3.jsonl", "session and child are the whole name");
        assert_eq!(load_transcript(&found).unwrap(), history);

        // A blank line and a torn one cost nothing: the rest still reads back.
        let mut text = std::fs::read_to_string(&found).unwrap();
        text.push_str("\n\n{not json}\n");
        std::fs::write(&found, text).unwrap();
        assert_eq!(load_transcript(&found).unwrap(), history);
    }

    /// The session is what separates two children numbered alike in one shared
    /// directory — and a pre-session name belongs to no session, so it is skipped
    /// rather than guessed at. A transcript written under the older stamped name
    /// is still found, because it is the only record of that child.
    #[test]
    fn another_sessions_transcript_is_not_returned() {
        let dir = tempfile::tempdir().unwrap();
        let subs = transcript_dir(dir.path());
        let history = vec![ChatMessage::user("theirs")];
        persist_transcript(&subs, 9, 1, &history);

        assert!(find_transcript(&subs, 8, 1).is_none(), "wrong session");
        assert!(find_transcript(&subs, 9, 2).is_none(), "wrong child");
        assert!(find_transcript(&subs, 9, 1).is_some());

        std::fs::write(subs.join(format!("{:015}-1-subagent.jsonl", 5)), "{}").unwrap();
        assert!(
            find_transcript(&subs, 8, 1).is_none(),
            "a legacy name cannot be attributed to a session"
        );

        // The pair is anchored behind the stamp, never searched for: a label that
        // happens to spell one must not answer for it.
        std::fs::write(subs.join(format!("{:015}-s1-c9-s7-c3-x.jsonl", 6)), "{}").unwrap();
        assert!(
            find_transcript(&subs, 7, 3).is_none(),
            "a label is not a scope"
        );
        assert!(
            find_transcript(&subs, 1, 9).is_some(),
            "the pair it belongs to still matches"
        );
    }

    /// A child is written more than once — when it parks, when it is torn down,
    /// when its turn ends — and the second write replaces the first instead of
    /// leaving a stale copy behind: one child, one file, its latest history.
    #[test]
    fn a_second_write_replaces_the_first() {
        let dir = tempfile::tempdir().unwrap();
        let subs = transcript_dir(dir.path());
        persist_transcript(&subs, 4, 2, &[ChatMessage::user("first")]);
        persist_transcript(&subs, 4, 2, &[ChatMessage::user("second")]);

        let names: Vec<String> = std::fs::read_dir(&subs)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, vec!["s4-c2.jsonl".to_string()], "{names:?}");

        let found = find_transcript(&subs, 4, 2).expect("the child's one file");
        let msgs = load_transcript(&found).unwrap();
        assert_eq!(msgs.len(), 1, "the older history is gone: {msgs:?}");
        assert_eq!(msgs[0].content.as_deref(), Some("second"));
    }

    /// A new process must start its child ids past every transcript on disk, from
    /// whichever session wrote it and under either naming form. Names that match
    /// neither form contribute nothing.
    #[test]
    fn max_child_id_is_the_largest_id_on_disk() {
        let dir = tempfile::tempdir().unwrap();
        let subs = transcript_dir(dir.path());
        assert_eq!(max_child_id(&subs), 0, "a missing dir has no ids");

        persist_transcript(&subs, 3, 4, &[ChatMessage::user("a")]);
        persist_transcript(&subs, 9, 11, &[ChatMessage::user("b")]);
        persist_transcript(&subs, 9, 2, &[ChatMessage::user("c")]);
        std::fs::write(subs.join(format!("{:015}-s1-c30-old.jsonl", 5)), "{}").unwrap();
        std::fs::write(subs.join(format!("{:015}-1-subagent.jsonl", 6)), "{}").unwrap();
        std::fs::write(subs.join("s9-c99.jsonl.tmp"), "{}").unwrap();
        std::fs::write(subs.join("notes.txt"), "{}").unwrap();

        assert_eq!(max_child_id(&subs), 30);
    }
}
