//! A live native device is bound to one Core-issued turn, never a model-
//! supplied path or a renderer-supplied tool payload. Normal chat approvals
//! run in Core before the native window can claim a request.
use crate::kernel::KernelState;
use husk_ipc::{window::Window, Desktop};
use serde_json::{json, Value};
use std::{
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicI64, Ordering},
        Arc, Mutex, Weak,
    },
    time::{Duration, Instant},
};
use tauri::{Emitter, Manager, State, Webview};

static NEXT: AtomicI64 = AtomicI64::new(-1);

#[derive(Clone, Default)]
pub struct Connections(Arc<Mutex<Registry>>);
#[derive(Default)]
struct Registry {
    diagnostic: Option<PathBuf>,
    turn: Option<Arc<Device>>,
    epoch: u64,
    starting: Option<bool>,
    shutdown: bool,
}

// Reserve the single native driver before making the fallible Core call.
// The reservation holds no mutex during IPC. Stops invalidate its epoch.
struct Starting(Connections, u64);
impl Drop for Starting {
    fn drop(&mut self) {
        let mut registry = self.0 .0.lock().unwrap();
        if registry.epoch == self.1 {
            registry.starting = None;
        }
    }
}

struct Device {
    key: i64,
    root: PathBuf,
    id: i64,
    owner: Option<Weak<Window>>,
    browser: bool,
    native: husk_device::NativeTurn,
    client: Mutex<Desktop>,
    executing: AtomicBool,
    heartbeat: Mutex<Instant>,
}
impl Device {
    // Chat desktop requests are approved by Core and can run while the
    // window is parked. Browser pages and diagnostic approvals need the view.
    fn native_desktop(&self) -> bool {
        self.owner.is_some() && !self.browser
    }

    fn available(&self) -> bool {
        !self.native.stopped()
            && self.owner.as_ref().is_none_or(|owner| {
                owner.upgrade().is_some_and(|w| {
                    let s = w.selection();
                    s.root == self.root && s.active == self.id && !s.editor_active
                })
            })
    }

    fn watch(self: &Arc<Self>) -> Result<(), String> {
        if !self.available() {
            return Err("设备任务已停止".into());
        }
        if self.native_desktop() {
            if !self.executing.load(Ordering::Acquire) {
                return self.dispatch_chat(None);
            }
            // While the serial driver owns a claim, poll only for
            // revocation. Never hold the client lock in a long poll here.
            self.client
                .lock()
                .map_err(|e| e.to_string())?
                .device_poll(None)
                .map_err(|e| e.to_string())?;
            return Ok(());
        }
        if self.heartbeat.lock().map_err(|e| e.to_string())?.elapsed() > Duration::from_secs(4) {
            return Err("设备窗口心跳超时".into());
        }
        self.client
            .lock()
            .map_err(|e| e.to_string())?
            .device_poll(None)
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    fn dispatch_chat(self: &Arc<Self>, window: Option<Webview>) -> Result<(), String> {
        let claimed = {
            let mut client = self.client.lock().map_err(|e| e.to_string())?;
            claim_chat_call(|id| {
                if id.is_none() && self.native_desktop() {
                    client.device_wait()
                } else {
                    client.device_poll(id)
                }
                .map_err(|e| e.to_string())
            })?
        };
        if let Some((request, call)) = claimed {
            // Core hands out each call once. Keep polling for revocation and
            // liveness even while the native action is waiting or transferring.
            self.executing.store(true, Ordering::Release);
            let device = self.clone();
            tauri::async_runtime::spawn_blocking(move || {
                if device.execute(window.as_ref(), request, call).is_err() {
                    device.native.stop();
                }
                device.executing.store(false, Ordering::Release);
            });
        }
        Ok(())
    }

    fn execute(
        self: &Arc<Self>,
        window: Option<&Webview>,
        request: u64,
        call: Value,
    ) -> Result<Value, String> {
        let client = || self.client.lock().map_err(|e| e.to_string());
        let result = if self.available()
            && (self.native_desktop()
                || window.is_some_and(|w| w.window().is_visible().unwrap_or(false)))
        {
            let name = call["name"].as_str().ok_or("缺少操作")?;
            let check = (self.native_desktop() && name == "computer").then(|| {
                let owner = Arc::downgrade(self);
                Box::new(move || {
                    owner.upgrade().is_some_and(|device| {
                        device.available()
                            && device.client.lock().is_ok_and(|mut client| {
                                client.device_check(request).unwrap_or(false)
                            })
                    })
                }) as Box<dyn Fn() -> bool + Send + Sync>
            });
            tauri::async_runtime::block_on(self.native.prepare_checked_claim(
                name,
                call["args"].clone(),
                self.native_desktop() && call["autoObserve"] == true,
                call["forceKeyframe"] == true,
                check,
            ))
        } else {
            Err("任务已停止".into())
        };
        let mut digest = None;
        let mut delivery = None;
        let mut discarded = false;
        let text = result.and_then(|(out, guard)| {
            delivery = Some(guard);
            digest = out.transfer(|offset, bytes| {
                if !self.available() {
                    return Err("任务已停止".into());
                }
                let ack = client()?
                    .device_chunk(request, offset, bytes)
                    .map_err(|e| e.to_string())?;
                if ack["discard"] == true && call["name"] == husk_device::WINDOW_UPDATE {
                    discarded = true;
                    return Err("观察已过期".into());
                }
                if ack != true {
                    return Err("截图分块未确认".into());
                }
                Ok(())
            })?;
            Ok(out.text)
        });
        // A stale refresh has no side effects. The serial native guard
        // discards its tentative binding before another claim can start.
        if discarded {
            return Ok(json!({"discard":true}));
        }
        let mut image_valid = digest.is_some();
        if self.native_desktop() {
            if let Some(hash) = &digest {
                let staged = client()?
                    .device_stage(request, hash)
                    .map_err(|e| e.to_string())?;
                if staged["discard"] == true && call["name"] == husk_device::WINDOW_UPDATE {
                    return Ok(staged);
                }
                // A rejected PNG still needs its final text receipt so Core
                // can preserve completed steps. Never accept its binding.
                if staged["rejected"] == true {
                    image_valid = false;
                } else if staged != true {
                    return Err("截图校验未确认".into());
                }
            }
        }
        let sent_image = text.is_ok() && image_valid;
        let reply = client()?
            .device_reply(request, text, digest)
            .map_err(|e| e.to_string())?;
        if sent_image && reply == true {
            if let Some(guard) = delivery {
                guard.accept();
            }
        }
        Ok(reply)
    }
}
impl Registry {
    fn stop(&mut self) {
        self.epoch += 1;
        self.starting = None;
        if let Some(device) = self.turn.take() {
            device.native.stop();
        }
    }
    fn match_key(&self, key: i64) -> Option<Arc<Device>> {
        self.turn.clone().filter(|d| d.key == key)
    }
}

impl Connections {
    pub fn diagnostic(root: PathBuf) -> Self {
        Self(Arc::new(Mutex::new(Registry {
            diagnostic: Some(root),
            ..Default::default()
        })))
    }
    fn reserve(&self, browser: bool) -> Result<Starting, String> {
        let mut registry = self.0.lock().unwrap();
        if registry.shutdown {
            return Err("窗口已关闭".into());
        }
        if registry.starting.is_some() || registry.turn.as_ref().is_some_and(|d| d.available()) {
            return Err("请先停止当前设备任务".into());
        }
        registry.stop();
        registry.starting = Some(browser);
        Ok(Starting(self.clone(), registry.epoch))
    }
    pub(super) fn stop_kind(&self, browser: bool) {
        let mut state = self.0.lock().unwrap();
        if state.starting == Some(browser)
            || state.turn.as_ref().is_some_and(|d| d.browser == browser)
        {
            state.stop();
        }
    }
    pub fn stop_device(&self) {
        self.0.lock().unwrap().stop();
    }
    pub fn on_main_window_event(&self, event: &tauri::WindowEvent) {
        match event {
            // lifecycle parks the main window. Only the browser needs it visible.
            tauri::WindowEvent::CloseRequested { .. } => self.stop_kind(true),
            tauri::WindowEvent::Destroyed => self.shutdown(),
            _ => {}
        }
    }
    // Exit can wait for terminal teardown. A late Auto ticket must never
    // start a new driver during that interval.
    pub fn shutdown(&self) {
        let mut registry = self.0.lock().unwrap();
        registry.shutdown = true;
        registry.stop();
    }
    pub(super) fn page(
        &self,
        kernel: Option<&KernelState>,
        root: &str,
        key: i64,
    ) -> Result<Arc<husk_device::browser::Slot>, String> {
        let device = self
            .0
            .lock()
            .unwrap()
            .match_key(key)
            .filter(|d| {
                d.browser
                    && d.root == Path::new(root)
                    && d.available()
                    && d.owner.is_none()
                    && kernel.is_none()
            })
            .ok_or("页面不属于当前设备任务")?;
        husk_device::browser::peek_slot(&device.root, key).ok_or_else(|| "页面已关闭".into())
    }
    pub(super) fn submit(
        &self,
        owner: Option<Arc<Window>>,
        root: PathBuf,
        id: i64,
        text: &str,
        request_id: &str,
        generation: Option<&str>,
        retry: bool,
    ) -> Result<Value, Value> {
        let key = NEXT.fetch_sub(1, Ordering::Relaxed);
        let browser = husk_device::target(text).ok_or("请明确选择一个设备")?;
        if !browser
            && owner
                .as_ref()
                .is_some_and(|w| !w.supports_device_delivery())
        {
            return Err("当前 Core 不支持电脑控制的派发校验，请完整重启 Husk。".into());
        }
        let reservation = self.reserve(browser)?;
        // Only a fresh lease, never a receipt replay, may touch the real tab.
        let native = if owner.is_some() && browser {
            let current = husk_device::browser::current();
            if !current.enabled || current.block_agent {
                return Err("浏览器未启用或禁止智能体操作".into());
            }
            None
        } else {
            Some(husk_device::NativeTurn::new(&root, key, browser)?)
        };
        let (mut receipt, client) = if let Some(window) = &owner {
            let (receipt, client) = window
                .device(&root, id, text, request_id, retry)
                .map_err(husk_ipc::window::command_error)?;
            let Some(client) = client else {
                return Ok(receipt);
            };
            (receipt, client)
        } else {
            let mut client = Desktop::managed(&root).map_err(|e| e.to_string())?;
            let receipt = client
                .device_prompt(
                    id,
                    generation.ok_or("Missing generation")?,
                    text,
                    request_id,
                )
                .map_err(|e| e.to_string())?;
            (receipt, client)
        };
        let native = match native {
            Some(native) => native,
            None => husk_device::NativeTurn::for_browser_session(&root, id)
                .map_err(|_| husk_ipc::window::unconfirmed_command())?,
        };
        let device = Arc::new(Device {
            key,
            root,
            id,
            owner: owner.as_ref().map(Arc::downgrade),
            browser,
            native,
            client: Mutex::new(client),
            executing: AtomicBool::new(false),
            heartbeat: Mutex::new(Instant::now()),
        });
        // Admission already happened. Failure to finish a local handoff is
        // never permission to submit the same prompt again.
        if let Some(details) = self
            .publish(reservation, device)
            .map_err(|_| husk_ipc::window::unconfirmed_command())?
        {
            receipt["device"] = details;
        }
        Ok(receipt)
    }

    /// No renderer-supplied data is used here. Only a live private Core
    /// notification can turn an ordinary chat into a device connection.
    pub(super) fn attach(
        &self,
        app: &tauri::AppHandle,
        owner: &Arc<Window>,
        ticket: &str,
        browser: bool,
    ) -> Result<(), String> {
        // Reserve before blocking on Core so a concurrent stop invalidates
        // this handoff. Even if busy, consume and drop the pending channel
        // so Core does not keep waiting for a driver.
        let reservation = self.reserve(browser);
        let (selection, mut client) = owner.attach_device(ticket).map_err(|e| e.to_string())?;
        let reservation = reservation?;
        let window = app.get_webview_window("main").ok_or("窗口已关闭")?;
        // The initial prompt came from a visible window. This one-use
        // ticket can arrive after minimization, before the first desktop call.
        if browser && !window.is_visible().unwrap_or(false) {
            return Err("窗口不可见".into());
        }
        let pending = client.device_poll(None).map_err(|e| e.to_string())?;
        if !pending["name"]
            .as_str()
            .is_some_and(|name| husk_device::allowed(browser, name))
        {
            return Err("设备操作已过期".into());
        }
        let key = NEXT.fetch_sub(1, Ordering::Relaxed);
        let native = if browser {
            husk_device::NativeTurn::for_browser_session(&selection.root, selection.active)?
        } else {
            husk_device::NativeTurn::new(&selection.root, key, false)?
        };
        let Some(details) = self.publish(
            reservation,
            Arc::new(Device {
                key,
                root: selection.root,
                id: selection.active,
                owner: Some(Arc::downgrade(owner)),
                browser,
                native,
                client: Mutex::new(client),
                executing: AtomicBool::new(false),
                heartbeat: Mutex::new(Instant::now()),
            }),
        )?
        else {
            return Ok(());
        };
        if let Err(e) = app.emit_to("main", "core://native-device", details) {
            let mut registry = self.0.lock().unwrap();
            if registry.match_key(key).is_some() {
                registry.stop();
            }
            return Err(e.to_string());
        }
        Ok(())
    }

    fn publish(&self, reservation: Starting, device: Arc<Device>) -> Result<Option<Value>, String> {
        let key = device.key;
        let mut registry = self.0.lock().unwrap();
        if registry.epoch != reservation.1 || !device.available() {
            return Err("窗口已切换，设备任务已停止".into());
        }
        let weak = Arc::downgrade(&self.0);
        let watch = Arc::downgrade(&device);
        std::thread::Builder::new()
            .name("device-watch".into())
            .spawn(move || loop {
                let Some(d) = watch.upgrade() else { return };
                if !d.native_desktop() {
                    std::thread::sleep(Duration::from_millis(150));
                } else if d.executing.load(Ordering::Acquire) {
                    std::thread::sleep(Duration::from_millis(16));
                }
                if let Err(reason) = d.watch() {
                    tracing::debug!(%reason, "native device stopped");
                    d.native.stop();
                    if let Some(store) = weak.upgrade() {
                        if let Ok(mut r) = store.lock() {
                            if r.match_key(key).is_some() {
                                r.stop();
                            }
                        }
                    }
                    return;
                }
            })
            .map_err(|e| e.to_string())?;
        // Do not create a webview poll/cleanup effect for a native driver.
        let details = (!device.native_desktop())
            .then(|| json!({"key":key,"browser":device.browser,"root":device.root,"id":device.id}));
        registry.turn = Some(device);
        Ok(details)
    }
}
#[derive(serde::Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum DeviceAction {
    Start {
        id: i64,
        generation: String,
        text: String,
        request_id: String,
    },
    Poll {
        key: i64,
    },
    Decide {
        key: i64,
        request: u64,
        approved: bool,
    },
    Stop {
        key: i64,
    },
}
impl DeviceAction {
    // Decide belongs exclusively to the diagnostic approval flow. Chat
    // accepts a renderer poll only for a live browser page.
    fn can_drive_chat(&self, browser: bool) -> bool {
        browser && matches!(self, Self::Poll { .. })
    }
}

// The preview identifies the request. Only the response to the atomic claim
// supplies the payload to the native driver, on the same lease and connection.
fn claim_chat_call(
    mut poll: impl FnMut(Option<u64>) -> Result<Value, String>,
) -> Result<Option<(u64, Value)>, String> {
    let pending = poll(None)?;
    if pending.is_null() {
        return Ok(None);
    }
    let id = pending["request"].as_u64().ok_or("缺少操作编号")?;
    let call = poll(Some(id))?;
    if call["discard"] == true && pending["name"] == husk_device::WINDOW_UPDATE {
        return Ok(None);
    }
    if call["request"] != id {
        return Err("设备操作已过期".into());
    }
    Ok(Some((id, call)))
}

#[tauri::command]
pub async fn managed_device(
    window: Webview,
    connections: State<'_, Connections>,
    action: DeviceAction,
) -> Result<Value, String> {
    super::local_application(&window)?;
    let connections = connections.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let key = match action {
            DeviceAction::Start {
                id,
                generation,
                text,
                request_id,
            } => {
                let root = connections
                    .0
                    .lock()
                    .unwrap()
                    .diagnostic
                    .clone()
                    .ok_or("主窗口请通过聊天发送设备请求")?;
                if !window.window().is_visible().unwrap_or(false) {
                    return Err("窗口不可见".into());
                }
                let info = Desktop::managed(&root)
                    .and_then(|mut client| client.execute(husk_ipc::Action::Info))
                    .map_err(|e| e.to_string())?;
                super::computer_settings::apply_diagnostic(window.app_handle(), &info);
                let mut received = connections
                    .submit(None, root, id, &text, &request_id, Some(&generation), false)
                    .map_err(|e| e.as_str().unwrap_or("无法启动设备任务").to_owned())?;
                return Ok(received["device"].take());
            }
            DeviceAction::Poll { key }
            | DeviceAction::Stop { key }
            | DeviceAction::Decide { key, .. } => key,
        };
        // Visibility can synchronously call the window thread, which also
        // acquires the registry when closing. Never hold it across that call.
        let stop = matches!(action, DeviceAction::Stop { .. });
        let end_renderer = stop || !window.window().is_visible().unwrap_or(false);
        let device = {
            let mut registry = connections.0.lock().unwrap();
            let Some(d) = registry.match_key(key) else {
                return Ok(json!({"ended":true}));
            };
            if d.owner.is_some() && !stop && !action.can_drive_chat(d.browser) {
                return Ok(json!({"ended":true}));
            }
            if !d.available() || end_renderer {
                registry.stop();
                return Ok(json!({"ended":true}));
            }
            d
        };
        *device.heartbeat.lock().unwrap() = Instant::now();
        if device.owner.is_some() {
            if device.dispatch_chat(Some(window)).is_err() {
                return Ok(json!({"ended":true}));
            }
            return Ok(json!({}));
        }
        // The diagnostic window has a separate, explicitly reviewed driver.
        let client = || device.client.lock().map_err(|e| e.to_string());
        if let DeviceAction::Decide {
            request, approved, ..
        } = action
        {
            let call = client()?
                .device_poll(Some(request))
                .map_err(|e| e.to_string())?;
            if !approved {
                return client()?
                    .device_reply(
                        request,
                        Err("User declined this device operation".into()),
                        None,
                    )
                    .map_err(|e| e.to_string());
            }
            return device.execute(Some(&window), request, call);
        }
        let pending = client()?.device_poll(None);
        Ok(match pending {
            Ok(p) => json!({"pending":p}),
            Err(_) => json!({"ended":true}),
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

#[test]
fn stop_invalidates_a_start_still_waiting_for_the_daemon() {
    let mut state = Registry::default();
    let original = state.epoch;
    state.stop();
    assert_ne!(state.epoch, original);
    assert!(state.match_key(-1).is_none());
}

#[test]
fn only_one_driver_start_may_be_admitted() {
    let connections = Connections::default();
    let one = connections.reserve(false).unwrap();
    assert!(connections.reserve(false).is_err());
    connections.stop_kind(true);
    assert!(connections.reserve(false).is_err());
    connections.stop_kind(false);
    let two = connections.reserve(false).unwrap();
    drop(one);
    assert!(connections.reserve(false).is_err());
    drop(two);
    assert!(connections.reserve(false).is_ok());
}

#[test]
fn shutdown_prevents_late_auto_attachments_even_after_a_pending_start_drops() {
    let connections = Connections::default();
    let pending = connections.reserve(false).unwrap();
    connections.shutdown();
    drop(pending);
    assert!(connections.reserve(false).is_err());
    assert!(connections.reserve(true).is_err());
}

#[test]
fn chat_claims_only_core_authorized_calls_and_uses_the_claimed_payload() {
    assert!(claim_chat_call(|_| Ok(Value::Null)).unwrap().is_none());
    for name in [husk_device::WINDOW_UPDATE, "computer"] {
        let mut attempts = 0;
        let result = claim_chat_call(|id| {
            attempts += 1;
            Ok(if id.is_some() {
                json!({"discard":true})
            } else {
                json!({"request":17,"name":name})
            })
        });
        if name == husk_device::WINDOW_UPDATE {
            assert!(result.unwrap().is_none());
        } else {
            assert!(result.is_err());
        }
        assert_eq!(attempts, 2);
    }
    for name in ["ui_snapshot", "browser_open", "browser_tabs", "computer"] {
        let mut requests = Vec::new();
        let call = json!({"request":7,"name":name,"args":{}});
        let claimed = claim_chat_call(|id| {
            requests.push(id);
            Ok(if id.is_none() {
                json!({"request":7})
            } else {
                call.clone()
            })
        });
        assert_eq!(requests, [None, Some(7)]);
        assert_eq!(claimed.unwrap(), Some((7, call)));
    }
    assert!(claim_chat_call(|id| match id {
        None => Ok(json!({"request":7})),
        Some(_) => Err("revoked".into()),
    })
    .is_err());
    assert!(claim_chat_call(|id| Ok(json!({"request":if id.is_none() {7} else {8}}))).is_err());
}

#[test]
fn renderer_cannot_approve_chat_or_claim_desktop_calls() {
    let poll = DeviceAction::Poll { key: -1 };
    assert!(poll.can_drive_chat(true));
    assert!(!poll.can_drive_chat(false));
    let decision = DeviceAction::Decide {
        key: -1,
        request: 7,
        approved: true,
    };
    assert!(!decision.can_drive_chat(true));
    assert!(!decision.can_drive_chat(false));
}
