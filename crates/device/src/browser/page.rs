use super::*;
use std::sync::atomic::AtomicU64;
use tokio::sync::oneshot;

use husk_browser::{BrowserDriver, BrowserSession, Outcome, PageExecutor as Execute};
pub(super) static NEXT: AtomicU64 = AtomicU64::new(1);

#[derive(Default)]
pub(super) struct Page {
    pub(super) tabs: BrowserSession,
    mounted: Option<String>,
    revision: u64,
    covered: bool,
    refresh: bool,
    visible: Option<(String, String, Execute)>,
    task: Option<Task>,
    cursor_task: Option<u64>,
}

struct Task {
    id: u64,
    cancel: Option<Arc<AtomicBool>>,
    pending: Option<OpenIntent>,
    target: String,
    activity_status: Option<&'static str>,
}

struct OpenIntent {
    request: u64,
    reply: oneshot::Sender<()>,
}

pub struct PageTask(Arc<Slot>, u64, Arc<Binding>);

impl PageTask {
    pub(crate) fn active(&self) -> bool {
        self.0.page.lock().is_ok_and(|p| p.valid(self.1))
    }
}

impl Drop for PageTask {
    fn drop(&mut self) {
        self.2 .0.lock().unwrap().take();
        let mut page = self.0.page.lock().unwrap();
        if page.task.as_ref().is_some_and(|task| task.id == self.1) {
            page.clear_cursor();
            page.task = None;
            self.0.event("pageIdle", false);
            self.0.changed.notify_waiters();
        }
    }
}

pub fn begin_page_task(ctx: &impl ToolContext, root: &Path, id: i64) -> Option<PageTask> {
    if id <= 0 {
        return None;
    }
    start_task(ctx, root, id)
}

pub(super) fn start_task(ctx: &impl ToolContext, root: &Path, id: i64) -> Option<PageTask> {
    let binding = ctx.service::<Binding>()?;
    if !settings::agent_enabled() {
        return None;
    }
    let slot = lookup(root, id, true)?;
    let task = NEXT.fetch_add(1, Ordering::Relaxed);
    let mut page = slot.page.lock().unwrap();
    let target = page.tabs.active.clone();
    // Only the previous turn could have had a queued action before a hide.
    page.refresh = false;
    page.clear_cursor();
    page.task = Some(Task {
        id: task,
        pending: None,
        cancel: ctx.cancel_flag(),
        target,
        activity_status: None,
    });
    drop(page);
    *binding.0.lock().unwrap() = Some((slot.clone(), task));
    Some(PageTask(slot, task, binding))
}
impl Page {
    pub(super) fn clear_cursor(&mut self) {
        if let (Some(id), Some((_, _, run))) = (self.cursor_task.take(), &self.visible) {
            let (tx, _rx) = oneshot::channel();
            run(json!({"task":id, "step":{"action":"cursor_clear"}}), tx);
        }
    }

    pub(super) fn valid(&self, id: u64) -> bool {
        self.task.as_ref().is_some_and(|t| {
            t.id == id && !t.cancel.as_ref().is_some_and(|c| c.load(Ordering::Acquire))
        })
    }
    pub(super) fn switch(&mut self, agent: bool) {
        self.clear_cursor();
        self.mounted = None;
        self.visible = None;
        self.covered = false;
        self.refresh = false;
        self.revision += 1;
        if agent {
            if let Some(t) = self.task.as_mut() {
                t.target = self.tabs.active.clone();
                t.activity_status = None;
            }
        } else {
            self.task = None
        }
    }
    pub(super) fn popup_task(&self, source: &str) -> Result<Option<u64>, String> {
        if self.tabs.active != source {
            return Err("Popup source is no longer active".into());
        }
        if self.mounted.is_none() || self.covered {
            return Err("Popup source is hidden".into());
        }
        if self.visible.is_none() {
            return Err("Popup source executor is detached".into());
        }
        Ok(self
            .task
            .as_ref()
            .map(|t| t.id)
            .filter(|id| self.ready(*id)))
    }
    pub(super) fn require_observation(&mut self) {
        self.refresh = true;
    }
    pub(super) fn detached(&self) -> bool {
        self.mounted.is_none() && self.refresh
    }
    pub(super) fn ready(&self, id: u64) -> bool {
        self.valid(id)
            && self.visible.is_some()
            && !self.covered
            && self
                .task
                .as_ref()
                .is_some_and(|t| t.target == self.tabs.active)
            && self.tabs.current().is_some_and(|t| !t.loading)
    }
    pub(super) fn mounted(&self, label: &str) -> bool {
        self.mounted.as_deref() == Some(label)
    }
    pub(super) fn current_activity(&self) -> Option<(&'static str, u64)> {
        let task = self.task.as_ref()?;
        if !self.valid(task.id) {
            return None;
        }
        task.activity_status.map(|status| (status, task.id))
    }
    pub(super) fn active_status(&self, id: u64) -> &'static str {
        if self.mounted.is_none() {
            "hidden"
        } else if self.covered {
            "covered"
        } else if self.ready(id) {
            "ready"
        } else {
            "loading"
        }
    }
}
impl Slot {
    pub fn cover_page(&self, label: &str) {
        let mut p = self.page.lock().unwrap();
        if p.mounted(label) {
            p.clear_cursor();
            p.covered = true;
            p.refresh = true;
            p.revision += 1;
        }
    }
    pub fn mount(&self, label: &str) -> Result<(), String> {
        let mut p = self.page.lock().unwrap();
        if p.tabs.active.is_empty() || !label.ends_with(&p.tabs.active) {
            return Err("当前标签已切换".into());
        }
        p.mounted = Some(label.to_owned());
        p.covered = false;
        Ok(())
    }
    pub fn workspace(&self) -> &Path {
        &self.root
    }

    pub fn show_page(&self, label: String, origin: String, execute: Execute) {
        let mut page = self.page.lock().unwrap();
        if !page.mounted(&label) {
            return;
        }
        page.visible = Some((label, origin, execute));
        self.changed.notify_waiters();
    }

    pub fn hide_page(&self, label: &str) {
        let mut page = self.page.lock().unwrap();
        if page.mounted(label) {
            // Layout and visibility changes may temporarily detach the very same
            // webview. Drop the executor, never retarget a pending action.
            page.clear_cursor();
            page.mounted = None;
            page.visible = None;
            page.covered = false;
            page.refresh = true;
            page.revision += 1;
            if let Some(task) = page.task.as_mut() {
                task.activity_status = None;
            }
            self.event("pageIdle", false);
            self.changed.notify_waiters();
        }
    }

    pub fn page_navigating(&self, label: &str) {
        let mut p = self.page.lock().unwrap();
        if !p.mounted(label) {
            return;
        }
        p.revision += 1;
        // The document changed, but the turn and the selected WebView did not.
        // The new main document installs fresh refs and its own origin guard.
        p.clear_cursor();
        p.visible = None;
        self.changed.notify_waiters();
    }

    pub fn cancel_task(&self) {
        let mut page = self.page.lock().unwrap();
        if page.task.take().is_some() {
            page.clear_cursor();
            self.event("pageIdle", false);
            self.changed.notify_waiters();
        }
    }

    pub fn stop_task(&self, id: u64) -> Result<(), String> {
        let mut page = self.page.lock().unwrap();
        if !page.valid(id) {
            return Err("该网页操作已结束".into());
        }
        page.clear_cursor();
        page.task = None;
        self.event("pageIdle", false);
        self.changed.notify_waiters();
        Ok(())
    }

    pub(super) fn activity(&self, id: u64, status: &str) {
        let recorded = match status {
            "pageActive" => Some("pageActive"),
            "pagePaused" => Some("pagePaused"),
            "pagePrivate" => Some("pagePrivate"),
            _ => None,
        };
        if let Ok(mut page) = self.page.lock() {
            if let Some(task) = page.task.as_mut().filter(|t| t.id == id) {
                task.activity_status = recorded;
            }
        }
        if let Some(h) = SERVICE.get() {
            (h.listener)(json!({"root":self.root,"id":self.id,"status":status,"task":id}))
        }
    }

    pub(super) fn check_task(&self, id: u64) -> Result<(), String> {
        let page = self.page.lock().unwrap();
        if settings::agent_enabled() && page.valid(id) {
            Ok(())
        } else {
            Err("Browser task stopped. Check the last action before continuing.".into())
        }
    }
}
#[async_trait::async_trait]
impl BrowserDriver for Slot {
    fn activity(&self, id: u64, status: &str) {
        Slot::activity(self, id, status)
    }
    async fn invoke_step(&self, id: u64, step: &Value) -> Result<Value, String> {
        let revision = self.page.lock().unwrap().revision;
        let config = SERVICE.get().map(|h| h.settings.read().unwrap().clone());
        if let Some(config) = config.filter(|c| {
            !c.disable_cursor
                && step.get("target").is_some()
                && matches!(
                    step["action"].as_str(),
                    Some(
                        "click"
                            | "press"
                            | "submit"
                            | "fill"
                            | "hover"
                            | "drag_start"
                            | "select"
                            | "scroll"
                            | "upload_check"
                            | "download"
                    )
                )
        }) {
            // Only the host can dispatch the action after the preview, never a page timer.
            let preview = json!({
                "action":"highlight", "kind":step["action"], "target":step["target"],
                "smooth":!config.disable_smooth, "clickFeedback":!config.disable_click_feedback
            });
            let reply = self.page_step(id, &preview, revision).await?;
            if reply["interrupted"] == true || reply["wait"].is_string() {
                return Ok(reply);
            }
            if reply["highlighted"] == true && !config.disable_smooth {
                let delay = if reply["moving"] == true { 450 } else { 150 };
                tokio::time::sleep(Duration::from_millis(delay)).await;
            }
        }
        self.page_step(id, step, revision).await
    }
}
impl Slot {
    // Retry only the observation while the next document mounts. User input,
    // a covered tab or a stopped task ends this attempt immediately.
    async fn observe_after_navigation(&self, id: u64, receipt: &mut Value) -> Option<()> {
        let read = json!({"action":"read","waitForPage":true});
        loop {
            let revision = self.page.lock().unwrap().revision;
            let data = self.page_step(id, &read, revision).await.ok()?;
            if data["wait"] == "load" {
                tokio::time::sleep(Duration::from_millis(60)).await;
                continue;
            }
            let text = data["result"].as_str().filter(|s| s.len() <= 65536)?;
            let mut page = self.page.lock().unwrap();
            if !page.ready(id) || page.covered || page.revision != revision {
                return None;
            }
            receipt["tab"] = json!(page.tabs.current()?.reference);
            receipt["snapshot"] = parsed(text);
            page.refresh = false;
            return Some(());
        }
    }

    async fn page_step(&self, id: u64, step: &Value, revision: u64) -> Result<Value, String> {
        self.check_task(id)?;
        let run = {
            let mut page = self.page.lock().unwrap();
            if step["waitForPage"] == true && (page.revision != revision || !page.ready(id)) {
                return Ok(json!({"wait":"load"}));
            }
            if page.covered {
                return Ok(json!({"wait":"user"}));
            }
            if page.refresh && step["waitForPage"] != true && step["action"] != "read" {
                return Ok(json!({"interrupted":true}));
            }
            if page.revision != revision || !page.ready(id) {
                return Err("Wait for the page to load, then take a fresh snapshot.".into());
            }
            if matches!(step["action"].as_str(), Some("highlight" | "drag_start")) {
                page.cursor_task = Some(id);
            }
            page.visible.as_ref().unwrap().2.clone()
        };
        let (tx, rx) = oneshot::channel();
        run(json!({"task":id,"step":step}), tx);
        let reply = tokio::time::timeout(Duration::from_secs(10), rx)
            .await
            .ok()
            .and_then(Result::ok);
        if self.check_task(id).is_err() || self.page.lock().unwrap().revision != revision {
            if step["waitForPage"] == true {
                self.check_task(id)?;
                return Ok(json!({"wait":"load"}));
            }
            // On detachment retain only dispatch confirmation, never stale page contents.
            match step["action"].as_str() {
                Some("click")
                    if matches!(&reply, Some(Ok(data)) if data["clickDispatched"] == true
                    && data["result"].is_string() && data.get("error").is_none()) =>
                {
                    return Ok(json!({"clickDispatched":true,"pageChanged":true}));
                }
                Some("press" | "submit")
                    if matches!(&reply, Some(Ok(data)) if data["actionDispatched"] == true
                    && data["result"].is_string() && data.get("error").is_none()) =>
                {
                    return Ok(json!({"actionDispatched":true,"pageChanged":true}));
                }
                Some("capture_check" | "capture") => {
                    return Err("Page or permissions changed. Screenshot canceled.".into());
                }
                Some("highlight") => {
                    return Err("Page or permissions changed. Action not dispatched.".into())
                }
                _ => (),
            }
            return Err(
                "outcome_unknown: Page or permissions changed. Do not retry automatically.".into(),
            );
        }
        let data = reply.ok_or(
            "outcome_unknown: No response from the page. Verify the result before retrying.",
        )??;
        if let Some(msg) = data["error"].as_str() {
            return Err(msg.chars().take(200).collect());
        }
        Ok(data)
    }
}

fn parsed(text: &str) -> Value {
    serde_json::from_str(text).unwrap_or_else(|_| json!(text))
}
impl Slot {
    async fn navigate(&self, id: u64, step: &Value) -> Result<ToolResult, String> {
        let (run, document) = {
            let page = self.page.lock().unwrap();
            if !page.ready(id) {
                return Err("Page changed. Take a fresh snapshot.".into());
            }
            let (label, _, run) = page.visible.as_ref().unwrap().clone();
            let document = page.tabs.current().unwrap().document;
            debug_assert!(page.mounted(&label));
            (run, document)
        };
        let (tx, rx) = oneshot::channel();
        run(
            json!({"step":{"action":"goto","kind":step["kind"],"url":step["url"]}}),
            tx,
        );
        tokio::time::timeout(Duration::from_secs(5), rx)
            .await
            .map_err(|_| "outcome_unknown")?
            .map_err(|_| "outcome_unknown")??;
        self.await_mount(id, Some(document)).await
    }
    // Ask the active desktop shell before allocating a tab. A delayed event
    // cannot change the selection once its requesting turn has gone away.
    async fn request_open(&self, id: u64) -> Result<(), String> {
        let request = NEXT.fetch_add(1, Ordering::Relaxed);
        let (reply, rx) = oneshot::channel();
        {
            let mut p = self.page.lock().unwrap();
            if !p.valid(id) {
                return Err("Browser task canceled".into());
            }
            p.task.as_mut().unwrap().pending = Some(OpenIntent { request, reply });
        }
        let hub = SERVICE.get().ok_or("Browser is not initialized")?;
        (hub.listener)(
            json!({"root":self.root,"id":self.id,"status":"pageIntent","request":request}),
        );
        tokio::time::timeout(Duration::from_secs(5), rx)
            .await
            .map_err(|_| "not_ready: The conversation sidebar did not respond")?
            .map_err(|_| "Browser request canceled".into())
    }
    pub fn accept_open(&self, request: u64) -> Result<(), String> {
        let mut p = self.page.lock().unwrap();
        let valid = p.task.as_ref().is_some_and(|t| {
            p.valid(t.id) && t.pending.as_ref().is_some_and(|v| v.request == request)
        });
        if !valid {
            return Err("网页请求已过期".into());
        }
        let pending = p.task.as_mut().unwrap().pending.take().unwrap();
        pending.reply.send(()).map_err(|_| "网页请求已过期".into())
    }
    async fn capture_screenshot(
        &self,
        id: u64,
        target: Option<&str>,
    ) -> Result<ToolResult, String> {
        let check = json!({"action":"capture_check","target":target});
        let revision = self.page.lock().unwrap().revision;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
        let before = loop {
            let state = tokio::time::timeout_at(deadline, self.page_step(id, &check, revision))
                .await
                .map_err(|_| "Timed out checking screenshot readiness")??;
            match state["wait"].as_str() {
                Some("private") => {
                    return Err(
                        "Cannot capture sensitive input. Wait for the user to leave the field."
                            .into(),
                    )
                }
                Some(reason @ ("user" | "load")) => {
                    if tokio::time::Instant::now() + Duration::from_millis(150) >= deadline {
                        return Err(if reason == "user" {
                            "Wait for the user to finish typing or dragging before capturing."
                        } else {
                            "Wait for the page to finish loading before capturing."
                        }
                        .into());
                    }
                    tokio::time::sleep(Duration::from_millis(150)).await;
                }
                Some(_) => return Err("Could not verify screenshot readiness".into()),
                None if state["interrupted"] == true => {
                    return Err("Page changed. Take a fresh snapshot before capturing.".into());
                }
                None => break state,
            }
        };
        let stamp = before["stamp"]
            .as_str()
            .ok_or("Missing viewport identifier")?;
        if target.is_some() != before["rect"].is_array() {
            return Err("Invalid screenshot target bounds".into());
        }
        let image = self
            .page_step(id, &json!({"action":"capture"}), revision)
            .await?;
        let after = self.page_step(id, &check, revision).await?;
        if after["stamp"] != stamp
            || before["rect"] != after["rect"]
            || after["wait"].is_string()
            || after["interrupted"] == true
        {
            return Err("Page changed. Screenshot discarded.".into());
        }
        self.check_task(id)?;
        let path = files::image(&self.root, &image, before.get("rect"))?;
        let ws = self
            .root
            .canonicalize()
            .unwrap_or_else(|_| self.root.clone());
        let rel = path
            .strip_prefix(&ws)
            .or_else(|_| path.strip_prefix(&self.root))
            .map_err(|_| "Workspace changed")?;
        let mut result = ToolResult::text(json!({"viewport":stamp,"path":rel}).to_string());
        result.ui_type = Some("screenshot");
        result.images.push(
            agent_llm_core::types::ImageRef::for_path(path).ok_or("Unsupported image format")?,
        );
        Ok(result)
    }

    pub(super) async fn dispatch(
        &self,
        id: u64,
        name: &str,
        args: Value,
    ) -> Result<ToolResult, String> {
        if !settings::agent_enabled() || self.retired.load(Ordering::Acquire) {
            return Err("Browser control is disabled".into());
        }
        let _guard = self
            .page_action
            .try_lock()
            .map_err(|_| "Browser busy. Take a fresh snapshot before acting.")?;
        if !self.page.lock().unwrap().valid(id) {
            return Err("Browser task stopped for this turn. Do not retry.".into());
        }
        if name == "browser_tabs" && args["action"].as_str().unwrap_or("list") == "list" {
            return self.agent_tabs(id, &args).await;
        }
        if name == "browser_open" {
            let url = husk_browser::web_url(&args)?;
            self.request_open(id).await?;
            self.change_tabs("open", "", url, args["newTab"] == true, Some(id))
                .map_err(|_| "Could not open the requested tab")?;
            return self.await_mount(id, None).await;
        }
        if name == "browser_wait" {
            if self
                .page
                .lock()
                .unwrap()
                .tabs
                .current()
                .is_none_or(|t| t.url.is_empty())
            {
                return Err("No page to wait for. Use browser_open with the requested URL.".into());
            }
            let mut steps = husk_browser::steps(name, &args)?;
            let timeout = steps[0]["timeoutMs"].as_u64().unwrap_or(10000);
            steps[0]["waitForPage"] = json!(true);
            self.activity(id, "pageActive");
            let result = tokio::time::timeout(
                Duration::from_millis(timeout),
                husk_browser::execute(self, id, steps),
            )
            .await
            .map_err(|_| "Timed out waiting for the page")??;
            let Outcome::Text(text) = result else {
                return Err("Invalid browser wait response".into());
            };
            return Ok(ToolResult::text(text));
        }
        let (covered, loading) = {
            let p = self.page.lock().unwrap();
            (
                p.covered,
                p.mounted.is_some() && p.tabs.current().is_some_and(|t| t.loading),
            )
        };
        if covered || loading {
            tokio::time::timeout(Duration::from_secs(20), self.await_mount(id, None))
                .await
                .map_err(|_| "Timed out waiting for the page to load")??;
        }
        if !self.page.lock().unwrap().ready(id) {
            return Err(
                "No visible page. Ask the user to show the original page, or use browser_open for a URL they requested. Do not retry against a hidden page.".into(),
            );
        }
        self.activity(id, "pageActive");
        let refresh = std::mem::take(&mut self.page.lock().unwrap().refresh);
        if refresh && !matches!(name, "browser_snapshot" | "browser_find") {
            let Outcome::Text(read) =
                husk_browser::execute(self, id, vec![json!({"action":"read"})]).await?
            else {
                return Err("Invalid page observation".into());
            };
            return Ok(ToolResult::text(json!({"status":"interrupted","reason":"page_covered","completedSteps":0,"snapshot":parsed(&read)}).to_string()));
        }
        if name == "browser_tabs" {
            return self.agent_tabs(id, &args).await;
        }
        if name == "browser_screenshot" {
            let target = args
                .get("ref")
                .map(|v| {
                    v.as_str()
                        .filter(|r| r.starts_with("@r") && r.len() <= 64)
                        .ok_or("Invalid screenshot reference")
                })
                .transpose()?;
            return self.capture_screenshot(id, target).await;
        }
        let observe = if name == "browser_act" {
            husk_browser::observe_mode(&args)?
        } else {
            "none"
        };
        let mut steps = husk_browser::steps(name, &args)?;
        if name == "browser_upload" {
            let file = args["attachment"].as_str().ok_or("Missing attachment")?;
            let info = self
                .invoke_step(
                    id,
                    &json!({"action":"upload_check","target":steps[0]["target"]}),
                )
                .await?;
            steps[0]["stamp"] = json!(info["stamp"]
                .as_str()
                .ok_or("Select the file input again.")?);
            let bytes = files::upload(&self.root, file)?;
            steps[0]["filename"] = json!(file);
            steps[0]["data"] = json!(bytes);
        }
        let count = steps.len() - usize::from(name == "browser_act" && observe == "snapshot");
        let action_revision = self.page.lock().unwrap().revision;
        let (outcome, trace) = if name == "browser_act" {
            husk_browser::execute_batch(self, id, steps).await?
        } else {
            (husk_browser::execute(self, id, steps).await?, Vec::new())
        };
        let mut result = match outcome {
            Outcome::Text(text) => ToolResult::text(text),
            Outcome::Navigate(step) => return self.navigate(id, &step).await,
            Outcome::Download(bytes) => {
                self.check_task(id)?;
                return files::download(&self.root, &bytes);
            }
            Outcome::ActionInterrupted {
                action,
                completed,
                discarded,
            } => {
                let mut receipt = json!({
                    "status":"interrupted", "reason":format!("page_changed_after_{action}"),
                    "completedSteps":completed, "discardedSteps":discarded,
                    "steps": trace,
                    "actionDispatched":true,
                    "result":"Action dispatched. Verify the result. Do not resubmit."
                });
                if action == "click" {
                    receipt["clickDispatched"] = json!(true);
                }
                if tokio::time::timeout(
                    Duration::from_millis(900),
                    self.observe_after_navigation(id, &mut receipt),
                )
                .await
                .ok()
                .flatten()
                .is_none()
                {
                    receipt["next"] = json!("Use browser_wait for load, then browser_snapshot. Do not repeat the action.");
                }
                return Ok(ToolResult::text(receipt.to_string()));
            }
        };
        if name == "browser_act" {
            let mut body = parsed(&result.content);
            let interrupted = body["status"] == "interrupted";
            let mut payload = if interrupted {
                body["steps"] = json!(trace);
                body
            } else {
                json!({"completedSteps":count,"steps":trace,"result":body})
            };
            let capture = !interrupted && observe == "screenshot";
            let shot = if !capture {
                None
            } else if self.page.lock().unwrap().revision == action_revision {
                Some(self.capture_screenshot(id, None).await)
            } else {
                Some(Err("Page changed before capture".into()))
            };
            let page = self.page.lock().unwrap();
            let changed = !page.ready(id) || (capture && page.revision != action_revision);
            if changed || matches!(shot, Some(Err(_))) {
                // Keep the action receipt even if the observation is stale or unavailable.
                let error = shot
                    .and_then(Result::err)
                    .unwrap_or_else(|| "Page changed during observation".into());
                payload.as_object_mut().unwrap().remove("result");
                payload.as_object_mut().unwrap().remove("snapshot");
                payload["status"] = json!("interrupted");
                if !interrupted {
                    payload["reason"] = json!("observation_failed");
                    payload["discardedSteps"] = json!(0);
                }
                payload[if capture {
                    "screenshotError"
                } else {
                    "observationError"
                }] = json!(error);
            } else {
                if let Some(Ok(shot)) = shot {
                    payload["screenshot"] = parsed(&shot.content);
                    result.images.extend(shot.images);
                    result.ui_type = shot.ui_type;
                }
                payload["tab"] = json!(page.tabs.current().unwrap().reference);
            }
            if payload["status"] == "interrupted" {
                let sent = |actions: &[&str]| {
                    trace
                        .iter()
                        .any(|s| s.status == "ok" && actions.contains(&s.action.as_str()))
                };
                if sent(&[
                    "click", "press", "submit", "fill", "select", "drag", "scroll", "hover",
                ]) {
                    payload["actionDispatched"] = json!(true);
                    payload["clickDispatched"] = json!(sent(&["click"]));
                    payload["next"] =
                        json!("Verify with a fresh snapshot. Do not repeat the actions.");
                }
            }
            result.content = payload.to_string();
            return Ok(result);
        }
        if matches!(
            name,
            "browser_snapshot" | "browser_find" | "browser_extract"
        ) {
            let mut value = parsed(&result.content);
            if value.is_object() {
                let p = self.page.lock().unwrap();
                if !p.ready(id) {
                    return Err("Page changed. Take a fresh snapshot.".into());
                }
                let tab = p.tabs.current().unwrap();
                value["tab"] = json!(tab.reference);
                result.content = value.to_string();
            }
        }
        Ok(result)
    }
}
