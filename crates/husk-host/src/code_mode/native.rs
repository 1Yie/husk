use std::{path::Path, sync::Arc, time::Duration};

use agent_capabilities::{SandboxCtx, WorkspaceCtx};
use agent_code_mode::NativeRequest;
use agent_kernel::tools::registry::{ToolClass, ToolCtx, ToolError, ToolResult, ToolSpec};
use futures::FutureExt;
use serde_json::{json, Value};

pub(super) fn spec(request: &NativeRequest) -> (ToolSpec, &'static str, Value) {
    let (name, policy, readonly, class, args) = match request {
        NativeRequest::ReadDir { path } => (
            "fs.readDir",
            "list_dir",
            true,
            ToolClass::Observation,
            json!({"path":path}),
        ),
        NativeRequest::ReadText { path } => (
            "fs.readText",
            "smart_read",
            true,
            ToolClass::Observation,
            json!({"path":path}),
        ),
        NativeRequest::WriteText { path, content } => (
            "fs.writeText",
            "fuzzy_patch",
            false,
            ToolClass::WorkspaceMutation,
            json!({"path":path,"content":content}),
        ),
        NativeRequest::Run { options } => (
            "process.run",
            "bash",
            false,
            ToolClass::Process,
            serde_json::to_value(options).unwrap(),
        ),
    };
    let request = request.clone();
    let spec = ToolSpec {
        name,
        schema: json!({"parameters":{"type":"object"}}),
        readonly,
        class,
        network: false,
        staged: matches!(&request, NativeRequest::WriteText { .. }),
        review: match &request {
            NativeRequest::WriteText { path, content } => {
                let path = path.clone();
                let content = content.clone();
                Some(Arc::new(move |_, ctx: &Arc<ToolCtx>| {
                    agent_tools_fs::review_write_text(ctx, &path, &content)
                }))
            }
            NativeRequest::Run { options } => {
                let options = options.clone();
                Some(Arc::new(move |_, ctx: &Arc<ToolCtx>| {
                    use agent_kernel::permissions::CallRisk;
                    let mut review =
                        agent_tools_shell::risk::review_argv(&options.program, &options.args);
                    if review.risk == CallRisk::Normal
                        && !ctx.sandbox().is_ok_and(|backend| {
                            let caps = backend.capabilities();
                            caps.filesystem && caps.network
                        })
                    {
                        review.risk = CallRisk::RequiresApproval;
                    }
                    review
                }))
            }
            _ => None,
        },
        cancel_aware: true,
        exec: Arc::new(move |_args, ctx| {
            let request = request.clone();
            async move { execute(request, ctx).await }.boxed()
        }),
    };
    (spec, policy, args)
}

async fn execute(request: NativeRequest, ctx: Arc<ToolCtx>) -> Result<ToolResult, ToolError> {
    request
        .validate()
        .map_err(|error| ToolError::Args(error.message))?;
    if ctx.workspace_lease().is_none() {
        return Err(ToolError::Failed(
            "native operations require a prepared private workspace".into(),
        ));
    }
    let io = ctx.workspace_io()?;
    match request {
        NativeRequest::ReadDir { path } => {
            let mut names = io
                .read_dir(Path::new(&path))?
                .into_iter()
                .filter_map(|path| {
                    path.file_name()
                        .map(|name| name.to_string_lossy().into_owned())
                })
                .collect::<Vec<_>>();
            names.sort();
            Ok(ToolResult::text(serde_json::to_string(&names).unwrap()))
        }
        NativeRequest::ReadText { path } => {
            use std::io::Read;
            const MAX_TEXT: u64 = 1024 * 1024;
            let mut file = io.open(Path::new(&path))?;
            let mut text = String::new();
            file.by_ref().take(MAX_TEXT + 1).read_to_string(&mut text)?;
            if text.len() as u64 > MAX_TEXT {
                return Err(ToolError::Failed("native text exceeds 1 MiB".into()));
            }
            Ok(ToolResult::text(serde_json::to_string(&text).unwrap()))
        }
        NativeRequest::WriteText { path, content } => {
            let target = io.stage_write(Path::new(&path))?;
            let observer = ctx
                .ext
                .get::<agent_tools_fs::commit::WriteObserverSlot>()
                .map(|slot| slot.0.clone());
            let commit = agent_tools_fs::commit::commit_writes(
                vec![agent_tools_fs::commit::FileWrite::write(
                    target,
                    content.into_bytes(),
                )],
                observer,
            );
            let mut result = ToolResult::text("null");
            result.commit = commit;
            Ok(result)
        }
        NativeRequest::Run { options } => {
            let timeout = Duration::from_millis(options.timeout_ms.unwrap_or(120_000));
            let (_, mut config) = agent_tools_shell::sandbox_cfg::prepare_argv(
                &*ctx,
                &options.program,
                &options.args,
                timeout,
            )?;
            if let Some(cwd) = &options.cwd {
                config.workspace_dir = io.resolve(Path::new(cwd), false)?;
            }
            let args = options.args.iter().map(String::as_str).collect::<Vec<_>>();
            let child = ctx.spawn_process(&config, &options.program, &args)?;
            if !child.is_isolated() {
                return Err(ToolError::Failed(
                    "native process requires an isolated process owner".into(),
                ));
            }
            let cancel = child.cancellation().ok_or_else(|| {
                ToolError::Failed("isolated process cancellation is unavailable".into())
            })?;
            let output = child.output(timeout);
            tokio::pin!(output);
            let output = tokio::select! {
                result = &mut output => result?,
                _ = super::wait_cancel(ctx.cancel.clone()) => {
                    cancel.store(true, std::sync::atomic::Ordering::Release);
                    output.await?;
                    return Err(ToolError::Failed("native process cancelled after child cleanup".into()));
                }
            };
            if output.is_timeout {
                return Err(ToolError::Failed(
                    "native process timed out after process-tree cleanup".into(),
                ));
            }
            Ok(ToolResult::text(json!({
                "stdout":output.stdout, "stderr":output.stderr,
                "exitCode": (output.status >= 0).then_some(output.status),
                "stdoutTruncated":output.stdout.len() >= agent_sandbox::process::MAX_CAPTURE_BYTES,
                "stderrTruncated":output.stderr.len() >= agent_sandbox::process::MAX_CAPTURE_BYTES,
            }).to_string()))
        }
    }
}
