//! Adapters between Husk's plugin runtime and the generic kernel contracts.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

use agent_ipc::AgentState;
use agent_kernel::hooks::{AgentHook, HookAction, HookChain};
use agent_kernel::plugins::{PluginHandle, PluginRouter};
use agent_kernel::tools::ToolResult;
use agent_llm::types::ToolCall;
use async_trait::async_trait;

/// Match the UI selection against discovery before reading or removing its file.
pub fn selected_manifest(
    root: &Path,
    paths: &agent_paths::AppPaths,
    id: &str,
    source: &str,
) -> Result<(PathBuf, serde_json::Value), String> {
    let path = agent_plugin::discover(root, paths)
        .into_iter()
        .find(|p| p.parent().and_then(Path::to_str) == Some(source))
        .ok_or("插件来源已变更，请刷新列表")?;
    if path.ancestors().take(3).any(Path::is_symlink)
        || (path.starts_with(paths.workspace_dir(root)) && paths.workspace_dir(root).is_symlink())
    {
        return Err("无法修改链接指向的插件".into());
    }
    let data = std::fs::read(&path).map_err(|e| e.to_string())?;
    let value: serde_json::Value = serde_json::from_slice(&data).map_err(|e| e.to_string())?;
    if value["id"].as_str() != Some(id) {
        return Err("插件 ID 已变更，请刷新列表".into());
    }
    Ok((path, value))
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
        || !id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-'))
    {
        return Err("插件 ID 无效".into());
    }
    let (path, value) = if let Some(dir) = source {
        let (path, mut value) = selected_manifest(root, paths, id, dir)?;
        if value["kind"] == "wasm" {
            return Err("请选择 MCP 连接器".into());
        }
        let entry = value["entry"].as_object_mut().ok_or("无效的 MCP 入口")?;
        let was_http = entry.contains_key("url");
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
        let dir = paths.config_file("mcp").join(id);
        if dir.is_symlink() || paths.config_file("mcp").is_symlink() {
            return Err("无法写入链接指向的连接器目录".into());
        }
        (dir.join("manifest.json"), form)
    };
    let manifest: agent_plugin::PluginManifest =
        serde_json::from_value(value.clone()).map_err(|e| e.to_string())?;
    manifest.validate()?;
    let dir = path.parent().ok_or("缺少连接器目录")?;
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let mut tmp = tempfile::NamedTempFile::new_in(dir).map_err(|e| e.to_string())?;
    let bytes = serde_json::to_vec_pretty(&value).map_err(|e| e.to_string())?;
    tmp.write_all(&bytes).map_err(|e| e.to_string())?;
    if source.is_some() {
        tmp.persist(&path).map_err(|e| e.to_string())?;
    } else {
        tmp.persist_noclobber(&path).map_err(|e| e.to_string())?;
    }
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
fn state_key(state: &AgentState) -> String {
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
