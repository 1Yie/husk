//! Command hooks use the same fail-closed sandbox as local MCP. Do not call
//! CommandHook::run_* here: that legacy path permits an unconfined fallback.
use super::*;
use agent_ipc::AgentState;
use agent_kernel::{
    hooks::{AgentHook, HookAction, HOOK_TIMEOUT},
    tools::registry::ToolCtx,
};
use agent_plugin::HookDecl;
use agent_sandbox::SandboxConfig;
use husk_llm::types::ToolCall;
use std::process::Stdio;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

fn config(dir: &tempfile::TempDir, denied: &[PathBuf]) -> SandboxConfig {
    SandboxConfig {
        workspace_dir: dir.path().to_owned(),
        deny_read: denied.to_vec(),
        environment: agent_sandbox::plan::EnvironmentPolicy::Minimal,
        allow_network: false,
        ..Default::default()
    }
}
pub(super) fn check(dir: &tempfile::TempDir, denied: &[PathBuf]) -> Result<(), String> {
    let (backend, _) = agent_sandbox::detect_backend();
    let caps = backend.capabilities();
    if !caps.filesystem || !caps.network {
        return Err("缺少可隔离 Hook 的沙箱，已拒绝执行".into());
    }
    backend
        .validate_config(&config(dir, denied))
        .map_err(|_| "沙箱不能落实此 Hook 的限制".into())
}
async fn execute(
    item: &Live,
    decl: &HookDecl,
    body: &Value,
    denied: &[PathBuf],
) -> anyhow::Result<Value> {
    let run = decl
        .run
        .as_ref()
        .ok_or_else(|| anyhow::anyhow!("缺少 Hook 入口"))?;
    let mut bytes = serde_json::to_vec(body)?;
    anyhow::ensure!(bytes.len() <= 512 * 1024, "Hook 输入过长");
    bytes.push(b'\n');
    let args = run.args.iter().map(String::as_str).collect::<Vec<_>>();
    let mut cmd = agent_sandbox::detect_backend().0.wrap_spawn_sandboxed(
        &config(&item.scratch, denied),
        &run.command,
        &args,
    )?;
    cmd.current_dir(item.scratch.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    #[cfg(target_os = "linux")]
    unsafe {
        cmd.pre_exec(|| {
            if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL, 0, 0, 0) < 0 {
                Err(std::io::Error::last_os_error())
            } else {
                Ok(())
            }
        });
    }
    let mut child = cmd.spawn()?;
    let mut input = child.stdin.take().unwrap();
    let mut output = child.stdout.take().unwrap().take(32769);
    let mut result = Vec::new();
    tokio::try_join!(
        async move { input.write_all(&bytes).await },
        output.read_to_end(&mut result)
    )?;
    anyhow::ensure!(
        result.len() <= 32768 && child.wait().await?.success(),
        "Hook 执行失败"
    );
    if result.iter().all(u8::is_ascii_whitespace) {
        return Ok(Value::Null);
    }
    Ok(serde_json::from_slice(&result)?)
}

impl Binding {
    async fn fire(
        &self,
        ctx: Option<&ToolCtx>,
        subject: &str,
        mut body: Value,
    ) -> anyhow::Result<Vec<Value>> {
        // Korei allows the turn to proceed when an outer hook times out.
        // All managed declarations share that one slot, including revision
        // checks and process startup. Return an explicit veto before it expires.
        use tokio::time::{sleep_until, Duration, Instant};
        let deadline = Instant::now() + HOOK_TIMEOUT.saturating_sub(Duration::from_millis(200));
        let mut results = Vec::new();
        for l in self.eligible_hooks(&body["event"]) {
            for decl in &l.manifest.capabilities.hooks {
                if decl.event != body["event"] {
                    continue;
                }
                if !agent_plugin::CommandHook::new(&l.manifest.id, decl, &l.manifest.dir)
                    .is_some_and(|h| h.matches(subject))
                {
                    continue;
                }
                anyhow::ensure!(
                    !ctx.is_some_and(agent_kernel::invocation_scope::is_invocation_scoped),
                    "执行作用域未绑定 Hook 沙箱"
                );
                let denied = self.registry.denied();
                let until = deadline.min(Instant::now() + Duration::from_millis(decl.timeout_ms()));
                anyhow::ensure!(Instant::now() < until, "Hook 超时");
                let verdict = tokio::select! {
                    biased;
                    _ = l.cancelled() => anyhow::bail!("Hook 授权已撤销"),
                    _ = sleep_until(until) => anyhow::bail!("Hook 超时"),
                    v = execute(&l,decl,&body,&denied) =>
                        v.map_err(|_| anyhow::anyhow!("Hook 执行失败"))?,
                };
                anyhow::ensure!(Instant::now() < until, "Hook 超时");
                let action = verdict["action"].as_str();
                if matches!(action, Some("block" | "veto")) {
                    results.push(verdict);
                    return Ok(results);
                }
                for k in ["text", "args", "output"] {
                    if matches!(action, Some("rewrite" | "rewrite_output"))
                        && body.get(k).is_some()
                        && verdict.get(k).is_some()
                    {
                        body[k] = verdict[k].clone();
                    }
                }
                results.push(verdict);
            }
        }
        Ok(results)
    }
}

#[async_trait::async_trait]
impl AgentHook for Binding {
    fn id(&self) -> &str {
        "husk.managed_plugins"
    }
    async fn on_user_input(&self, input: &str) -> anyhow::Result<HookAction> {
        let mut note = String::new();
        let results = match self
            .fire(None, "", json!({"event":"on_user_input","input":input}))
            .await
        {
            Ok(v) => v,
            Err(e) => return Ok(HookAction::BlockTurn(e.to_string())),
        };
        for v in results {
            if v["action"] == "block" {
                return Ok(HookAction::BlockTurn(
                    v["reason"].as_str().unwrap_or("插件已阻止输入").into(),
                ));
            }
            if v["action"] == "inject" {
                note.push_str(v["note"].as_str().unwrap_or_default());
            }
        }
        Ok(if note.is_empty() {
            HookAction::Continue
        } else {
            HookAction::InjectSystemNote(note)
        })
    }
    async fn before_tool_execute(&self, ctx: &ToolCtx, call: &mut ToolCall) -> anyhow::Result<()> {
        let args: Value = serde_json::from_str(&call.arguments).unwrap_or_default();
        for v in self
            .fire(
                Some(ctx),
                &call.name,
                json!({"event":"before_tool_execute","tool":call.name,"args":args}),
            )
            .await?
        {
            if v["action"] == "veto" {
                anyhow::bail!("{}", v["reason"].as_str().unwrap_or("插件已拒绝工具"));
            }
            if v["action"] == "rewrite" && v["args"].is_object() {
                call.arguments = serde_json::to_string(&v["args"])?;
            }
        }
        Ok(())
    }
    async fn after_tool_execute(
        &self,
        ctx: &ToolCtx,
        call: &ToolCall,
        output: &mut String,
    ) -> anyhow::Result<()> {
        let args: Value = serde_json::from_str(&call.arguments).unwrap_or_default();
        for v in self
            .fire(
                Some(ctx),
                &call.name,
                json!({"event":"after_tool_execute","tool":call.name,"args":args,"output":output}),
            )
            .await?
        {
            if v["action"] == "rewrite_output" {
                if let Some(text) = v["output"].as_str() {
                    *output = text.into();
                }
            }
        }
        Ok(())
    }
    async fn on_state_transition(&self, ctx: &ToolCtx, old: &AgentState, new: &AgentState) {
        let new = crate::plugins::state_key(new);
        let _=self.fire(Some(ctx),&new,json!({"event":"on_state_transition","old":crate::plugins::state_key(old),"new":new})).await;
    }
    async fn on_response(&self, text: &mut String) {
        if let Ok(results) = self
            .fire(None, "", json!({"event":"on_response","text":text}))
            .await
        {
            for v in results {
                if v["action"] == "rewrite" {
                    if let Some(value) = v["text"].as_str() {
                        *text = value.into();
                    }
                }
            }
        }
    }
}
