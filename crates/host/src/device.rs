//! A native connection belongs to one foreground window and one turn.
//! The core only publishes tool requests. Native drivers live in the GUI.
mod permission;
mod transfer;
use agent_kernel::tools::{
    registry::{ToolError, ToolSpec},
    ToolCtx, ToolRegistry, ToolResult,
};
use futures::FutureExt;
use husk_device::allowed;
pub use husk_device::{target, NativeTurn, Output};
use permission::InputGrant;
use serde_json::{json, Value};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex, OnceLock,
};
use tokio::sync::oneshot;
pub use transfer::clean_observations;

#[derive(Debug)]
struct Pending {
    request: Value,
    input: Option<InputGrant>,
    claimed: bool,
    last_seen: tokio::time::Instant,
    reply: oneshot::Sender<Result<ToolResult, String>>,
    // The buffer leaves the slot during validation, but its sender stays
    // revocable until the result and any preview are ready to publish.
    buffer: Option<transfer::Buffer>,
}

/// Installed only by the Core for an interactive window. Reading the tool
/// catalog must not occupy a driver. Activation follows review and checkpoint.
pub trait Offer: Send + Sync + std::fmt::Debug {
    fn available(&self, browser: bool) -> bool;
    fn activate(&self, browser: bool) -> Result<(), String>;
}

#[derive(Debug)]
pub struct Link {
    explicit: Option<bool>,
    offer: OnceLock<Box<dyn Offer>>,
    images: Arc<transfer::Images>,
    started: AtomicBool,
    closed: AtomicBool,
    pending: Mutex<Option<Pending>>,
}
impl Link {
    #[cfg(test)]
    pub(crate) fn new(text: &str) -> Result<Arc<Self>, String> {
        Self::create(text, Default::default())
    }
    fn create(text: &str, images: Arc<transfer::Images>) -> Result<Arc<Self>, String> {
        let browser = target(text).ok_or("需要明确的设备指令")?;
        if text.split_whitespace().nth(1).is_none() {
            return Err("请输入设备任务".into());
        }
        Ok(Self::with_target(Some(browser), images))
    }
    fn with_target(explicit: Option<bool>, images: Arc<transfer::Images>) -> Arc<Self> {
        Arc::new(Self {
            explicit,
            offer: OnceLock::new(),
            images,
            started: AtomicBool::default(),
            closed: AtomicBool::new(false),
            pending: Mutex::default(),
        })
    }

    pub fn offer(&self, offer: Box<dyn Offer>) {
        let _ = self.offer.set(offer);
    }
    fn permits(&self, name: &str) -> bool {
        let browser = allowed(true, name);
        if !browser && !allowed(false, name) {
            return false;
        }
        match self.explicit {
            Some(target) => browser == target,
            None => self
                .offer
                .get()
                .is_some_and(|offer| offer.available(browser)),
        }
    }
    pub(crate) fn start(&self) {
        self.started.store(true, Ordering::Release)
    }
    pub fn explicit_target(&self) -> Option<bool> {
        self.explicit
    }
    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Acquire)
    }
    pub fn close(&self) {
        let mut pending = self.pending.lock().unwrap();
        self.closed.store(true, Ordering::Release);
        pending.take();
    }
    pub(crate) fn poll(&self, claim: Option<u64>) -> Result<Value, String> {
        let mut pending = self.pending.lock().unwrap();
        if self.closed.load(Ordering::Acquire) {
            return Err("设备任务已结束".into());
        }
        if let Some(error) = pending
            .as_ref()
            .and_then(|p| p.buffer.as_ref()?.check().err())
        {
            self.closed.store(true, Ordering::Release);
            if let Some(p) = pending.take() {
                let _ = p.reply.send(Err(error.clone()));
            }
            return Err(error);
        }
        if pending
            .as_ref()
            .is_some_and(|p| p.claimed && p.reply.is_closed())
        {
            self.closed.store(true, Ordering::Release);
            return Err("设备调用已取消".into());
        }
        if let Some(p) = pending.as_mut() {
            p.last_seen = tokio::time::Instant::now();
        }
        if let Some(id) = claim {
            let p = pending
                .as_mut()
                .filter(|p| !p.claimed && p.request["request"] == id && !p.reply.is_closed())
                .ok_or("设备操作已过期")?;
            if p.input.as_ref().is_some_and(|input| !input.valid()) {
                let message = "Desktop permission changed before dispatch";
                let _ = pending.take().unwrap().reply.send(Err(message.into()));
                return Err(message.into());
            }
            p.claimed = true;
            return Ok(p.request.clone());
        }
        Ok(pending
            .as_ref()
            .filter(|p| !p.claimed && !p.reply.is_closed())
            .map_or(Value::Null, |p| p.request.clone()))
    }
    #[cfg(test)]
    pub(crate) fn reply(&self, id: u64, result: Result<String, String>) -> Result<(), String> {
        self.complete(id, result, None, 0, false)
    }
    async fn call(
        &self,
        name: &str,
        args: Value,
        input: Option<InputGrant>,
    ) -> Result<ToolResult, ToolError> {
        if name == "computer" && input.as_ref().is_none_or(|grant| !grant.valid()) {
            return Err(ToolError::Failed(
                "desktop control no longer allowed".into(),
            ));
        }
        if !self.permits(name) {
            return Err(ToolError::Failed("Device unavailable".into()));
        }
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let (tx, mut rx) = oneshot::channel();
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        {
            let mut pending = self.pending.lock().unwrap();
            if self.closed.load(Ordering::Acquire)
                || pending
                    .as_ref()
                    .is_some_and(|p| p.claimed || !p.reply.is_closed())
            {
                return Err(ToolError::Failed("Desktop unavailable or busy".into()));
            }
            *pending = Some(Pending {
                request: json!({"request":id,"name":name,"args":args}),
                input,
                claimed: false,
                last_seen: tokio::time::Instant::now(),
                reply: tx,
                buffer: Some(Default::default()),
            });
        }
        // Do not hold the pending mutex across the Core's policy lock.
        // Revoke takes them in the opposite order and can invalidate this call.
        if let Some(offer) = self.offer.get() {
            if let Err(reason) = offer.activate(allowed(true, name)) {
                self.close();
                return Err(ToolError::Failed(reason));
            }
        }
        // While the user is deciding, the foreground desktop keeps polling.
        // The bound is on silence, never on the duration of an approved turn.
        const SILENCE: std::time::Duration = std::time::Duration::from_secs(90);
        let mut deadline = tokio::time::Instant::now() + SILENCE;
        loop {
            if let Ok(reply) = tokio::time::timeout_at(deadline, &mut rx).await {
                return reply
                    .map_err(|_| ToolError::Failed("Desktop disconnected".into()))?
                    .map_err(ToolError::Failed);
            }
            let mut pending = self.pending.lock().unwrap();
            let Some(p) = pending.as_ref().filter(|p| p.request["request"] == id) else {
                // A completion or cancellation raced the timer.
                deadline = tokio::time::Instant::now() + SILENCE;
                continue;
            };
            deadline = p.last_seen + SILENCE;
            if deadline <= tokio::time::Instant::now() {
                self.closed.store(true, Ordering::Release);
                pending.take();
                return Err(ToolError::Failed("Desktop request expired".into()));
            }
        }
    }
}

#[derive(Default)]
pub(crate) struct Slot(Mutex<Option<Arc<Link>>>, Arc<transfer::Images>);
impl Slot {
    pub(crate) fn prepare(&self, text: &str) -> Result<Arc<Link>, String> {
        Link::create(text, self.1.clone())
    }
    pub(crate) fn prepare_auto(&self) -> Arc<Link> {
        Link::with_target(None, self.1.clone())
    }
    pub(crate) fn bind(&self, link: Arc<Link>) {
        self.revoke();
        *self.0.lock().unwrap() = Some(link)
    }
    pub(crate) fn revoke(&self) {
        if let Some(l) = self.0.lock().unwrap().take() {
            l.close()
        }
    }
    pub(crate) fn get(&self, name: &str) -> Option<Arc<Link>> {
        self.0
            .lock()
            .ok()?
            .as_ref()
            .filter(|l| {
                l.started.load(Ordering::Acquire)
                    && !l.closed.load(Ordering::Acquire)
                    && l.permits(name)
            })
            .cloned()
    }
}
pub(crate) fn install(
    slot: Arc<Slot>,
    checkpoint: Option<Arc<crate::checkpoint::TurnCheckpoint>>,
    registry: &mut ToolRegistry,
    ctx: &mut ToolCtx,
    permissions: Arc<std::sync::RwLock<agent_kernel::permissions::PermissionGate>>,
) {
    let computer = slot.clone();
    ctx.ext
        .insert(Arc::new(husk_coding::policy::DesktopAvailable(Box::new(
            move || computer.get("computer").is_some(),
        ))));
    let browser = slot.clone();
    ctx.ext
        .insert(Arc::new(husk_coding::policy::BrowserAvailable(Box::new(
            move || browser.get("browser_open").is_some(),
        ))));
    let mut proxy = |mut spec: ToolSpec| {
        let name = spec.name;
        if !allowed(true, name) && !allowed(false, name) {
            return;
        }
        let available = slot.clone();
        let review = spec.review.take();
        spec.review = Some(Arc::new(move |args, ctx| {
            let mut result = review.as_ref().map(|f| f(args, ctx)).unwrap_or_default();
            if ctx.depth != 0 || available.get(name).is_none() {
                result.deny = Some("No native grant for this turn".into());
            }
            if name == "computer" {
                // The daemon has no OS desktop. Preserve validation, risk,
                // action and summary. NativeTurn runs the platform preflight.
                result.prepare = None;
            }
            result
        }));
        let bridge = slot.clone();
        let checkpoint = checkpoint.clone();
        let permissions = permissions.clone();
        spec.exec = Arc::new(move |args, ctx| {
            let checkpoint = checkpoint.clone();
            let permissions = permissions.clone();
            let link = bridge.get(name).filter(|_| ctx.depth == 0);
            async move {
                let link =
                    link.ok_or_else(|| ToolError::Failed("No desktop grant for this turn".into()))?;
                let Some(checkpoint) = checkpoint else {
                    return Err(ToolError::Failed("设备操作需要可保存的会话".into()));
                };
                let input = if name == "computer" {
                    Some(InputGrant::new(permissions, &args)?)
                } else {
                    None
                };
                if !checkpoint.reserve_call(name, &args).await {
                    return Err(ToolError::Failed(
                        "无法确认设备请求已保存或请求已失效，未发送到桌面".into(),
                    ));
                }
                link.call(name, args, input).await
            }
            .boxed()
        });
        registry.register(crate::tool_text::builtin(crate::control::guarded(spec)))
    };
    proxy(agent_tools_computer::computer::spec());
    proxy(agent_tools_computer::ui::spec());
    // The proxy adds its own guard. Cursor handling belongs to NativeTurn.
    proxy(agent_tools_computer::screenshot::spec());
    crate::browser::specs(&mut proxy);
}

/// Binds the native channel to the link it admitted, even if a subsequent
/// turn reuses the same actor, window or request counter.
pub struct Lease(Arc<Link>);
impl Lease {
    pub(crate) fn new(link: Arc<Link>) -> Self {
        Self(link)
    }
    pub fn close(&self) {
        self.0.close();
    }
    pub fn poll(&self, claim: Option<u64>) -> Result<Value, String> {
        self.0.poll(claim)
    }
    pub fn chunk(&self, id: u64, offset: usize, bytes: &str) -> Result<Value, String> {
        self.0.chunk(id, offset, bytes)?;
        Ok(json!(true))
    }
    pub fn reply(
        &self,
        id: u64,
        result: Result<String, String>,
        digest: Option<&str>,
        offset: usize,
        more: bool,
    ) -> Result<Value, String> {
        self.0.complete(id, result, digest, offset, more)?;
        Ok(json!(true))
    }
}
impl Drop for Lease {
    fn drop(&mut self) {
        self.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test(start_paused = true)]
    async fn a_live_confirmation_does_not_expire_but_a_lost_lease_does() {
        let link = Link::new("/computer test").unwrap();
        let call = tokio::spawn({
            let link = link.clone();
            async move { link.call("ui_snapshot", json!({}), None).await }
        });
        tokio::task::yield_now().await;
        for _ in 0..5 {
            tokio::time::advance(std::time::Duration::from_secs(40)).await;
            tokio::task::yield_now().await;
            assert!(link.poll(None).unwrap().is_object());
        }
        assert!(!call.is_finished());
        assert!(call.await.unwrap().is_err());
        assert!(link.poll(None).is_err());
    }

    #[tokio::test]
    async fn disconnect_during_claim_cannot_redirect_the_action() {
        let slot = Slot::default();
        let link = Link::new("/computer test").unwrap();
        slot.bind(link.clone());
        assert!(slot.get("computer").is_none());
        link.start();
        assert!(slot.get("browser_open").is_none());
        let call = tokio::spawn({
            let link = link.clone();
            async move { link.call("ui_snapshot", json!({}), None).await }
        });
        tokio::task::yield_now().await;
        let request = link.poll(None).unwrap()["request"].as_u64().unwrap();
        link.poll(Some(request)).unwrap();
        let other = Link::new("/browser test").unwrap();
        slot.bind(other.clone());
        other.start();
        assert!(call.await.unwrap().is_err());
        assert!(link.reply(request, Ok("late".into())).is_err());
        assert!(other.reply(request, Ok("redirect".into())).is_err());
        assert!(slot.get("computer").is_none());
        assert!(slot.get("browser_open").is_some());
        assert!(slot.get("browser_upload").is_some());
        assert!(slot.get("screenshot").is_none());
        slot.revoke();
        assert!(slot.get("browser_upload").is_none());
        assert!(other.poll(None).is_err());
    }
}
