//! A script orchestrates ordinary calls. Only the VM has an empty private
//! directory. Workspace edits, hooks and approvals belong to the current turn.
use super::*;

const STORE: &str = "codemode-store";
const STORE_LIMIT: usize = 16 * 1024;

/// Build the exact source passed to a tools-only Worker, including stored values.
pub fn tools_only_source(code: &str, values: &[u8]) -> Result<String> {
    let values = serde_json::to_string(std::str::from_utf8(values)?)?;
    let body = include_str!("script.js").replacen("/* USER_SCRIPT */", code, 1);
    Ok(format!(
        "const initialValues = JSON.parse({values});\n{body}"
    ))
}

// Preserve the error and the end of a long result inside the kernel budget.
fn bound_output(result: String) -> String {
    const MAX: usize = agent_kernel::code_mode::MAX_MODEL_RESULT_BYTES;
    const GAP: &str = "\n[… output truncated …]\n";
    if result.len() <= MAX {
        return result;
    }
    let half = (MAX - GAP.len()) / 2;
    let mut suffix = result.len() - half;
    while !result.is_char_boundary(suffix) {
        suffix += 1;
    }
    format!("{}{}{}", clip_text(&result, half), GAP, &result[suffix..])
}

#[derive(serde::Deserialize)]
struct Projection {
    output: Vec<String>,
    images: Vec<usize>,
    error: Option<String>,
    values: Option<serde_json::Map<String, Value>>,
}

impl HostCodeModeHandler {
    pub(super) async fn execute_script(
        &self,
        request: CodeModeRequest,
        mut ctx: CodeModeContext<'_>,
    ) -> CodeModeOutcome {
        let started = Instant::now();
        let mut accounting = Accounting::default();
        let mut output = Vec::new();
        let result = self
            .run_script(request, &mut ctx, &mut accounting, &mut output)
            .await;
        let empty_program = matches!(result, Ok(false));
        let failed = result.is_err() || empty_program;
        let mut lines = vec![format!(
            "Script {}\nWall time: {:.2}s",
            if failed { "failed" } else { "completed" },
            started.elapsed().as_secs_f64()
        )];
        lines.extend(output);
        if empty_program {
            lines.push("Script error: No observable result. Use text(value), return a value, emit an image, store data or call a tool.".into());
        } else if let Err(error) = result {
            lines.push(format!("Script error: {error:#}"));
        }
        CodeModeOutcome {
            empty_program,
            model_result: bound_output(lines.join("\n")),
            is_error: failed,
            attempted_calls: accounting.attempted,
            stop_reason: accounting.stop_reason,
        }
    }

    /// Returns whether this successful script had any observable effect.
    async fn run_script(
        &self,
        request: CodeModeRequest,
        ctx: &mut CodeModeContext<'_>,
        accounting: &mut Accounting,
        output: &mut Vec<String>,
    ) -> Result<bool> {
        self.config
            .validate(ctx.tool_ctx, WorkerAccess::ToolsOnly)?;
        let mut limits = self
            .config
            .effective_limits(&request, ctx.remaining_tool_calls)?;
        let call_limit = limits.max_tool_calls;
        // Discovery pages consume bridge messages but are not tool invocations.
        limits.max_tool_calls = (call_limit + 16).min(1024);
        let parent_deadline = ctx.parent_deadline;
        let values = self
            .store
            .read_state(self.session_id, STORE)?
            .unwrap_or_else(|| b"{}".to_vec());
        if values.len() > STORE_LIMIT || request.code.len() > limits.max_source_bytes {
            bail!("Script or stored values exceed the configured size limit")
        }
        let source = tools_only_source(&request.code, &values)?;
        limits.max_source_bytes = limits.max_source_bytes.max(source.len()).min(1024 * 1024);
        let private = WorkerScope::prepare(&self.config.storage_root)?;
        let mut child =
            ManagedChild::from(self.config.spawn_worker(private, WorkerAccess::ToolsOnly)?);
        let endpoint = ProcessEndpoint {
            stdin: child.stdin.take().context("worker stdin missing")?,
            stdout: child.stdout.take().context("worker stdout missing")?,
            stderr: child.stderr.take().context("worker stderr missing")?,
            process: Box::new(IsolatedWorker {
                kill: child.cancellation(),
                child: Arc::new(AsyncMutex::new(child)),
                reaped: Arc::new(AtomicBool::new(false)),
                exit_check: None,
            }),
        };
        let observer = StopObserver {
            execution_id: format!("script-{}", ctx.request_id),
            scope: None,
            cancel: Arc::new(AtomicBool::new(false)),
            cause: Mutex::new(None),
            accepting: AtomicBool::new(true),
        };
        // Includes early returns during projection validation and persistence.
        let mut cleanup = ScriptCleanup(Some(&observer));
        let io = EngineIo {
            ui_tx: ctx.io.ui_tx.clone(),
            cancel: observer.cancel.clone(),
            steer_rx: mpsc::channel(1).1,
            notice_rx: mpsc::channel(1).1,
        };
        let gateway = ctx
            .engine
            .invocation_gateway(&io, ctx.turn, None)
            .with_script_parent(ctx.control_call.id.clone());
        let gateway = match parent_deadline {
            Some(deadline) => gateway.with_deadline(deadline),
            None => gateway,
        };
        let (tx, mut rx) = mpsc::unbounded_channel();
        let bridge = GatewayBridge {
            gateway: &gateway,
            tx,
            observer: &observer,
        };
        // Preserve the parent's stop reason when its timer wins the race with the gateway.
        let parent_expired = AtomicBool::new(false);
        let policy_stop = tokio::sync::Notify::new();
        let runtime = agent_code_mode::execute_script(
            endpoint,
            agent_code_mode::CodeModeRequest {
                execution_id: observer.execution_id.clone(),
                source,
                limits,
                metadata: Value::Null,
            },
            &bridge,
            Some(&observer),
            self.schema_budget.clone(),
            async {
                tokio::select! {
                    _ = wait_cancel(Some(ctx.io.cancel.clone())) => {},
                    _ = policy_stop.notified() => {},
                    _ = async {
                        match parent_deadline {
                            Some(deadline) => tokio::time::sleep_until(deadline.into()).await,
                            None => std::future::pending().await,
                        }
                    } => parent_expired.store(true, Ordering::Release),
                }
            },
        );
        tokio::pin!(runtime);
        type Job = (
            InvocationOutcome,
            oneshot::Sender<Result<Value, CodeModeError>>,
        );
        let mut jobs = FuturesUnordered::<futures::future::BoxFuture<'_, Job>>::new();
        let mut reserved = 0;
        let mut images = Vec::new();
        let response = loop {
            tokio::select! {
                biased;
                response = &mut runtime => break response,
                Some((outcome, reply)) = jobs.next(), if !jobs.is_empty() => {
                    accounting.attempted += usize::from(outcome.attempted);
                    if accounting.stop_reason.is_none() && outcome.audit.stop_reason.is_some()
                        && observer.accepting.swap(false, Ordering::AcqRel) {
                        accounting.stop_reason = outcome.audit.stop_reason.clone();
                        observer.cancel();
                        policy_stop.notify_one();
                    }
                    let result = if !outcome.ok() {
                        Err(tool_error(&outcome.content))
                    } else if !outcome.images.is_empty() {
                        // Never accept a guest path. An index names an image
                        // returned by a real tool during this script only.
                        let first = images.len();
                        images.extend(outcome.images);
                        if images.len() == first + 1 {
                            Ok(json!({"type":"image","index":first,"note":outcome.content}))
                        } else {
                            let handles: Vec<_> = (first..images.len())
                                .map(|index| json!({"type":"image","index":index})).collect();
                            Ok(json!({"type":"images","images":handles,"note":outcome.content}))
                        }
                    } else {
                        Ok(Value::String(outcome.content))
                    };
                    let _ = reply.send(result);
                }
                Some(mut call) = rx.recv() => {
                    if call.native.is_some() || !observer.accepting.load(Ordering::Acquire) || reserved >= call_limit {
                        let _ = call.reply.send(Err(tool_error("Script tool admission denied")));
                        continue;
                    }
                    reserved += 1;
                    call.request.metadata.parent_call_id = Some(ctx.control_call.id.clone());
                    let gateway = &gateway;
                    jobs.push(async move { (gateway.invoke(call.request).await, call.reply) }.boxed());
                }
            }
        };
        observer.accepting.store(false, Ordering::Release);
        // An awaited delegate may have returned a question, not a final report.
        // Only cancel outstanding work on early exit; on success the turn owns it.
        if !jobs.is_empty() || response.error.is_some() || ctx.io.cancel.load(Ordering::Acquire) {
            observer.cancel();
        }
        rx.close();
        // Do not orphan a mutation, or let a late cancellation overwrite a refusal.
        while let Some((outcome, _)) = jobs.next().await {
            accounting.attempted += usize::from(outcome.attempted);
            if matches!(
                outcome.audit.stop_reason,
                Some(InvocationStopReason::UserRejected { .. })
            ) {
                accounting.stop_reason = outcome.audit.stop_reason;
            }
        }
        let projection = response
            .output
            .map(serde_json::from_value::<Projection>)
            .transpose()?;
        if let Some(p) = &projection {
            output.extend(p.output.iter().cloned());
            if p.images.len() > 16 {
                bail!("A script may emit at most 16 images");
            }
            let selected = p
                .images
                .iter()
                .map(|&index| images.get(index).cloned().context("Unknown tool image"))
                .collect::<Result<Vec<_>>>()?;
            ctx.images.extend(selected);
        }
        if response
            .console
            .iter()
            .any(|line| !line.text.trim().is_empty())
        {
            output.push("<console_output>".into());
            output.extend(response.console.into_iter().map(|c| c.text));
            output.push("</console_output>".into());
        }
        if accounting.stop_reason.is_none() {
            if ctx.io.cancel.load(Ordering::Acquire) {
                accounting.stop_reason = Some(InvocationStopReason::Cancelled);
            } else if parent_expired.load(Ordering::Acquire) {
                accounting.stop_reason = Some(InvocationStopReason::InvocationDeadline);
            }
        }
        if let Some(reason) = &accounting.stop_reason {
            bail!("Tool stopped: {reason:?}")
        }
        if let Some(error) = response.error {
            bail!("{}", error.message)
        }
        let projection = projection.context("Missing script output")?;
        if let Some(error) = projection.error {
            bail!("{error}")
        }
        let observed = accounting.attempted > 0
            || !ctx.images.is_empty()
            || projection.values.is_some()
            || output.iter().any(|line| !line.trim().is_empty());
        if let Some(changes) = projection.values {
            let bytes = serde_json::to_vec(&changes)?;
            if bytes.len() > STORE_LIMIT {
                bail!("Stored JSON exceeds {STORE_LIMIT} bytes")
            }
            self.store.write_state(self.session_id, STORE, &bytes)?;
        }
        cleanup.0 = None;
        forward_turn_cancel(&ctx.io.cancel, &observer.cancel);
        Ok(observed)
    }
}

struct ScriptCleanup<'a>(Option<&'a StopObserver>);
impl Drop for ScriptCleanup<'_> {
    fn drop(&mut self) {
        if let Some(observer) = self.0 {
            observer.cancel();
        }
    }
}

fn forward_turn_cancel(parent: &Arc<AtomicBool>, script: &Arc<AtomicBool>) {
    let parent = Arc::downgrade(parent);
    let script = Arc::downgrade(script);
    tokio::spawn(async move {
        while let Some(flag) = script.upgrade() {
            if flag.load(Ordering::Acquire) {
                break;
            }
            if parent.upgrade().is_none_or(|p| p.load(Ordering::Acquire)) {
                flag.store(true, Ordering::Release);
                break;
            }
            drop(flag);
            tokio::time::sleep(std::time::Duration::from_millis(40)).await;
        }
    });
}

#[cfg(test)]
#[tokio::test]
async fn handed_off_question_lives_until_turn_cancel() {
    let parent = Arc::new(AtomicBool::new(false));
    let child = Arc::new(AtomicBool::new(false));
    forward_turn_cancel(&parent, &child);
    tokio::task::yield_now().await;
    assert!(!child.load(Ordering::Acquire));
    parent.store(true, Ordering::Release);
    tokio::time::timeout(std::time::Duration::from_secs(2), wait_cancel(Some(child)))
        .await
        .unwrap();
}
