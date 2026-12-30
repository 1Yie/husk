use super::*;
use crate::live_context::{confirmed_preference, project_script_results, RequestMemory};
use agent_capabilities::WorkspaceCtx;
use std::path::Path;
use xxhash_rust::xxh3::{xxh3_64, Xxh3};

#[derive(Default)]
struct Evidence {
    cursor: usize,
    objective: usize,
    files: BTreeMap<String, usize>,
    changes: Option<usize>,
    checks: Option<usize>,
    errors: Option<usize>,
    progress: Option<usize>,
}

#[derive(Default)]
pub(super) struct Views {
    evidence: Evidence,
    original: Vec<ChatMessage>,
    costs: Vec<usize>,
    sources: Vec<Option<Target>>,
    pub issuer: Option<Target>,
    pub prefixes: BTreeMap<Target, Prefix>,
    cache: HashMap<String, String>,
    pub hits: usize,
    pub misses: usize,
}

pub(super) struct Prefix {
    pub hash: u64,
    pub len: usize,
    pub tokens: u64,
    pub used: Instant,
}

pub(super) struct View {
    pub messages: Vec<ChatMessage>,
    pub input: u64,
    pub hit: u64,
    pub prefix: Prefix,
}

impl Views {
    pub fn sync_messages(&mut self, history: &[ChatMessage]) {
        let common = self
            .original
            .iter()
            .zip(history)
            .take_while(|(a, b)| a == b)
            .count();
        if common < self.original.len() {
            self.original.truncate(common);
            self.costs.truncate(common);
            self.sources.truncate(common);
            self.issuer = None;
            self.prefixes.clear();
            self.cache.clear();
            self.evidence = Evidence::default();
        }
        for m in &history[common..] {
            self.sources.push(if m.role == Role::Assistant {
                self.issuer.take()
            } else {
                None
            });
            self.original.push(m.clone());
            self.costs.push(estimate_tokens(std::slice::from_ref(m)));
        }
        self.issuer = None;
    }

    pub fn sync(&mut self, history: &[ChatMessage]) -> Result<(), String> {
        self.sync_messages(history);
        let ev = &mut self.evidence;
        let start = history
            .iter()
            .rposition(husk_store::counts_as_turn)
            .unwrap_or(0);
        if ev.cursor == 0 || ev.objective != start || ev.cursor > history.len() {
            *ev = Evidence {
                objective: start,
                cursor: start,
                ..Evidence::default()
            };
        }
        for (i, message) in history.iter().enumerate().skip(ev.cursor) {
            if message.notice == Some(husk_llm::types::NoticeKind::Host) {
                self.cache.clear();
            }
            let Some(id) = &message.tool_call_id else {
                continue;
            };
            let Some(call) = history[..i]
                .iter()
                .rev()
                .find_map(|m| m.tool_calls.as_ref()?.iter().find(|c| &c.id == id))
            else {
                return Err("工具结果缺少对应调用，无法安全切换角色".into());
            };
            let args: Value = serde_json::from_str(&call.arguments).unwrap_or_default();
            if let Some(path) = args.get("path").and_then(Value::as_str) {
                ev.files.insert(path.into(), i);
            }
            if message.is_error == Some(true) {
                ev.errors = Some(i);
            }
            match call.name.as_str() {
                "todo" => ev.progress = Some(i),
                "smart_read" | "smart_grep" | "list_dir" => {}
                name => {
                    self.cache.clear();
                    if matches!(name, "smart_test_runner" | "test" | "bash" | "shell") {
                        ev.checks = Some(i);
                    } else {
                        ev.changes = Some(i);
                    }
                }
            }
        }
        ev.cursor = history.len();
        Ok(())
    }

    pub fn project(
        &self,
        history: &[ChatMessage],
        role: Function,
        target: &Target,
        model: &ModelConfig,
        effort: &Option<String>,
        tools: &Option<Value>,
        live: Option<&str>,
        memory: &RequestMemory,
    ) -> Result<View, String> {
        debug_assert_eq!(history.len(), self.original.len());
        crate::live_context::require_supported_input(
            history,
            model.input.iter().any(|s| s.eq_ignore_ascii_case("image")),
        )?;
        let ev = &self.evidence;
        let runtime = live.map(|text| {
            let mut state = ChatMessage::system(text);
            state.ts = None;
            state
        });
        let window = model.context_window.unwrap_or(256_000) as usize;
        let budget = agent_kernel::compaction::message_budget(
            window,
            model
                .max_tokens
                .map(|limit| limit.min(u32::MAX as u64) as u32),
            tools.as_ref(),
        );
        let fixed = estimate_tokens(runtime.as_slice())
            + memory
                .rows
                .iter()
                .filter(|row| confirmed_preference(row))
                .map(|row| estimate_tokens(std::slice::from_ref(row)))
                .sum::<usize>();
        let mut left = budget
            .checked_sub(fixed)
            .ok_or("上下文不足以容纳工具与会话状态")?;
        let latest = history
            .iter()
            .rposition(|m| m.role == Role::Assistant)
            .unwrap_or(ev.objective)
            .max(ev.objective);
        let mut groups = Vec::new();
        let mut start = 0;
        while start < history.len() {
            let msg = &history[start];
            let mut end = start + 1;
            if let Some(calls) = &msg.tool_calls {
                let mut ids: Vec<_> = calls.iter().map(|c| c.id.as_str()).collect();
                while end < history.len() && !ids.is_empty() {
                    let row = &history[end];
                    if let Some(id) = &row.tool_call_id {
                        ids.retain(|c| *c != id);
                    } else if row.role != Role::System {
                        break;
                    }
                    end += 1;
                }
                if !ids.is_empty() {
                    return Err("仍有工具结果待返回".into());
                }
            } else if msg.role == Role::Tool {
                return Err("工具调用记录不完整".into());
            }
            let contains = |index: Option<usize>| index.is_some_and(|i| (start..end).contains(&i));
            let required = start >= latest
                || start == ev.objective
                || start == 0
                || (msg.role == Role::System
                    && (msg.notice.is_none()
                        || msg.notice == Some(husk_llm::types::NoticeKind::CompactedMemory)))
                || (msg.role == Role::User && start >= ev.objective)
                || ev.progress.is_some_and(|i| (start..end).contains(&i));
            let relevant = contains(ev.errors)
                || match role {
                    Function::Execution => contains(ev.changes) || contains(ev.checks),
                    Function::Reasoning | Function::Browse => {
                        ev.files.values().any(|i| (start..end).contains(i))
                    }
                    Function::Dispatch => contains(ev.checks),
                };
            groups.push((required, relevant, start, end));
            start = end;
        }
        groups.sort_unstable_by_key(|&(must, relevant, start, _)| {
            std::cmp::Reverse((must, relevant, start))
        });
        let mut selected = Vec::new();
        let mut image_count = 0;
        let mut observations = std::collections::HashSet::new();
        for (must, _, start, end) in groups {
            let rows = &history[start..end];
            // Only discard an older, identical pure read as a whole. Its original
            // call and result remain in the session for replay and checkpoints.
            let observation = match rows {
                [ask, result]
                    if result.is_error != Some(true)
                        && result.images.is_empty()
                        && ask.content.as_deref().unwrap_or_default().is_empty() =>
                {
                    ask.tool_calls.as_deref().and_then(|calls| match calls {
                        [call]
                            if matches!(
                                call.name.as_str(),
                                "smart_read" | "smart_grep" | "list_dir"
                            ) =>
                        {
                            Some((&call.name, &call.arguments, &result.content))
                        }
                        _ => None,
                    })
                }
                _ => None,
            };
            if !must && observation.is_some_and(|key| observations.contains(&key)) {
                continue;
            }
            let cost = (start..end)
                .map(|i| {
                    if let Some(row) = memory.searches.get(&i) {
                        estimate_tokens(std::slice::from_ref(row))
                    } else if history[i].images != self.original[i].images {
                        estimate_tokens(std::slice::from_ref(&history[i]))
                    } else {
                        self.costs[i]
                    }
                })
                .sum::<usize>();
            if let Some(count) = supported_images(model, rows, image_count).filter(|_| cost <= left)
            {
                image_count += count;
                selected.push((start, rows.to_vec()));
                left -= cost;
                if let Some(key) = observation {
                    observations.insert(key);
                }
            } else if must {
                return Err("当前模型无法容纳必要的原始证据或附件".into());
            }
        }
        // Optional facts may use remaining space, never displace required evidence.
        let mut recall = Vec::new();
        for row in &memory.rows {
            if !confirmed_preference(row) {
                let Some(remaining) = left.checked_sub(estimate_tokens(std::slice::from_ref(row)))
                else {
                    continue;
                };
                left = remaining;
            }
            recall.push(row.clone());
        }
        selected.sort_unstable_by_key(|(i, _)| *i);
        let mut messages = Vec::new();
        for (start, rows) in selected {
            for (i, mut row) in rows.into_iter().enumerate() {
                if let Some(result) = memory.searches.get(&(start + i)) {
                    row = result.clone();
                }
                if row.role == Role::Assistant && self.sources[start + i].as_ref() != Some(target) {
                    row.reasoning = None;
                    row.reasoning_model = None;
                    row.provider_state = None;
                }
                if runtime.is_some()
                    && start + i == 0
                    && row.role == Role::System
                    && row.notice.is_none()
                {
                    if let Some(text) = &mut row.content {
                        *text = crate::live_context::without_old_snapshots(text);
                    }
                }
                messages.push(row);
            }
        }
        let at = messages
            .iter()
            .take_while(|m| m.role == Role::System && m.notice.is_none())
            .count();
        if let Some(runtime) = runtime {
            messages.insert(at, runtime);
        }
        RequestMemory::insert_rows(&mut messages, recall);
        memory.add_observations(&mut messages, budget, tools.as_ref());
        project_script_results(&mut messages);
        let mut hash = Xxh3::new();
        hash.update(
            &serde_json::to_vec(&(target, tools, effort, model.max_tokens, window)).unwrap(),
        );
        let previous = self.prefixes.get(target);
        let mut hit = 0;
        for (i, row) in messages.iter().enumerate() {
            hash.update(&serde_json::to_vec(row).unwrap());
            if let Some(p) = previous.filter(|p| p.len == i + 1 && p.hash == hash.digest()) {
                if model
                    .prompt_cache
                    .as_ref()
                    .and_then(|pc| pc.active_lifetime(model.compat.as_ref()))
                    .is_some_and(|ttl| p.used.elapsed().as_secs_f64() < ttl as f64 * 0.85)
                {
                    hit = p.tokens.min(estimate_tokens(&messages[..=i]) as u64) * 8 / 10;
                }
            }
        }
        let prefix = Prefix {
            hash: hash.digest(),
            len: messages.len(),
            tokens: 0,
            used: Instant::now(),
        };
        check_request_size(model, &messages, tools)?;
        Ok(View {
            input: (estimate_tokens(&messages)
                + agent_kernel::compaction::tool_tokens(tools.as_ref())) as u64,
            messages,
            hit,
            prefix,
        })
    }

    pub fn cached(&mut self, key: &str) -> Option<String> {
        let value = self.cache.get(key).cloned();
        if value.is_some() {
            self.hits += 1;
        } else {
            self.misses += 1;
        }
        value
    }

    pub fn remember(&mut self, key: String, value: &str) {
        if value.len() > 128 * 1024 {
            return;
        }
        if self.cache.len() >= 64 {
            self.cache.clear();
        }
        self.cache.insert(key, value.into());
    }
}

pub(super) fn supported_images(
    model: &ModelConfig,
    rows: &[ChatMessage],
    used: usize,
) -> Option<usize> {
    let count = rows.iter().map(|m| m.images.len()).sum::<usize>();
    if count == 0 {
        return Some(0);
    }
    let limits = model.input_limits.as_ref().and_then(|l| l.images.as_ref());
    if !model.input.iter().any(|s| s.eq_ignore_ascii_case("image"))
        || limits.is_some_and(|l| {
            l.max_per_request.is_some_and(|n| used + count > n as usize)
                || l.max_per_message
                    .is_some_and(|n| rows.iter().any(|m| m.images.len() > n as usize))
        })
    {
        return None;
    }
    Some(count)
}

pub(super) fn check_request_size(
    model: &ModelConfig,
    rows: &[ChatMessage],
    tools: &Option<Value>,
) -> Result<(), String> {
    let Some(limit) = model
        .input_limits
        .as_ref()
        .and_then(|l| l.max_request_bytes)
    else {
        return Ok(());
    };
    let mut bytes = serde_json::to_vec(&(rows, tools))
        .map_err(|e| e.to_string())?
        .len() as u64;
    // History stores paths. Providers send the actual base64 payload.
    for image in rows.iter().flat_map(|row| &row.images) {
        let size = image
            .path
            .metadata()
            .map_err(|_| "无法确定图片附件大小")?
            .len();
        bytes = bytes.saturating_add(size.div_ceil(3).saturating_mul(4));
    }
    if bytes > limit {
        return Err("当前模型的请求大小限制不足".into());
    }
    Ok(())
}

// Only cache pure file observations. Re-resolve the live scope before each hit.
pub(super) fn read_key(ctx: &Arc<ToolCtx>, name: &str, args: &Value) -> Option<String> {
    if !matches!(name, "smart_read" | "smart_grep" | "list_dir") {
        return None;
    }
    let io = ctx.workspace_io().ok()?;
    if io.is_leased() {
        return None;
    }
    let path = io
        .resolve(
            Path::new(args.get("path").and_then(Value::as_str).unwrap_or(".")),
            false,
        )
        .ok()?;
    let mut hash = Xxh3::new();
    hash.update(ctx.root().ok()?.as_os_str().as_encoded_bytes());
    hash.update(path.as_os_str().as_encoded_bytes());
    let mut remaining = 2 * 1024 * 1024_u64;
    let mut file = |p: &Path| -> Option<u64> {
        let meta = io.metadata(p).ok()?;
        if !meta.is_file() {
            return None;
        }
        remaining = remaining.checked_sub(meta.len())?;
        let bytes = io.read(p).ok()?;
        if meta.len() != bytes.len() as u64 {
            return None;
        }
        Some(xxh3_64(&bytes))
    };
    if name == "smart_read" {
        hash.update(&file(&path)?.to_le_bytes());
    } else {
        let depth =
            (name == "list_dir").then(|| args["depth"].as_u64().unwrap_or(1).clamp(1, 4) as usize);
        let hidden = args["include_hidden"].as_bool().unwrap_or(false);
        let walk = ignore::WalkBuilder::new(&path)
            .hidden(!hidden)
            .git_ignore(true)
            .git_exclude(true)
            .require_git(false)
            .max_depth(depth)
            .sort_by_file_name(|a, b| a.cmp(b))
            .build();
        for (index, entry) in walk.enumerate() {
            if index >= 512
                || ctx
                    .cancel
                    .as_ref()
                    .is_some_and(|c| c.load(std::sync::atomic::Ordering::Relaxed))
            {
                return None;
            }
            let entry = entry.ok()?;
            let ty = entry.file_type()?;
            if ty.is_symlink() || entry.error().is_some() {
                return None;
            }
            let p = entry.path();
            if p != io.resolve(p, false).ok()? {
                return None;
            }
            let name_bytes = p.as_os_str().as_encoded_bytes();
            hash.update(&name_bytes.len().to_le_bytes());
            hash.update(name_bytes);
            hash.update(&[u8::from(ty.is_dir())]);
            if name == "smart_grep" && ty.is_file() {
                hash.update(&file(p)?.to_le_bytes());
            }
        }
    }
    Some(format!("{name}:{}:{args}", hash.digest()))
}
