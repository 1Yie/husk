//! A desktop window owns just a subscription and a navigation cursor. Calls
//! are independent so a slow cold history read cannot block stop or approval.
use super::*;
use anyhow::Context;
use std::sync::{Arc, Mutex};

#[derive(Clone, Deserialize)]
pub struct Selection {
    pub root: PathBuf,
    pub active: i64,
    pub instance: Option<u64>,
    pub editor_active: bool,
    #[serde(default)]
    revision: u64,
}

#[derive(Deserialize)]
struct Binding {
    window: String,
    generation: String,
    selection: Selection,
    #[serde(default)]
    features: Vec<String>,
    #[serde(skip)]
    stopped: bool,
}

impl Binding {
    // Choose the wire spelling before dispatch so a mixed-build window never
    // needs to retry a write. The old strategy toggles the same script tool.
    fn bind_script_tool(&self, request: &mut Value) -> Result<()> {
        let default = match request["op"].as_str() {
            Some("script_tool") => false,
            Some("script_tool_default") => true,
            _ => return Ok(()),
        };
        if self.features.iter().any(|f| f == "script_tool") {
            return Ok(());
        }
        let enabled = if default {
            request["payload"].as_bool()
        } else {
            request["payload"]["enabled"].as_bool()
        }
        .context("Missing script tool preference")?;
        let strategy = execution::ExecutionStrategy::from_script_tool(enabled);
        if default {
            request["op"] = json!("execution_default");
            request["payload"] = json!(strategy);
        } else {
            request["op"] = json!("strategy");
            request["payload"] = json!({"strategy":strategy});
        }
        Ok(())
    }

    fn supports_device_delivery(&self) -> bool {
        self.features.iter().any(|f| f == "device_delivery")
    }

    fn bind_native_offer(&self, request: &mut Value) {
        // Older owners reject unknown fields. They continue to accept ordinary
        // prompts and explicit commands without an Auto channel during upgrade.
        if request["native"].is_object() && self.features.iter().any(|f| f == "device_auto") {
            request["native"]["revision"] = json!(self.selection.revision);
            if !self.supports_device_delivery() {
                request["native"]["computer"] = json!(false);
            }
        } else if let Some(fields) = request.as_object_mut() {
            fields.remove("native");
        }
    }

    fn reviewed_instance(&self, payload: &Value) -> Result<u64> {
        let instance = self.selection.instance.context("会话已关闭")?;
        ensure!(
            payload["conflict_id"] == protocol::conflict_id(&self.generation, instance),
            "会话已切换，请重新检查冲突"
        );
        Ok(instance)
    }
}

pub struct Window(Mutex<Binding>, Mutex<Interactions>, bool);

// UI cards can outlive a transport, even while the next core has issued its
// first question with the same numeric ID. Expose window-local handles. The
// original request can only be recovered in the binding and actor that emitted
// it. Old handles expire closed and are never recycled during the UI lifetime.
#[derive(Default)]
struct Interactions {
    last: u64,
    handles: std::collections::BTreeMap<u64, (u64, u64)>,
}

impl Interactions {
    fn publish(&mut self, instance: u64, event: &mut Value) {
        for kind in [
            "ApprovalRequested",
            "ApprovalTimedOut",
            "QuestionAsked",
            "QuestionAnswered",
            "QuestionTimedOut",
        ] {
            let Some(request) = event.get_mut(kind).and_then(|v| v.get_mut("request_id")) else {
                continue;
            };
            let Some(number) = request.as_u64() else {
                continue;
            };
            let handle = self
                .handles
                .iter()
                .find_map(|(&key, &value)| (value == (instance, number)).then_some(key))
                .unwrap_or_else(|| {
                    self.last += 1;
                    if self.handles.len() >= 4096 {
                        self.handles.pop_first();
                    }
                    self.handles.insert(self.last, (instance, number));
                    self.last
                });
            *request = handle.into();
        }
    }

    fn resolve(&self, instance: Option<u64>, cmd: &mut Value) -> Result<()> {
        for key in [
            "ToolDecision",
            "ChildDecision",
            "ApproveSessionTool",
            "AnswerQuestion",
        ] {
            let Some(id) = cmd.get_mut(key).and_then(|v| v.get_mut("request_id")) else {
                continue;
            };
            let (target, request) = id
                .as_u64()
                .and_then(|h| self.handles.get(&h))
                .context("审批或提问已失效")?;
            ensure!(Some(*target) == instance, "会话已切换，请重新检查请求");
            *id = (*request).into();
        }
        Ok(())
    }
}
pub struct Events(BufReader<LocalStream>);

fn read(stream: &mut BufReader<impl Read>) -> Result<Value> {
    let mut bytes = Vec::new();
    stream
        .take(protocol::WINDOW_REPLY_LIMIT as u64)
        .read_until(b'\n', &mut bytes)?;
    if bytes.last() != Some(&b'\n') {
        match bytes.len() {
            0 => anyhow::bail!("Core closed the connection before sending a window response"),
            protocol::WINDOW_REPLY_LIMIT => {
                anyhow::bail!("Core window response exceeds the size limit")
            }
            n => anyhow::bail!("Core sent an incomplete window response ({n} bytes)"),
        }
    }
    Ok(serde_json::from_slice(&bytes)?)
}

/// Attached only after a write may have reached the service. An application
/// error containing similar words is still a definitive rejection.
#[derive(Debug)]
struct OutcomeUnknown;

impl std::fmt::Display for OutcomeUnknown {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("操作结果尚未确认，请先核对会话记录。")
    }
}

pub fn unconfirmed_command() -> Value {
    json!({"code":"outcome_unknown","message":OutcomeUnknown.to_string()})
}

pub fn command_error(error: anyhow::Error) -> Value {
    if error.is::<OutcomeUnknown>() {
        unconfirmed_command()
    } else {
        Value::String(error.to_string())
    }
}

fn check_reply(reply: &Value) -> Result<()> {
    if reply["code"] == "outcome_unknown" {
        return Err(anyhow::anyhow!("Incomplete command response").context(OutcomeUnknown));
    }
    if let Some(message) = reply["error"].as_str() {
        anyhow::bail!("{message}");
    }
    Ok(())
}

fn send(stream: &mut LocalStream, data: &Value) -> Result<()> {
    use protocol::{LINE_LIMIT, UPLOAD_CHUNK, UPLOAD_LIMIT};
    let mut bytes = serde_json::to_vec(data)?;
    // A preflight refusal is definitive. Only a broken connection after the
    // actual command begins delivery can leave its result unknown.
    ensure!(
        bytes.len() <= UPLOAD_LIMIT,
        "桌面请求超过 4 MiB，未发送。请拆分内容或使用文件附件。"
    );
    if bytes.len() < LINE_LIMIT {
        bytes.push(b'\n');
        return stream.write_all(&bytes).context(OutcomeUnknown);
    }

    writeln!(stream, "{}", json!({"op":"upload","size":bytes.len()}))?;
    let ack = read(&mut BufReader::new(&mut *stream)).context("暂时无法连接，本次未发送。")?;
    if let Some(error) = ack["error"].as_str() {
        anyhow::bail!("{error}");
    }
    ensure!(ack["ready"] == true, "内容上传失败，本次未发送。");
    for chunk in bytes.chunks(UPLOAD_CHUNK) {
        stream.write_all(&(chunk.len() as u32).to_be_bytes())?;
        stream.write_all(chunk).context(OutcomeUnknown)?;
    }
    Ok(())
}

fn join(
    new_window: bool,
    select: Option<&Selection>,
    initial: Option<&Path>,
    mut stream: LocalStream,
) -> Result<(Binding, Events)> {
    stream.set_read_timeout(Some(Duration::from_secs(30)))?;
    let selected = select.filter(|s| !s.root.as_os_str().is_empty());
    send(
        &mut stream,
        &json!({"op":"join","new_window":new_window,"resume":select.is_some(),
        "root":selected.map(|s|s.root.as_path()).or(initial),"id":selected.map(|s|s.active)}),
    )?;
    let mut events = BufReader::new(stream);
    let mut reply = read(&mut events)?;
    if let Some(e) = reply["error"].as_str() {
        anyhow::bail!("{e}")
    }
    let binding = serde_json::from_value(reply["result"].take())?;
    events.get_ref().set_read_timeout(None)?;
    Ok((binding, Events(events)))
}

impl Window {
    pub fn connect(new_window: bool) -> Result<(Arc<Self>, Events)> {
        Self::connect_to(new_window, None, false)
    }

    pub fn connect_to(
        new_window: bool,
        root: Option<&Path>,
        stable: bool,
    ) -> Result<(Arc<Self>, Events)> {
        let path = root.map(Path::canonicalize).transpose()?;
        ensure!(
            !stable || path.is_some(),
            "Stable connections need an explicit workspace"
        );
        let (binding, events) = join(
            new_window,
            None,
            path.as_deref(),
            managed::open_window(stable)?,
        )?;
        Ok((
            Arc::new(Self(Mutex::new(binding), Mutex::default(), stable)),
            events,
        ))
    }

    /// A deliberate stop permits passive reattachment if another client
    /// restarts Core, but this window must not immediately relaunch it.
    pub fn set_stopped(&self, stopped: bool) {
        self.0.lock().unwrap().stopped = stopped;
    }
    pub fn reconnect(&self) -> Result<Events> {
        let (selection, stopped) = {
            let state = self.0.lock().unwrap();
            (state.selection.clone(), state.stopped)
        };
        let stream = if stopped {
            managed::window_ticket(None, self.2)?
        } else {
            managed::open_window(self.2)?
        };
        let (binding, events) = join(false, Some(&selection), None, stream)?;
        let mut state = self.0.lock().unwrap();
        self.1.lock().unwrap().handles.clear();
        *state = binding;
        Ok(events)
    }

    pub fn scope_interaction(&self, envelope: &mut Value) {
        if let Some(instance) = envelope["instance"].as_u64() {
            self.1
                .lock()
                .unwrap()
                .publish(instance, &mut envelope["event"]);
        }
    }

    pub fn selection(&self) -> Selection {
        self.0.lock().unwrap().selection.clone()
    }

    pub fn root(&self) -> Result<PathBuf, String> {
        let current = self.selection();
        if current.root.as_os_str().is_empty() {
            return Err("没有打开的工作区".into());
        }
        Ok(current.root)
    }

    /// Older owners cannot verify a specific claim or stage a visual reply.
    /// Keep browser and ordinary chat available during a mixed-build upgrade.
    pub fn supports_device_delivery(&self) -> bool {
        self.0
            .lock()
            .is_ok_and(|binding| binding.supports_device_delivery())
    }

    /// One socket per device turn. A fresh owner, a stale navigation revision
    /// or a lost event connection must disarm it, never redirect it.
    pub fn device(
        &self,
        root: &Path,
        id: i64,
        text: &str,
        key: &str,
        retry: bool,
    ) -> Result<(Value, Option<Desktop>)> {
        let (mut reply, device, _) = self.device_exchange(
            json!({"op":"device","root":root,"id":id,"text":text,"request_id":key,"retry":retry}),
        )?;
        Ok((
            reply["receipt"].take(),
            (reply["attached"] == true).then_some(device),
        ))
    }

    /// Attach once to the first authorized Auto call. The ticket is received
    /// over this window's private event connection, never from a renderer.
    pub fn attach_device(&self, ticket: &str) -> Result<(Selection, Desktop)> {
        let (result, device, selection) =
            self.device_exchange(json!({"op":"attach_device","ticket":ticket}))?;
        ensure!(result == true, "Device attachment refused");
        Ok((selection, device))
    }

    fn device_exchange(&self, mut request: Value) -> Result<(Value, Desktop, Selection)> {
        let (window, generation, selected) = {
            let state = self.0.lock().unwrap();
            (
                state.window.clone(),
                state.generation.clone(),
                state.selection.clone(),
            )
        };
        ensure!(
            selected.instance.is_some()
                && !selected.editor_active
                && (request["op"] != "device"
                    || (request["id"] == selected.active
                        && request["root"]
                            .as_str()
                            .is_some_and(|p| Path::new(p) == selected.root))),
            "会话已切换，请核对当前会话后再操作。"
        );
        request["window"] = json!(window);
        request["instance"] = json!(selected.instance);
        request["revision"] = json!(selected.revision);
        let stream = managed::window_ticket(Some(&generation), self.2)
            .context("暂时无法连接，请稍后再试。")?;
        stream.set_read_timeout(Some(Duration::from_secs(5)))?;
        stream.set_write_timeout(Some(Duration::from_secs(2)))?;
        let mut stream = stream;
        send(&mut stream, &request)?;
        let mut device = Desktop {
            stream: BufReader::new(stream),
            workspace: None,
            stable: false,
            disconnected: false,
        };
        let mut frame = read(&mut device.stream).context(OutcomeUnknown)?;
        check_reply(&frame)?;
        let reply = frame.get_mut("result").context(OutcomeUnknown)?;
        let state = self.0.lock().unwrap();
        if state.window != window || state.selection.revision != selected.revision {
            return Err(
                anyhow::anyhow!("Device target changed after submission").context(OutcomeUnknown)
            );
        }
        device
            .stream
            .get_ref()
            .set_read_timeout(Some(Duration::from_secs(1)))
            .context(OutcomeUnknown)?;
        Ok((reply.take(), device, selected))
    }

    pub fn session(
        &self,
        op: &str,
        id: Option<i64>,
        path: Option<&str>,
        payload: Option<Value>,
    ) -> Result<Value, String> {
        self.call(json!({"op":op,"id":id,"path":path,"payload":payload}))
    }

    pub fn call(&self, request: Value) -> Result<Value, String> {
        self.exchange(request).map_err(|e| e.to_string())
    }

    pub fn call_command(&self, request: Value) -> Result<Value, Value> {
        self.exchange(request).map_err(command_error)
    }

    fn exchange(&self, mut request: Value) -> Result<Value> {
        let interactions = request["op"] == "active_children";
        let (window, generation) = {
            let state = self.0.lock().unwrap();
            state.bind_script_tool(&mut request)?;
            if matches!(
                request["op"].as_str(),
                Some(
                    "command"
                        | "execution"
                        | "strategy"
                        | "script_tool"
                        | "resolve"
                        | "set_fast_mode"
                        | "set_orch"
                        | "device_image"
                )
            ) {
                request["instance"] = json!(state.selection.instance);
                if request["op"] == "command" {
                    state.bind_native_offer(&mut request);
                    self.1
                        .lock()
                        .unwrap()
                        .resolve(state.selection.instance, &mut request["payload"])?;
                }
            }
            if (request["op"] == "open" && request["payload"]["discard_conflict"] == true)
                || (request["op"] == "fork" && request["payload"]["preserve_conflict"] == true)
            {
                request["instance"] = state.reviewed_instance(&request["payload"])?.into();
            }
            (state.window.clone(), state.generation.clone())
        };
        let mut stream = managed::window_ticket(Some(&generation), self.2)
            .context("暂时无法连接，请稍后再试。")?;
        stream.set_read_timeout(Some(Duration::from_secs(60)))?;
        send(
            &mut stream,
            &json!({"op":"call","window":window,"request":request}),
        )?;
        let mut reply = read(&mut BufReader::new(stream)).context(OutcomeUnknown)?;
        check_reply(&reply)?;
        let next: Selection =
            serde_json::from_value(reply["selection"].take()).context(OutcomeUnknown)?;
        let mut state = self.0.lock().unwrap();
        if state.window != window {
            return Err(anyhow::anyhow!("Window changed during submission").context(OutcomeUnknown));
        }
        if interactions {
            if let Some(instance) = reply["result"]["instance"].as_u64() {
                let mut handles = self.1.lock().unwrap();
                let result = &mut reply["result"];
                for field in ["parent_approval", "question"] {
                    handles.publish(instance, &mut result[field]);
                }
                if let Some(cards) = result["approvals"].as_array_mut() {
                    for event in cards {
                        handles.publish(instance, event);
                    }
                }
            }
        }
        if next.revision >= state.selection.revision {
            state.selection = next;
        }
        reply.get("result").context(OutcomeUnknown)?;
        Ok(reply["result"].take())
    }
}

impl Events {
    pub fn receive(&mut self) -> Result<Value> {
        read(&mut self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_reply_distinguishes_disconnect_truncation_and_size_limit() {
        let error = |data: &[u8]| read(&mut BufReader::new(data)).unwrap_err().to_string();
        assert!(error(b"").contains("before sending"));
        assert!(error(b"{}").contains("incomplete"));
        assert!(error(&vec![b' '; protocol::WINDOW_REPLY_LIMIT]).contains("limit"));
        assert_eq!(read(&mut BufReader::new(&b"{}\n"[..])).unwrap(), json!({}));
    }

    #[test]
    fn script_tool_writes_use_the_current_owners_wire_format() {
        let mut binding: Binding = serde_json::from_value(json!({
            "window":"w", "generation":"old",
            "selection":{"root":"root","active":1,"editor_active":false,"instance":7}
        }))
        .unwrap();
        for (enabled, strategy) in [(true, "code_mode"), (false, "react")] {
            for (current, legacy) in [
                (
                    json!({"op":"script_tool","id":1,"path":"root","payload":{"enabled":enabled}}),
                    json!({"op":"strategy","id":1,"path":"root","payload":{"strategy":strategy}}),
                ),
                (
                    json!({"op":"script_tool_default","payload":enabled}),
                    json!({"op":"execution_default","payload":strategy}),
                ),
            ] {
                binding.features.clear();
                let mut request = current.clone();
                binding.bind_script_tool(&mut request).unwrap();
                assert_eq!(request, legacy);
                binding.features = protocol::FEATURES.iter().map(|s| s.to_string()).collect();
                let mut request = current.clone();
                binding.bind_script_tool(&mut request).unwrap();
                assert_eq!(request, current);
            }
        }
    }

    #[test]
    fn only_a_supporting_owner_receives_the_window_offer() {
        let mut binding: Binding = serde_json::from_value(json!({
            "window":"w", "generation":"old",
            "selection":{"root":"root","active":1,"editor_active":false,"instance":7,"revision":11}
        }))
        .unwrap();
        let command = json!({"op":"command","native":{"browser":true,"computer":false}});
        let mut request = command.clone();
        binding.bind_native_offer(&mut request);
        assert_eq!(request, json!({"op":"command"}));
        binding.features.push("device_auto".into());
        let mut both = json!({"op":"command","native":{"browser":true,"computer":true}});
        binding.bind_native_offer(&mut both);
        assert_eq!(both["native"]["computer"], false);
        assert_eq!(both["native"]["browser"], true);
        binding.features.push("device_delivery".into());
        both["native"]["computer"] = json!(true);
        binding.bind_native_offer(&mut both);
        assert_eq!(both["native"]["computer"], true);
        let mut request = command;
        binding.bind_native_offer(&mut request);
        assert_eq!(
            request["native"],
            json!({"browser":true,"computer":false,"revision":11})
        );
    }

    #[test]
    fn command_delivery_uses_transport_state_and_preserves_application_errors() {
        let failure = anyhow::anyhow!("unexpected EOF").context(OutcomeUnknown);
        assert_eq!(command_error(failure)["code"], "outcome_unknown");
        let incomplete =
            check_reply(&json!({"code":"outcome_unknown","error":"too large"})).unwrap_err();
        assert!(incomplete.is::<OutcomeUnknown>());
        let text = "Result unknown: a message from the provider";
        assert_eq!(command_error(anyhow::anyhow!(text)), text);
    }

    #[test]
    fn update_dialog_shows_only_actionable_blockers() {
        assert!(can_drain_in_background(&json!({"reason":"saving turn"})));
        assert!(!can_drain_in_background(
            &json!({"reason":"history conflict"})
        ));
        assert!(!can_drain_in_background(&json!({"reason":"approval"})));
        let global = json!({"reason":"semantic model load"});
        assert_eq!(update_blocker(&global), "请等待语义模型加载完成或取消下载");
        let session = json!({"root":"/private/projects/demo","session":7,"reason":"approval"});
        assert_eq!(update_blocker(&session), "demo · 会话 7 正在等待审批");
        let other = json!({"session":0,"reason":"unrecognized internal details"});
        assert_eq!(update_blocker(&other), "仍有任务未完成");
        let raw = anyhow::anyhow!("Core connection lost");
        assert!(!update_message(&raw).contains("Core"));
        let error = raw.context(UpdateNotice("请稍后重试".into()));
        assert_eq!(update_message(&error), "请稍后重试");
        assert!(format!("{error:#}").contains("Core connection lost"));
    }

    #[test]
    fn conflict_card_cannot_discard_a_reused_instance_after_reconnect() {
        let mut binding: Binding = serde_json::from_value(json!({
            "window":"w", "generation":"old",
            "selection":{"root":"root","active":1,"editor_active":false,"instance":7}
        }))
        .unwrap();
        let payload = json!({"discard_conflict":true, "conflict_id":"old:7"});
        assert_eq!(binding.reviewed_instance(&payload).unwrap(), 7);
        assert!(binding.reviewed_instance(&json!({})).is_err());
        binding.generation = "new".into();
        assert!(binding.reviewed_instance(&payload).is_err());
        binding.selection.instance = None;
        assert!(binding.reviewed_instance(&payload).is_err());
    }

    #[test]
    fn approval_cards_never_resolve_in_a_reused_instance_after_reconnect() {
        let mut handles = Interactions::default();
        let mut event = json!({"ApprovalRequested":{"request_id":41}});
        handles.publish(7, &mut event);
        let id = event["ApprovalRequested"]["request_id"].clone();
        let cmd = json!({"ToolDecision":{"request_id":id}});
        let mut resolved = cmd.clone();
        assert!(handles.resolve(Some(2), &mut resolved).is_err());
        handles.resolve(Some(7), &mut resolved).unwrap();
        assert_eq!(resolved["ToolDecision"]["request_id"], 41);
        handles.handles.clear();
        let mut next = json!({"ApprovalRequested":{"request_id":41}});
        handles.publish(7, &mut next);
        assert_ne!(next, event);
        assert!(handles.resolve(Some(7), &mut cmd.clone()).is_err());
    }
}

/// Hold startup, direct-launch and profile ownership across package replacement.
/// Every error path drops the locks. Waiting GUI windows can then reconnect.
#[must_use]
pub struct Maintenance {
    _owner: fs::File,
    _install: fs::File,
    _startup: fs::File,
}

/// Keep the wire's reason codes and diagnostic error chain out of the dialog.
#[derive(Debug)]
struct UpdateNotice(String);

impl std::fmt::Display for UpdateNotice {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}
impl std::error::Error for UpdateNotice {}

pub fn update_message(error: &anyhow::Error) -> &str {
    error
        .downcast_ref::<UpdateNotice>()
        .map(|notice| notice.0.as_str())
        .unwrap_or("暂时无法安装更新，请稍后重试。")
}

// Waiting with admission closed cannot resolve an interactive blocker.
// Abort promptly and leave active sessions available to finish normally.
fn can_drain_in_background(item: &Value) -> bool {
    matches!(
        item["reason"].as_str(),
        Some(
            "active request"
                | "saving turn"
                | "saving title"
                | "pending command or save"
                | "workspace busy"
        )
    )
}

fn update_blocker(item: &Value) -> String {
    let reason = match item["reason"].as_str().unwrap_or_default() {
        "semantic model load" => "请等待语义模型加载完成或取消下载",
        "unsaved settings" => "设置尚未保存",
        "history conflict" => "请先解决会话记录冲突",
        "pending queue" => "还有排队中的消息",
        "approval" => "正在等待审批",
        "question" => "正在等待回答",
        "delegate" => "子任务尚未完成",
        "background job" => "后台任务尚未结束",
        "execution view" => "请先处理待确认的文件变更",
        "saving turn" | "saving title" => "正在保存会话",
        "turn" => "正在回复",
        "workspace busy" | "workspace unavailable" => "工作区暂时不可用",
        _ => "仍有任务未完成",
    };
    let project = item["root"]
        .as_str()
        .and_then(|path| Path::new(path).file_name())
        .and_then(|name| name.to_str())
        .map(|name| format!("{name} · "))
        .unwrap_or_default();
    match item["session"].as_i64().filter(|id| *id > 0) {
        Some(id) => format!("{project}会话 {id} {reason}"),
        None => format!("{project}{reason}"),
    }
}

#[cfg(windows)]
impl Maintenance {
    /// The new process receives only the installation fence, with no pipe
    /// credentials or profile handles. Its exit releases the fence even when
    /// the GUI has already exited or the user cancels installation.
    pub fn launch_installer(&self, command: &std::process::Command) -> Result<()> {
        crate::windows::launch_with_fence(command, &self._install)
    }
}

impl Window {
    pub fn prepare_update(&self) -> Result<Maintenance> {
        use std::time::Instant;
        ensure!(!self.2, UpdateNotice("请从 Husk 主窗口安装更新。".into()));
        let dir = managed::storage()?;
        let startup = locks::lock_file(&dir, "startup.lock")?;
        fs2::FileExt::try_lock_exclusive(&startup)
            .context(UpdateNotice("Husk 正在启动或更新，请稍后重试。".into()))?;
        let install = locks::installation_file(&dir)?;
        fs2::FileExt::try_lock_exclusive(&install)
            .context(UpdateNotice("另一个窗口正在更新 Husk，请稍后重试。".into()))?;
        let generation = self.0.lock().unwrap().generation.clone();
        let lease = self.exchange(json!({"op":"upgrade_begin","payload":{"timeout_ms":35000}}))?;
        let ticket = lease["ticket"]
            .as_str()
            .context("Missing upgrade ticket")?
            .to_owned();
        let deadline = Instant::now() + Duration::from_secs(30);
        let commit = (|| -> Result<()> {
            loop {
                let status = self.exchange(json!({"op":"upgrade_status"}))?;
                ensure!(
                    status["phase"] == "draining",
                    UpdateNotice("本次更新已取消，请重试。".into())
                );
                let blocked = status["blockers"]
                    .as_array()
                    .context("Missing upgrade status")?;
                if blocked.is_empty() {
                    break;
                }
                let needs_input = blocked.iter().any(|item| !can_drain_in_background(item));
                if needs_input || Instant::now() >= deadline {
                    let detail = blocked
                        .iter()
                        .filter(|item| !needs_input || !can_drain_in_background(item))
                        .take(6)
                        .map(update_blocker)
                        .collect::<Vec<_>>()
                        .join("。");
                    anyhow::bail!(UpdateNotice(format!("暂时无法安装更新。{detail}。")));
                }
                std::thread::sleep(Duration::from_millis(200));
            }
            let reply =
                self.exchange(json!({"op":"upgrade_commit","payload":{"ticket":ticket}}))?;
            ensure!(
                reply["phase"] == "stopping",
                UpdateNotice("Husk 尚未退出，已停止安装。".into())
            );
            Ok(())
        })();
        if let Err(error) = commit {
            let _ = self.exchange(json!({"op":"upgrade_abort","payload":{"ticket":ticket}}));
            return Err(error);
        }
        let owner = locks::owner_file(&dir)?;
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            match fs2::FileExt::try_lock_exclusive(&owner) {
                Ok(()) => break,
                Err(e) if locks::locked(&e) && Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(60))
                }
                Err(e) => {
                    return Err(e).context(UpdateNotice(
                        "资料仍在使用，已停止安装。请稍后重试。".into(),
                    ))
                }
            }
        }
        let receipt = dir.join("config/retired.json");
        ensure!(
            receipt.symlink_metadata()?.is_file(),
            "Invalid core shutdown receipt"
        );
        let report: Value =
            serde_json::from_reader(husk_private_fs::read_file(&receipt)?.take(4096))?;
        ensure!(
            report["generation"] == generation && report["format"] == protocol::FORMAT,
            UpdateNotice("无法确认资料已保存，已停止安装。请检查会话后重试。".into())
        );
        Ok(Maintenance {
            _owner: owner,
            _install: install,
            _startup: startup,
        })
    }
}
