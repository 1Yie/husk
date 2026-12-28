//! Adapters between Husk's plugin runtime and the generic kernel contracts.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

use agent_ipc::AgentState;
use agent_kernel::hooks::{AgentHook, HookAction, HookChain};
use agent_kernel::plugins::{PluginHandle, PluginRouter};
use agent_kernel::tools::ToolResult;
use async_trait::async_trait;
use husk_llm::types::ToolCall;

/// Managed grants are bound to a manifest's original path. Keep older project
/// sources discoverable unless the same installation exists in the new tree.
pub(crate) fn discover_manifests(root: &Path, paths: &agent_paths::AppPaths) -> Vec<PathBuf> {
    let mut found = agent_plugin::discover(root, paths);
    let current = paths.workspace_dir(root);
    for kind in ["mcp", "plugins"] {
        let dirs =
            husk_private_fs::profile::workspace_read_dirs(root, &paths.workspace_dir_name, kind);
        let mut seen = std::collections::HashSet::new();
        for dir in dirs.into_iter().filter(|d| !d.starts_with(&current)) {
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path().join("manifest.json");
                if path.is_file()
                    && seen.insert(entry.file_name())
                    && !current
                        .join(kind)
                        .join(entry.file_name())
                        .join("manifest.json")
                        .exists()
                {
                    found.push(path);
                }
            }
        }
    }
    found
}

/// HOME may itself be the workspace. Only direct children of the two
/// configured install trees are eligible for private connector credentials.
pub(crate) fn private_manifest(dir: &Path, paths: &agent_paths::AppPaths) -> bool {
    dir.parent().is_some_and(|base| {
        base == paths.config_file("mcp") || base == paths.config_file("plugins")
    })
}

/// Match the UI selection against discovery before reading or removing its file.
pub fn selected_manifest(
    root: &Path,
    paths: &agent_paths::AppPaths,
    id: &str,
    source: &str,
) -> Result<(PathBuf, serde_json::Value), String> {
    let path = discover_manifests(root, paths)
        .into_iter()
        .find(|p| p.parent().and_then(Path::to_str) == Some(source))
        .ok_or("插件来源已变更，请刷新列表")?;
    if path.ancestors().take(4).any(Path::is_symlink) {
        return Err("无法修改链接指向的插件".into());
    }
    let mut data = Vec::new();
    husk_private_fs::read_file(&path)
        .map_err(|e| e.to_string())?
        .take(65537)
        .read_to_end(&mut data)
        .map_err(|e| e.to_string())?;
    if data.len() > 65536 {
        return Err("清单过大".into());
    }
    let value: serde_json::Value = serde_json::from_slice(&data).map_err(|e| e.to_string())?;
    if value["id"].as_str() != Some(id) {
        return Err("插件 ID 已变更，请刷新列表".into());
    }
    Ok((path, value))
}

/// Validate at save time and again before connecting, including manifests
/// supplied outside the settings UI. Redirects are disabled by McpClient.
pub(crate) fn http_entry(
    entry: &serde_json::Map<String, serde_json::Value>,
    local: bool,
) -> Result<(), String> {
    use std::collections::HashSet;
    if !entry
        .keys()
        .all(|k| matches!(k.as_str(), "url" | "headers" | "oauth"))
    {
        return Err("不支持混合 MCP 传输".into());
    }
    let raw = entry
        .get("url")
        .and_then(|v| v.as_str())
        .ok_or("无效 MCP URL")?;
    let url = url::Url::parse(raw).map_err(|_| "无效 MCP URL")?;
    let host = url.host_str().ok_or("缺少 MCP 主机名")?;
    if !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || !(url.scheme() == "https"
            || url.scheme() == "http" && matches!(host, "localhost" | "127.0.0.1" | "[::1]"))
    {
        return Err("远程 MCP 须使用不含凭据、查询和片段的 HTTPS 地址".into());
    }
    if let Some(headers) = entry.get("headers") {
        let mut names = HashSet::new();
        for (key, v) in headers.as_object().ok_or("无效请求头")? {
            let v = v.as_str().ok_or("无效请求头")?;
            let name = key.to_ascii_lowercase();
            if local
                || v.starts_with("env:")
                || v.chars().any(char::is_control)
                || key.is_empty()
                || key.len() > 64
                || !key
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
                || matches!(
                    name.as_str(),
                    "host"
                        | "connection"
                        | "cookie"
                        | "proxy-authorization"
                        | "content-length"
                        | "transfer-encoding"
                )
                || (name == "authorization" && entry.contains_key("oauth"))
                || !names.insert(name)
            {
                return Err("仅允许私有配置使用安全的请求头，禁止重复名称和宿主环境引用".into());
            }
        }
    }
    Ok(())
}

pub(crate) const MASK: &str = "••••••••";

/// CLI arguments can contain inline code, headers or secrets. Display switches
/// and script paths, never their masked payloads. The executor keeps the original.
pub(crate) fn display_args(args: &[String]) -> Vec<String> {
    let mut hide_next = false;
    args.iter()
        .map(|arg| {
            let lower = arg.to_ascii_lowercase();
            let name = lower
                .split(['=', ':'])
                .next()
                .unwrap_or_default()
                .replace(['_', '-'], "");
            let sensitive = matches!(name.as_str(), "eval" | "key" | "env" | "pass" | "pwd")
                || [
                    "token",
                    "secret",
                    "password",
                    "passwd",
                    "apikey",
                    "authorization",
                    "credential",
                    "cookie",
                    "privatekey",
                    "accesskey",
                    "bearer",
                    "passphrase",
                    "header",
                    "auth",
                    "signature",
                    "sessionkey",
                ]
                .iter()
                .any(|key| name.contains(key));
            let flag = arg.starts_with('-') && !arg.contains(['=', ':', ' ']);
            // A short switch may have a directly attached value. Environment
            // assignments can use arbitrary names, including non-secret names.
            let attached = ["-H", "-p", "-k", "-c", "-e"]
                .iter()
                .any(|prefix| arg.starts_with(prefix) && arg.len() > prefix.len());
            let assignment = arg.split_once('=').is_some_and(|(key, _)| {
                !key.is_empty() && key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
            });
            let hide = hide_next
                || attached
                || assignment
                || (sensitive && !flag)
                || lower.starts_with("env:")
                || lower.starts_with("sk-")
                || lower.starts_with("ghp_")
                || lower.contains("://") && (arg.contains(['@', '?', '#']))
                || arg.chars().any(char::is_control);
            hide_next = !hide_next
                && flag
                && (sensitive || matches!(arg.as_str(), "-H" | "-p" | "-k" | "-c" | "-e"));
            if hide {
                MASK.to_owned()
            } else {
                arg.clone()
            }
        })
        .collect()
}

#[test]
fn plugin_arguments_hide_inline_and_separate_values_without_losing_the_entrypoint() {
    let args = [
        "./plugin.py",
        "--port",
        "3000",
        "--key=value",
        "--pass:value",
        "--env=FOO=value",
        "FOO=value",
        "-Hvalue",
        "-pvalue",
        "--api-key",
        "value",
        "--eval",
        "value",
        "--url",
        "https://localhost/path?x=value",
        "-c",
        "print('value')",
        "--verbose",
    ]
    .map(String::from);
    assert_eq!(
        display_args(&args),
        [
            "./plugin.py",
            "--port",
            "3000",
            MASK,
            MASK,
            MASK,
            MASK,
            MASK,
            MASK,
            "--api-key",
            MASK,
            "--eval",
            MASK,
            "--url",
            MASK,
            "-c",
            MASK,
            "--verbose",
        ]
    );
}

/// Persist a validated form submission, retaining fields owned by the manifest author.
pub fn save_connector(
    root: &Path,
    paths: &agent_paths::AppPaths,
    source: Option<&str>,
    mut form: serde_json::Value,
) -> Result<PathBuf, String> {
    let id = form["id"].as_str().ok_or("缺少插件 ID")?;
    if id.is_empty()
        || id.len() > 64
        || id.contains("__")
        || id.ends_with('_')
        || !id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-'))
    {
        return Err("插件 ID 无效".into());
    }
    let has_masked_args = form["entry"]["args"]
        .as_array()
        .is_some_and(|args| args.iter().any(|a| a == MASK));
    if has_masked_args && source.is_none() {
        return Err("请重新填写已隐藏的参数".into());
    }
    let private = paths.config_file("mcp");
    let headers = form["entry"]
        .get("headers")
        .and_then(serde_json::Value::as_object);
    if let Some(fields) = headers {
        if source.is_some_and(|dir| !private_manifest(Path::new(dir), paths)) {
            return Err("仓库内的清单不能保存请求头，请在私有配置中添加连接器".into());
        }
        if fields.values().any(|value| {
            value
                .as_str()
                .is_none_or(|s| s.starts_with("env:") || s.chars().any(char::is_control))
        }) {
            return Err("无效的请求头".into());
        }
        if source.is_none() && fields.values().any(|v| v == MASK) {
            return Err("请重新填写凭据".into());
        }
    }
    let (path, value) = if let Some(dir) = source {
        let (path, mut value) = selected_manifest(root, paths, id, dir)?;
        if value["kind"] == "wasm" {
            return Err("请选择 MCP 连接器".into());
        }
        let entry = value["entry"].as_object_mut().ok_or("无效的 MCP 入口")?;
        if has_masked_args {
            let original = entry.get("args").ok_or("原有参数不存在")?;
            let args = serde_json::from_value::<Vec<String>>(original.clone())
                .map_err(|_| "无效的原有参数")?;
            if entry.get("command") != form["entry"].get("command")
                || form["entry"]["args"] != serde_json::json!(display_args(&args))
            {
                return Err("命令或参数已变化，请重新填写已隐藏的参数".into());
            }
            form["entry"]["args"] = original.clone();
        }
        let was_http = entry.contains_key("url");
        let same = entry.get("url") == form["entry"].get("url");
        if !same {
            entry.remove("oauth");
        }
        if let Some(headers) = form["entry"]
            .get_mut("headers")
            .and_then(serde_json::Value::as_object_mut)
        {
            for (name, v) in headers.iter_mut() {
                if *v == MASK {
                    if !same {
                        return Err("服务地址已变化，请重新填写请求头".into());
                    }
                    *v = entry
                        .get("headers")
                        .and_then(|h| h.get(name))
                        .cloned()
                        .ok_or("原有请求头不存在，请重新填写")?;
                }
            }
        }
        for key in ["command", "args", "url", "headers"] {
            entry.remove(key);
        }
        let fields = form["entry"].take();
        entry.extend(fields.as_object().ok_or("无效的 MCP 入口")?.clone());
        if was_http && entry.contains_key("command") && value["permissions"].is_null() {
            value["permissions"] = serde_json::json!({});
        }
        value["name"] = form["name"].take();
        (path, value)
    } else {
        let dir = private.join(id);
        if dir.is_symlink() || paths.config_file("mcp").is_symlink() {
            return Err("无法写入链接指向的连接器目录".into());
        }
        (dir.join("manifest.json"), form)
    };
    let dir = path.parent().ok_or("缺少连接器目录")?;
    if let Some(entry) = value["entry"].as_object().filter(|e| e.contains_key("url")) {
        http_entry(entry, !private_manifest(dir, paths))?;
    }
    let manifest: agent_plugin::PluginManifest =
        serde_json::from_value(value.clone()).map_err(|e| e.to_string())?;
    manifest.validate()?;
    if source.is_none() {
        for p in [private.as_path(), dir] {
            husk_private_fs::private_dir(p).map_err(|e| e.to_string())?;
        }
    }
    let mut tmp = tempfile::NamedTempFile::new_in(dir).map_err(|e| e.to_string())?;
    let bytes = serde_json::to_vec_pretty(&value).map_err(|e| e.to_string())?;
    if bytes.len() > 65536 {
        return Err("清单过大".into());
    }
    tmp.write_all(&bytes).map_err(|e| e.to_string())?;
    tmp.as_file().sync_all().map_err(|e| e.to_string())?;
    if source.is_some() {
        tmp.persist(&path).map_err(|e| e.to_string())?;
    } else {
        tmp.persist_noclobber(&path).map_err(|e| e.to_string())?;
    }
    #[cfg(unix)]
    std::fs::File::open(dir)
        .and_then(|f| f.sync_all())
        .map_err(|e| e.to_string())?;
    Ok(path)
}

/// The runtime handle used by discovery, management and reload operations.
pub type RuntimePluginHandle = Arc<RwLock<Option<Arc<agent_plugin::PluginManager>>>>;

struct RuntimeRouter(RuntimePluginHandle);

impl RuntimeRouter {
    fn snapshot(&self) -> Option<Arc<agent_plugin::PluginManager>> {
        self.0.read().ok().and_then(|g| g.clone())
    }
}

#[async_trait]
impl PluginRouter for RuntimeRouter {
    fn exported_tools(&self) -> Vec<serde_json::Value> {
        self.snapshot()
            .map(|m| m.exported_tools())
            .unwrap_or_default()
    }

    async fn dispatch_tool_call(
        &self,
        name: &str,
        args: serde_json::Value,
    ) -> Option<Result<ToolResult, String>> {
        let manager = self.snapshot()?;
        match manager.dispatch_tool_call(name, args).await {
            Err(error) if error.starts_with("no plugin owns tool") => None,
            result => Some(result.map(ToolResult::text)),
        }
    }
}

/// A session keeps this adapter while reload swaps the runtime behind it.
pub fn router_handle(runtime: RuntimePluginHandle) -> PluginHandle {
    let router: Arc<dyn PluginRouter> = Arc::new(RuntimeRouter(runtime));
    Arc::new(RwLock::new(Some(router)))
}

/// A plugin's declared hook, adapted to the in-process trait.
///
/// The wire contract (payloads, verdicts, degrade rules) lives in
/// `agent_plugin::hooks`; Husk adapts these commands to the generic kernel hook chain.
pub struct CommandAgentHook {
    /// `<plugin>:<event>` — the chain's identity for this hook.
    name: String,
    spec: agent_plugin::CommandHook,
}

impl CommandAgentHook {
    pub fn new(spec: agent_plugin::CommandHook) -> Self {
        Self {
            name: spec.id(),
            spec,
        }
    }
}

#[async_trait]
impl AgentHook for CommandAgentHook {
    fn id(&self) -> &str {
        &self.name
    }

    async fn on_user_input(&self, input: &str) -> anyhow::Result<HookAction> {
        // One declaration = one event: without this guard a `before_tool`
        // hook would be spawned on every user input (and could answer with a
        // verdict the input path misreads).
        if self.spec.event != "on_user_input" {
            return Ok(HookAction::Continue);
        }
        Ok(match self.spec.run_input(input).await {
            agent_plugin::InputVerdict::Continue => HookAction::Continue,
            agent_plugin::InputVerdict::Block(r) => HookAction::BlockTurn(r),
            agent_plugin::InputVerdict::Inject(n) => HookAction::InjectSystemNote(n),
        })
    }

    async fn before_tool_execute(
        &self,
        ctx: &agent_kernel::tools::registry::ToolCtx,
        call: &mut ToolCall,
    ) -> anyhow::Result<()> {
        if self.spec.event != "before_tool_execute" {
            return Ok(());
        }
        if !self.spec.matches(&call.name) {
            return Ok(());
        }
        if agent_kernel::invocation_scope::is_invocation_scoped(ctx) {
            anyhow::bail!("command hook requires execution-scope sandbox/profile binding");
        }
        // `ToolCall.arguments` is the wire's incremental JSON text, not a
        // value — a rewrite round-trips through `serde_json`.
        let args: serde_json::Value =
            serde_json::from_str(&call.arguments).unwrap_or_else(|_| serde_json::json!({}));
        match self.spec.run_before_tool(&call.name, &args).await {
            agent_plugin::ToolVerdict::Continue => Ok(()),
            // A veto travels as the trait's `Err` — its text is the reason.
            agent_plugin::ToolVerdict::Veto(reason) => Err(anyhow::anyhow!(reason)),
            agent_plugin::ToolVerdict::Rewrite(new_args) => {
                call.arguments = serde_json::to_string(&new_args)?;
                Ok(())
            }
        }
    }

    async fn after_tool_execute(
        &self,
        ctx: &agent_kernel::tools::registry::ToolCtx,
        call: &ToolCall,
        output: &mut String,
    ) -> anyhow::Result<()> {
        if self.spec.event != "after_tool_execute" {
            return Ok(());
        }
        if !self.spec.matches(&call.name) {
            return Ok(());
        }
        if agent_kernel::invocation_scope::is_invocation_scoped(ctx) {
            anyhow::bail!("command hook requires execution-scope sandbox/profile binding");
        }
        let args: serde_json::Value =
            serde_json::from_str(&call.arguments).unwrap_or_else(|_| serde_json::json!({}));
        if let Some(rewritten) = self.spec.run_after_tool(&call.name, &args, output).await {
            *output = rewritten;
        }
        Ok(())
    }

    async fn on_state_transition(
        &self,
        ctx: &agent_kernel::tools::registry::ToolCtx,
        old: &AgentState,
        new: &AgentState,
    ) {
        if self.spec.event != "on_state_transition" {
            return;
        }
        if !self.spec.matches(&state_key(new)) {
            return;
        }
        if agent_kernel::invocation_scope::is_invocation_scoped(ctx) {
            tracing::error!("command hook requires execution-scope sandbox/profile binding");
            return;
        }
        self.spec
            .run_transition(&state_key(old), &state_key(new))
            .await;
    }

    async fn on_response(&self, text: &mut String) {
        if self.spec.event != "on_response" {
            return;
        }
        if let Some(rewritten) = self.spec.run_response(text).await {
            *text = rewritten;
        }
    }
}

/// How a state is named to a hook filter/payload — the variant name, without
/// the payload (`Failed("…")` → `Failed`, so a filter can actually match it).
pub(crate) fn state_key(state: &AgentState) -> String {
    match state {
        AgentState::Idle => "Idle",
        AgentState::ScanningWorkspace => "ScanningWorkspace",
        AgentState::Reasoning => "Reasoning",
        AgentState::StreamingToken => "StreamingToken",
        AgentState::AwaitingToolConfirmation { .. } => "AwaitingToolConfirmation",
        AgentState::AwaitingPluginConsent { .. } => "AwaitingPluginConsent",
        AgentState::AwaitingConsent { .. } => "AwaitingConsent",
        AgentState::Branching { .. } => "Branching",
        AgentState::ExecutingTool { .. } => "ExecutingTool",
        AgentState::Compacting => "Compacting",
        AgentState::Finished => "Finished",
        AgentState::Failed(_) => "Failed",
    }
    .to_string()
}

/// A plugin set's declared hooks as chain entries, in declaration order.
pub fn manifest_hooks(specs: Vec<agent_plugin::CommandHook>) -> Vec<Arc<dyn AgentHook>> {
    specs
        .into_iter()
        .map(|s| Arc::new(CommandAgentHook::new(s)) as Arc<dyn AgentHook>)
        .collect()
}

/// Build a chain from a plugin set — the boot path's convenience shape.
pub fn chain_from_specs(specs: Vec<agent_plugin::CommandHook>) -> HookChain {
    let chain = HookChain::new();
    chain.replace(manifest_hooks(specs));
    chain
}
