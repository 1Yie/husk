//! Full desktop surface. The event connection owns the window and its selection.
//! Concurrent calls use a short connection and an unguessable window handle.
//! Closing the event channel invalidates that handle; requests never select an
//! actor globally, and an approval cannot be routed to a different workspace.
mod automations;
#[cfg(test)]
mod commands;
mod device;
mod feeds;
mod plugin_catalog;
mod preferences;
mod search;
mod sessions;
mod settings;
mod sidebar;

use super::*;
use husk_host::session_manager::SessionManager;
use husk_ipc::protocol::conflict_id;
use std::{
    collections::HashMap,
    sync::{Mutex, Weak},
};
use tokio::sync::broadcast;

/// Choose once, before fan-out. A focus change during delivery must not
/// ring two windows. Never put a window capability in a broadcast frame.
#[derive(Clone)]
pub(super) struct Events {
    order: Arc<Mutex<Vec<u64>>>,
    bus: broadcast::Sender<(Arc<Value>, u64)>,
}
impl Events {
    fn listen(&self) -> (u64, broadcast::Receiver<(Arc<Value>, u64)>) {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let mut order = self.order.lock().unwrap();
        let rx = self.bus.subscribe();
        order.insert(0, id);
        (id, rx)
    }
    fn focus(&self, id: u64) {
        let mut order = self.order.lock().unwrap();
        if let Some(i) = order.iter().position(|&key| key == id) {
            order.remove(i);
            order.push(id);
        }
    }
    fn leave(&self, id: u64) {
        self.order.lock().unwrap().retain(|&k| k != id);
    }
    pub(super) fn send(&self, value: Arc<Value>) {
        let owner = self
            .order
            .lock()
            .unwrap()
            .last()
            .copied()
            .unwrap_or_default();
        let _ = self.bus.send((value, owner));
    }
}

pub(super) struct Windows {
    search: search::Indexes,
    uploads: Semaphore,
    entries: Mutex<HashMap<String, Weak<Window>>>,
    pub(super) events: Events,
}

impl Default for Windows {
    fn default() -> Self {
        Self {
            search: Default::default(),
            uploads: Semaphore::new(4),
            entries: Default::default(),
            events: Events {
                bus: broadcast::channel(512).0,
                order: Default::default(),
            },
        }
    }
}

struct Window {
    listener: u64,
    key: String,
    device: Mutex<device::Channel>,
    device_ready: tokio::sync::mpsc::Sender<Value>,
    selection: Mutex<Arc<Selection>>,
    navigation: Mutex<()>,
    removed: tokio::sync::Notify,
    search: search::Requests,
    sidebar: Mutex<sidebar::SidebarCache>,
}

struct Selection {
    revision: u64,
    manager: Arc<Mutex<SessionManager>>,
    project: Option<Arc<Core>>,
    view: Option<Arc<SessionView>>,
    root: PathBuf,
    id: i64,
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
enum Message {
    Upload {
        size: usize,
    },
    Join {
        #[serde(default)]
        new_window: bool,
        #[serde(default)]
        resume: bool,
        root: Option<PathBuf>,
        id: Option<i64>,
    },
    Call {
        window: String,
        request: Call,
    },
    AttachDevice {
        window: String,
        ticket: String,
        revision: u64,
        instance: u64,
    },
    Device {
        window: String,
        root: PathBuf,
        id: i64,
        instance: u64,
        revision: u64,
        text: String,
        #[serde(default)]
        retry: bool,
        request_id: String,
    },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Call {
    op: String,
    id: Option<i64>,
    path: Option<String>,
    payload: Option<Value>,
    request_id: Option<String>,
    instance: Option<u64>,
    native: Option<device_settings::Capabilities>,
}

pub(super) fn identity() -> Result<String> {
    let mut bytes = [0; 24];
    getrandom::fill(&mut bytes).map_err(|_| anyhow::anyhow!("random generation failed"))?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

/// Keep expensive allocations out of unauthenticated and editor channels.
/// One permit per payload through dispatch. The deadline is for the entire
/// body, and a truncated body can never reach a session or a device.
async fn upload(input: &mut BufReader<Stream>, size: usize) -> Result<Message> {
    use husk_ipc::protocol::UPLOAD_CHUNK;
    respond(input, json!({"ready":true})).await?;
    let mut data = vec![0u8; size];
    for chunk in data.chunks_mut(UPLOAD_CHUNK) {
        let len = input.read_u32().await? as usize;
        ensure!(len == chunk.len(), "Invalid desktop chunk length");
        input.read_exact(chunk).await?;
    }
    let message: Message = serde_json::from_slice(&data)?;
    ensure!(
        matches!(message, Message::Call { .. } | Message::Device { .. }),
        "Unsupported upload"
    );
    Ok(message)
}

pub(super) fn serve(
    handle: tokio::runtime::Handle,
    mut input: BufReader<Stream>,
    core: &Arc<Service>,
) -> Result<()> {
    let bytes =
        handle.block_on(async { timeout(Duration::from_secs(5), frame(&mut input)).await })??;
    let mut message: Message = serde_json::from_slice(&bytes)?;
    let mut upload_permit = None;
    if let Message::Upload { size } = message {
        use husk_ipc::protocol::{LINE_LIMIT, UPLOAD_LIMIT};
        if !(LINE_LIMIT..=UPLOAD_LIMIT).contains(&size) {
            return handle.block_on(respond(
                &mut input,
                json!({"error":"Invalid desktop upload size"}),
            ));
        }
        let Ok(permit) = core.windows.uploads.try_acquire() else {
            return handle.block_on(respond(
                &mut input,
                json!({"error":"应用正忙，本次未发送。请稍后重试。"}),
            ));
        };
        upload_permit = Some(permit);
        message = handle.block_on(async {
            timeout(Duration::from_secs(5), upload(&mut input, size)).await
        })??;
    }
    match message {
        Message::Upload { .. } => anyhow::bail!("Nested uploads are not allowed"),
        Message::Join {
            new_window,
            root,
            id,
            resume,
        } => {
            let Some(job) = core
                .gate
                .enter()
                .or_else(|| (!new_window).then(|| core.gate.settle()).flatten())
            else {
                return handle.block_on(respond(
                    &mut input,
                    json!({"error":"正在准备更新，请稍后再试。"}),
                ));
            };
            if resume && new_window {
                return handle.block_on(respond(
                    &mut input,
                    json!({"error":"Invalid window resume"}),
                ));
            }
            let root = if resume {
                root
            } else {
                root.or_else(|| {
                    SessionManager::startup_workspace(|path| managed::workspace(path).is_ok())
                })
            };
            let selection = match root {
                Some(root) => Selection::open(core, &root, id, new_window, None, resume),
                None => Selection::empty(core),
            };
            let selection = match selection {
                Ok(selection) => selection,
                Err(e) => {
                    return handle.block_on(respond(&mut input, json!({"error":e.to_string()})))
                }
            };
            husk_host::prefs::attach_reply_renderer();
            let key = identity()?;
            let (listener, mut events) = core.windows.events.listen();
            let reply = json!({"result":{"window":key,"generation":core.generation,"pid":std::process::id(),
                "selection":selection.info(),"build":BUILD,"features":FEATURES,"profile":core.profile}});
            let (device_ready, mut ready) = tokio::sync::mpsc::channel(4);
            let window = Arc::new(Window {
                listener,
                key: key.clone(),
                device: Mutex::default(),
                device_ready,
                selection: Mutex::new(Arc::new(selection)),
                navigation: Default::default(),
                removed: Default::default(),
                search: Default::default(),
                sidebar: Default::default(),
            });
            core.windows
                .entries
                .lock()
                .unwrap()
                .insert(key.clone(), Arc::downgrade(&window));
            drop(job);
            let result = handle.block_on(async {
                respond(&mut input, reply).await?;
                loop {
                    let (event,feedback) = tokio::select! {
                        biased;
                        _ = input.fill_buf() => break,
                        _ = core.upgrade.closed() => {
                            let phase = if core.gate.shutdown_requested() {"shutdown"} else {"upgrading"};
                            let _=respond(&mut input,json!({"control":phase})).await;
                            break;
                        }
                        Some(event)=ready.recv()=>(Arc::new(event),0),
                        _=window.removed.notified()=>(Arc::new(json!({"control":"selection_removed"})),0),
                        value = events.recv() => match value {
                            Ok(value) => value,
                            Err(broadcast::error::RecvError::Lagged(_)) => (Arc::new(json!({"control":"resync"})),0),
                            Err(_) => break,
                        },
                    };
                    let mut event=(*event).clone();
                    if event.get("event").is_some() {event["native_feedback"]=json!(feedback==listener);}
                    reply::Channel::Events.send(&mut input, event).await?;
                }
                Ok(())
            });
            window.search.close();
            core.windows.events.leave(listener);
            core.windows.entries.lock().unwrap().remove(&key);
            window.revoke_device();
            core.expire(Some(&key));
            let slots: Vec<_> = core.projects.lock().unwrap().values().cloned().collect();
            for slot in slots {
                let project = slot.lock().unwrap().clone();
                if let Some(project) = project {
                    project.host.revoke_window(&key);
                }
            }
            result
        }
        Message::AttachDevice {
            window,
            ticket,
            revision,
            instance,
        } => {
            let owner = core
                .windows
                .entries
                .lock()
                .unwrap()
                .get(&window)
                .and_then(Weak::upgrade);
            let lease = owner
                .ok_or_else(|| "窗口已断开".to_owned())
                .and_then(|owner| owner.attach_device(&ticket, revision, instance));
            match lease {
                Ok(lease) => {
                    handle.block_on(respond(&mut input, json!({"result":true})))?;
                    handle.block_on(device::serve(core, input, lease))?;
                }
                Err(e) => handle.block_on(respond(&mut input, json!({"error":e})))?,
            }
            Ok(())
        }
        Message::Device {
            window,
            root,
            id,
            instance,
            revision,
            text,
            retry,
            request_id,
        } => {
            let job = core.gate.enter();
            let open = job
                .as_ref()
                .ok_or_else(|| "正在准备更新，请稍后再试。".to_string())
                .and_then(|_| {
                    let session = core
                        .windows
                        .entries
                        .lock()
                        .unwrap()
                        .get(&window)
                        .and_then(Weak::upgrade)
                        .ok_or("连接已中断，请稍后再试。")?;
                    session.device(
                        core,
                        &root,
                        id,
                        instance,
                        revision,
                        text,
                        &request_id,
                        retry,
                    )
                });
            drop(job);
            drop(upload_permit);
            let (receipt, lease) = match open {
                Ok(pair) => pair,
                Err(e) => return handle.block_on(respond(&mut input, json!({"error":e}))),
            };
            handle.block_on(respond(
                &mut input,
                json!({"result":{"receipt":receipt,"attached":lease.is_some()}}),
            ))?;
            if let Some(lease) = lease {
                handle.block_on(device::serve(core, input, lease))?;
            }
            Ok(())
        }
        Message::Call {
            window: key,
            request,
        } => {
            let window = core
                .windows
                .entries
                .lock()
                .unwrap()
                .get(&key)
                .and_then(Weak::upgrade);
            let reply = match window {
                None => json!({"error":"连接已中断，请核对会话记录后再操作。"}),
                Some(window) => {
                    // A workspace manager stays alive after navigation. Bind scans
                    // to this selection until the response envelope is assembled.
                    let scan = matches!(
                        request.op.as_str(),
                        "git_info"
                            | "workspace_changes"
                            | "list_files"
                            | "global_search"
                            | "list_skills"
                            | "subagent_transcript"
                            | "device_image"
                    );
                    let origin = scan.then(|| window.selection.lock().unwrap().clone());
                    let response = if request.op.starts_with("upgrade_") {
                        core.upgrade(&key, &request.op, &request.payload.unwrap_or_default())
                    } else {
                        window.call(core, request, &handle)
                    };
                    match response {
                        Ok(result) => {
                            let current = window.selection.lock().unwrap();
                            if origin.is_some_and(|before| !Arc::ptr_eq(&current, &before)) {
                                json!({"error":"工作区已切换，请重新查询"})
                            } else {
                                json!({"result":result,"selection":current.info()})
                            }
                        }
                        Err(error) => json!({"error":error}),
                    }
                }
            };
            handle.block_on(respond(&mut input, reply))
        }
    }
}

impl Windows {
    pub(super) fn connected(&self, key: &str) -> bool {
        self.entries.lock().unwrap().contains_key(key)
    }

    /// Clear only matching views, never retarget an old draft or device lease
    /// to a different conversation. Do not hold two navigation locks at once.
    fn session_removed(&self, origin: &str, root: &Path, id: i64) {
        let windows = self
            .entries
            .lock()
            .unwrap()
            .values()
            .filter_map(Weak::upgrade)
            .collect::<Vec<_>>();
        for win in windows {
            if win.key == origin {
                continue;
            }
            let previous = {
                let mut selected = win.selection.lock().unwrap();
                if selected.root != root || selected.id != id {
                    continue;
                }
                let next = Arc::new(selected.deselected());
                std::mem::replace(&mut *selected, next)
            };
            drop(previous);
            win.revoke_device();
            win.removed.notify_one();
        }
    }
}

impl Selection {
    fn deselected(&self) -> Self {
        Self {
            revision: self.revision + 1,
            manager: self.manager.clone(),
            project: self.project.clone(),
            view: None,
            root: self.root.clone(),
            id: 0,
        }
    }

    fn empty(core: &Service) -> Result<Self> {
        Ok(Self {
            revision: 0,
            manager: Arc::new(Mutex::new(SessionManager::empty(core.paths.clone())?)),
            project: None,
            view: None,
            root: PathBuf::new(),
            id: 0,
        })
    }

    fn open(
        core: &Service,
        path: &Path,
        requested: Option<i64>,
        new: bool,
        resolution: Option<(&Selection, bool)>,
        resume: bool,
    ) -> Result<Self> {
        ensure!(path.is_absolute(), "Select an absolute workspace path");
        // On reconnect a root may have been removed or redirected while
        // offline. Never follow it into a different project or use a recent.
        if resume {
            match path.canonicalize() {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Self::empty(core),
                Ok(actual) if actual != path => return Self::empty(core),
                Err(e) => return Err(e.into()),
                _ => {}
            }
        }
        let office = core.paths.data_dir.join("office");
        let root = if path == office {
            managed::private_dir(&office)?;
            office.canonicalize()?
        } else {
            managed::workspace(path)?
        };
        let project = core.project(&root)?;
        if !core.gate.status().0 {
            let _grant = core
                .manifests
                .read()
                .map_err(|_| anyhow::anyhow!(WORKSPACE_UNAVAILABLE))?;
            project
                .host
                .resume_connectors()
                .map_err(anyhow::Error::msg)?;
        }
        let manager = project.host.desktop_manager();
        let store = manager
            .lock()
            .map_err(|_| anyhow::anyhow!(WORKSPACE_UNAVAILABLE))?
            .active_store()
            .context("No workspace")?;
        if resume
            && match requested {
                Some(id) if id > 0 => store.meta_checked(id)?.is_none(),
                _ => true,
            }
        {
            return Ok(Self {
                revision: 0,
                manager,
                project: Some(project),
                view: None,
                root,
                id: 0,
            });
        }
        let requested = if new {
            None
        } else {
            requested
                .or_else(|| {
                    store
                        .last_active()
                        .filter(|id| store.meta(*id).is_some_and(|m| !m.archived))
                })
                .or_else(|| store.list().into_iter().find(|m| !m.archived).map(|m| m.id))
        };
        ensure!(
            requested.is_some() || !core.gate.status().0,
            "正在准备更新，请稍后再试。"
        );
        let (id, view) = if let Some((selected, preserve)) = resolution {
            ensure!(
                selected.root == root
                    && requested == Some(selected.id)
                    && Arc::ptr_eq(&manager, &selected.manager),
                "工作区或会话已切换，请刷新"
            );
            let view = selected
                .view
                .as_deref()
                .context("会话已关闭")?
                .resolve_conflict(preserve)
                .map_err(anyhow::Error::msg)?;
            (view.id(), Some(Arc::new(view)))
        } else if let Some(id) =
            requested.filter(|id| husk_host::external::editor_attached(&root, *id))
        {
            (id, None)
        } else {
            let view = project.host.select(requested).map_err(anyhow::Error::msg)?;
            (view.id(), Some(Arc::new(view)))
        };
        Ok(Self {
            revision: 0,
            manager,
            project: Some(project),
            view,
            root,
            id,
        })
    }

    fn info(&self) -> Value {
        json!({"revision":self.revision,"root":self.root,"active":self.id,"instance":self.view.as_ref().map(|v|v.instance()),
            "editor_active":self.id > 0 && self.view.is_none()})
    }

    fn manager(&self) -> Result<std::sync::MutexGuard<'_, SessionManager>, String> {
        self.manager
            .lock()
            .map_err(|_| WORKSPACE_UNAVAILABLE.to_owned())
    }

    fn stream(&self, core: &Service) -> Result<Option<Value>, String> {
        let Some(mut status) = self
            .manager()?
            .stream_status(self.id)
            .or_else(|| husk_host::external::editor_status(&self.root, self.id))
        else {
            return Ok(None);
        };
        if status["conflict"] == true {
            if let Some(view) = self
                .view
                .as_ref()
                .filter(|v| status["instance"] == v.instance())
            {
                status["conflict_id"] = conflict_id(&core.generation, view.instance()).into();
            }
        }
        Ok(Some(status))
    }

    fn check(
        &self,
        path: Option<&str>,
        id: Option<i64>,
        instance: Option<u64>,
    ) -> Result<&SessionView, String> {
        let target = husk_host::command::SessionTarget::parse(path, id)?;
        if !target.matches(&self.root, self.id) {
            return Err("工作区或会话已切换，请重新选择会话".into());
        }
        let view = self.view.as_deref().ok_or("请先在编辑器中关闭会话再继续")?;
        if instance.is_some_and(|n| n != view.instance()) {
            return Err("会话已更新，请重新打开。".into());
        }
        Ok(view)
    }
}

impl Window {
    // Called with navigation held. A draft has a workspace but no actor, ticket
    // or session number. A stale native offer must fail its revision check.
    fn deselect(&self) -> Arc<Selection> {
        self.revoke_device();
        let mut current = self.selection.lock().unwrap();
        *current = Arc::new(current.deselected());
        current.clone()
    }

    // The mutation has committed. Never return to a deleted/archived actor
    // if opening another session (including persisting last_active) fails.
    fn after_removal(&self, core: &Service) -> Result<Arc<Selection>, String> {
        let empty = self.deselect();
        let store = empty
            .manager()?
            .active_store()
            .ok_or("No active workspace")?;
        match store.list().into_iter().find(|m| !m.archived) {
            Some(next) => self.navigate(core, &empty.root, Some(next.id), false, None),
            None => Ok(empty),
        }
    }

    fn navigate(
        &self,
        core: &Service,
        root: &Path,
        id: Option<i64>,
        new: bool,
        resolution: Option<(&Selection, bool)>,
    ) -> Result<Arc<Selection>, String> {
        let mut selection = if root.as_os_str().is_empty() {
            Selection::empty(core)
        } else {
            Selection::open(core, root, id, new, resolution, false)
        }
        .map_err(|e| e.to_string())?;
        // A repeated click refreshes the snapshot. Validate the live actor first:
        // an editor takeover or replacement can keep the same path and session id.
        if !new && resolution.is_none() && id == Some(selection.id) && selection.id > 0 {
            let current = self.selection.lock().unwrap();
            if current.root == selection.root
                && current.id == selection.id
                && Arc::ptr_eq(&current.manager, &selection.manager)
                && current
                    .view
                    .as_ref()
                    .zip(selection.view.as_ref())
                    .is_some_and(|(old, next)| old.instance() == next.instance())
            {
                return Ok(current.clone());
            }
        }
        self.revoke_device();
        let selected = {
            let mut current = self.selection.lock().unwrap();
            selection.revision = current.revision + 1;
            *current = Arc::new(selection);
            current.clone()
        };
        if new || !selected.root.as_os_str().is_empty() {
            core.windows.events.send(Arc::new(
                json!({"control":"workspace","root":selected.root}),
            ));
        }
        Ok(selected)
    }

    fn call(
        &self,
        core: &Arc<Service>,
        request: Call,
        handle: &tokio::runtime::Handle,
    ) -> Result<Value, String> {
        let Call {
            op,
            id,
            path,
            payload,
            request_id,
            instance,
            native,
        } = request;
        let job = core.gate.enter();
        let _settlement = if job.is_none() {
            Some(core.gate.settle().ok_or("正在退出，请稍后再试。")?)
        } else {
            None
        };
        let navigating = matches!(
            op.as_str(),
            "set_plugin_enabled"
                | "mcp_probe"
                | "trust_mcp"
                | "plugin_settings"
                | "plugin_install"
                | "plugin_uninstall"
                | "add_mcp"
                | "remove_mcp"
                | "recover_view"
                | "open"
                | "new"
                | "draft"
                | "switch_workspace"
                | "leave_office"
                | "remove_workspace"
                | "archive"
                | "delete"
                | "fork"
        );
        let _lock = (navigating || native.is_some()).then(|| self.navigation.lock().unwrap());
        let selected = self.selection.lock().unwrap().clone();
        let manager = selected.manager.clone();
        let _settings = matches!(
            op.as_str(),
            "save_app_config"
                | "get_app_config"
                | "set_default_prefs"
                | "set_appearance"
                | "desktop_preferences"
                | "execution_default"
                | "script_tool_default"
        )
        .then(|| core.settings.lock().map_err(|e| e.to_string()))
        .transpose()?;
        if matches!(
            op.as_str(),
            "workspace_setup"
                | "workspace_changes"
                | "subagent_transcript"
                | "pin"
                | "pin_global"
                | "rename"
                | "archive"
                | "link_root"
                | "unlink_root"
                | "set_link_access"
                | "linked_roots"
                | "remove_workspace"
        ) {
            if let Some(ref p) = path {
                let requested = Path::new(p);
                if !husk_host::office::is_office_root(requested)
                    && (op != "remove_workspace" || requested.exists())
                {
                    managed::workspace(requested).map_err(|e| e.to_string())?;
                }
            }
        }
        if op == "command" {
            let view = selected.check(path.as_deref(), id, instance)?;
            let cmd: UiCommand = serde_json::from_value(payload.ok_or("Missing command")?)
                .map_err(|e| e.to_string())?;
            if job.is_none() && !drain_command(&cmd) {
                return Err("正在退出，请稍后再试。".into());
            }
            let key = request_id
                .map(Ok)
                .unwrap_or_else(identity)
                .map_err(|e| e.to_string())?;
            if let Some(available) = native {
                if selected.revision != available.revision || instance != Some(view.instance()) {
                    return Err("窗口已切换".into());
                }
                return self.foreground(core, view, cmd, &key, available);
            }
            return view.window_command(cmd, &key, &core.generation, self.key.clone());
        }
        // A conflict blocks both an installer drain and an independent
        // shutdown. Only a decision for the current window's exact live
        // instance can settle it. A regular fork remains new work.
        let preserve = op == "fork"
            && payload
                .as_ref()
                .is_some_and(|p| p["preserve_conflict"] == true);
        let discard = op == "open"
            && payload
                .as_ref()
                .is_some_and(|p| p["discard_conflict"] == true);
        let resolution = if preserve || discard {
            let expected = instance.ok_or("缺少冲突会话实例，请刷新")?;
            selected.check(path.as_deref(), id, Some(expected))?;
            if !payload
                .as_ref()
                .is_some_and(|p| p["conflict_id"] == conflict_id(&core.generation, expected))
            {
                return Err("会话已切换，请重新检查冲突".into());
            }
            Some((selected.as_ref(), preserve))
        } else {
            None
        };
        if job.is_none() && resolution.is_none() && !read_or_settle(&op, payload.as_ref()) {
            return Err("正在退出，请稍后再试。".into());
        }
        match op.as_str() {
            "global_search" | "cancel_search" => self
                .search
                .run(
                    &core.windows.search,
                    &core.discovery.with_file_name("native"),
                    &selected,
                    payload.unwrap_or_default(),
                    op == "cancel_search",
                )
                .map_err(|e| e.to_string()),
            "device_image" => {
                let view = selected.check(path.as_deref(), id, instance)?;
                let args = payload.as_ref().ok_or("缺少截图标识")?;
                let name = args["name"].as_str().ok_or("缺少截图标识")?;
                let mut image = json!({"kind":"image", "name":name, "mime":"image/png"});
                if args["check_only"] == true {
                    Ok(if view.has_device_preview(name)? {
                        image
                    } else {
                        Value::Null
                    })
                } else {
                    image["data"] = Value::String(view.device_preview(name)?);
                    Ok(image)
                }
            }
            "receipt" | "ack_request" => {
                let target = husk_host::command::SessionTarget::parse(path.as_deref(), id)?;
                if !target.matches(&selected.root, selected.id) {
                    return Err("当前会话已切换".into());
                }
                let project = selected.project.as_ref().ok_or("No project")?;
                let args = payload.unwrap_or_default();
                let key = request_id
                    .as_deref()
                    .or_else(|| args["request_id"].as_str())
                    .ok_or("Missing request")?;
                if op == "receipt" {
                    return project
                        .host
                        .receipt(selected.id, "window", key, &core.generation);
                }
                project.host.acknowledge_request(
                    selected.id,
                    args["client_id"].as_str().ok_or("Missing client")?,
                    key,
                    args["turn"].as_str().ok_or("Missing turn")?,
                )?;
                Ok(Value::Null)
            }
            "window_focus" => {
                core.windows.events.focus(self.listener);
                Ok(Value::Null)
            }
            "desktop_preferences" => preferences::apply(
                &core.discovery.with_file_name("native"),
                payload.ok_or("Missing desktop preferences")?,
            )
            .map_err(|e| e.to_string()),
            "set_default_prefs" => core.update_defaults(&manager, payload.ok_or("缺少偏好设置")?),
            "device_settings" => core.device_settings(payload.unwrap_or_default(), job.is_none()),
            "config_path" => Ok(json!(husk_llm::AppConfig::default_path(
                husk_host::profile::model_dir(&core.paths.config_dir)
            ))),
            "ui_stats" => Ok(json!(selected.manager()?.ui_stats())),
            "execution" | "strategy" | "script_tool" | "resolve" => {
                use husk_host::code_mode::HostExecutionAction;
                let view = selected.check(path.as_deref(), id, instance)?;
                let args = payload.unwrap_or_default();
                selected.project.as_ref().ok_or("No project")?.execution(
                    view,
                    match op.as_str() {
                        "script_tool" => HostExecutionAction::SetScriptTool(
                            args["enabled"].as_bool().ok_or("Missing enabled")?,
                        ),
                        "strategy" => HostExecutionAction::SetScriptTool(
                            serde_json::from_value::<husk_host::code_mode::ExecutionStrategy>(
                                args["strategy"].clone(),
                            )
                            .map_err(|e| e.to_string())?
                            .script_tool_enabled(),
                        ),
                        "resolve" => HostExecutionAction::Resolve {
                            view_id: args["view_id"].as_str().ok_or("Missing view")?.into(),
                            revision: args["revision"].as_u64().ok_or("Missing revision")?,
                            decision: serde_json::from_value(args["decision"].clone())
                                .map_err(|e| e.to_string())?,
                        },
                        _ => HostExecutionAction::Status,
                    },
                )
            }
            "script_tool_default" | "execution_default" => {
                let value = payload.ok_or("Missing preference")?;
                let enabled = if op == "script_tool_default" {
                    value.as_bool().ok_or("Expected boolean")?
                } else {
                    husk_host::code_mode::ExecutionStrategy::parse(
                        value.as_str().ok_or("Missing strategy")?,
                    )
                    .map_err(|e| e.to_string())?
                    .script_tool_enabled()
                };
                core.update_defaults(&manager, json!({"script_tool_enabled":enabled}))?;
                Ok(json!(husk_host::prefs::load_default_preferences()))
            }
            "switch_workspace" => {
                let path = PathBuf::from(path.ok_or("Missing workspace")?);
                if let Some(links) = payload.as_ref().and_then(|v| v.get("links")) {
                    let checked = managed::workspace(&path).map_err(|e| e.to_string())?;
                    sessions::configure_links(&manager, &checked.to_string_lossy(), links)?;
                }
                let next = self.navigate(core, &path, None, false, None)?;
                husk_host::prefs::record_recent_workspace(&next.root, None);
                let mut view = self.snapshot(&next, core)?;
                let mgr = next.manager()?;
                view["root"] = json!(next.root);
                view["name"] = json!(mgr.workspace_name());
                view["sessions"] = sessions::workspace_switch_sessions(&mgr, payload.as_ref());
                Ok(view)
            }
            "remove_workspace" | "leave_office" => {
                let remove = op == "remove_workspace";
                let clear = if remove {
                    let root = PathBuf::from(path.ok_or("Missing workspace")?);
                    husk_host::prefs::remove_recent_workspace(&root);
                    selected.root == root
                } else {
                    if !husk_host::office::is_office_root(&selected.root) {
                        return Err("当前工作区已切换".into());
                    }
                    true
                };
                if clear {
                    self.navigate(core, Path::new(""), None, false, None)?;
                }
                if remove {
                    core.windows
                        .events
                        .send(Arc::new(json!({"control":"workspace"})));
                }
                Ok(json!({"removed_active":clear}))
            }
            "draft" | "new" | "open" | "fork" | "delete" => {
                if !sessions::workspace_paths_match(
                    path.as_deref().ok_or("Missing workspace")?,
                    &selected.root,
                ) {
                    return Err("工作区已切换".into());
                }
                let project = selected.project.as_ref().ok_or("No workspace")?;
                if op == "draft" {
                    self.deselect();
                    return Ok(Value::Null);
                }
                let mut chosen = None;
                if op != "new" {
                    let id = id.filter(|i| *i > 0).ok_or("Missing session")?;
                    if op == "delete" {
                        let warnings = project.host.delete(id)?;
                        core.windows.session_removed(&self.key, &selected.root, id);
                        sidebar::Mutation::for_op("delete").bump_now();
                        core.windows.events.send(Arc::new(
                            json!({"control":"workspace","root":selected.root,"deleted":id}),
                        ));
                        let next = if id == selected.id {
                            match self.after_removal(core) {
                                Ok(next) => next,
                                Err(error) => {
                                    return Ok(sessions::deletion_receipt(
                                        id,
                                        0,
                                        warnings,
                                        Err(error),
                                    ))
                                }
                            }
                        } else {
                            selected
                        };
                        return Ok(sessions::deletion_receipt(
                            id,
                            next.id,
                            warnings,
                            self.snapshot(&next, core),
                        ));
                    }
                    chosen = Some(if op == "fork" && !preserve {
                        selected
                            .manager()?
                            .fork_session(id)
                            .map_err(|e| e.to_string())?
                    } else {
                        id
                    });
                }
                let next = self.navigate(core, &selected.root, chosen, op == "new", resolution)?;
                let mut view = self.snapshot(&next, core)?;
                if op == "fork" {
                    view["id"] = json!(next.id);
                }
                Ok(view)
            }
            "recover_view" | "stream_status" | "ack_queue" => {
                let target = husk_host::command::SessionTarget::parse(path.as_deref(), id)?;
                if !target.matches(&selected.root, selected.id) {
                    return Err("当前会话已切换".into());
                }
                if op == "recover_view" {
                    if selected.view.is_none()
                        && !husk_host::external::editor_attached(&selected.root, selected.id)
                        && job.is_some()
                    {
                        let taken =
                            self.navigate(core, &selected.root, Some(selected.id), false, None)?;
                        return self.snapshot(&taken, core);
                    }
                    return self.snapshot(&selected, core);
                }
                let store = selected.manager()?.active_store().ok_or("No workspace")?;
                if op == "ack_queue" {
                    let token = payload
                        .as_ref()
                        .and_then(|v| v["claim"].as_u64())
                        .ok_or("Queue claim required")?;
                    store
                        .acknowledge_interrupted(selected.id, token)
                        .map_err(|e| e.to_string())?;
                    return Ok(json!({}));
                }
                let meta = store
                    .meta_checked(selected.id)
                    .map_err(|e| e.to_string())?
                    .ok_or("Session removed")?;
                let interrupted = selected
                    .project
                    .as_ref()
                    .ok_or("No project")?
                    .host
                    .interrupted(selected.id, &core.generation)?;
                // The actor publishes a save conflict before releasing the
                // claim. Sample its state after the leases, so a newly visible
                // interrupted item never comes with an earlier running state.
                let queue = store
                    .interrupted_queue(selected.id)
                    .map_err(|e| e.to_string())?;
                let stream = selected.stream(core)?;
                let mut status = json!({"stream":stream,"queue_revision":meta.queue_revision,
                    "interrupted_request_turns":interrupted.iter().map(|r| &r["turn"]).collect::<Vec<_>>(),
                    "editor_active":husk_host::external::editor_attached(&selected.root,selected.id),
                    "revision":husk_host::external::editor_history_revision(&store,selected.id).map(|v|format!("{v:016x}")),
                    "interrupted":queue});
                // The history file itself may be unreadable during a failed
                // save. Deliver changed review cards from the receipt journal
                // without reloading the transcript or repeatedly sending it.
                if status["stream"]["conflict"] == true
                    && payload
                        .as_ref()
                        .and_then(|p| p.get("review_turns"))
                        .is_some_and(|known| *known != status["interrupted_request_turns"])
                {
                    status["interrupted_requests"] = Value::Array(interrupted);
                }
                Ok(status)
            }
            "test_provider_config" => {
                handle.block_on(sessions::test_provider_config_op(payload, &core.paths))
            }
            "plugin_catalog" => handle.block_on(plugin_catalog::read(payload)),
            "plugin_list" => {
                let mut plugins = self.inventory(core, &selected)?;
                plugins.retain(|row| row["package"] == true);
                Ok(
                    json!({"plugins":plugins,"grantTarget":self.grant_target(&selected),"workspaceAvailable":selected.project.is_some()}),
                )
            }
            "reload_mcp" => {
                let project = selected.project.as_ref().ok_or("请先打开工作区")?;
                Ok(json!({"plugins":self.plugin_rows(&selected,project)?}))
            }
            "plugin_mentions" | "plugin_commands" | "mcp_probe" | "set_plugin_enabled"
            | "trust_mcp" => {
                let Some(project) = selected.project.as_ref() else {
                    if matches!(op.as_str(), "plugin_commands" | "plugin_mentions") {
                        return Ok(json!([]));
                    }
                    return Err("请先打开工作区".into());
                };
                let owner = Some(self.key.as_str());
                let instance = selected.view.as_ref().map_or(0, |v| v.instance());
                if op == "plugin_mentions" {
                    return Ok(json!(project.host.plugin_mentions(&self.key, instance)));
                }
                if op == "plugin_commands" {
                    return Ok(json!(project.host.plugin_commands(&self.key, instance)));
                }
                {
                    let args = payload.ok_or("缺少插件身份")?;
                    if args["grantTarget"] != self.grant_target(&selected) {
                        return Err("窗口或会话已切换，请刷新插件列表后重新授权".into());
                    }
                    let action = match op.as_str() {
                        "mcp_probe" => "reconnect",
                        "set_plugin_enabled"
                            if !args["enabled"].as_bool().ok_or("缺少启用状态")? =>
                        {
                            "disable"
                        }
                        _ => "enable",
                    };
                    let _grant = core.manifests.read().map_err(|e| e.to_string())?;
                    let result = project.host.change_scoped(&args, action, owner, instance)?;
                    if !core.windows.entries.lock().unwrap().contains_key(&self.key) {
                        project.host.revoke_window(&self.key);
                        return Err("窗口已断开".into());
                    }
                    core.windows
                        .events
                        .send(Arc::new(json!({"control":"plugins","root":selected.root})));
                    if op == "mcp_probe" {
                        return Ok(result);
                    }
                }
                Ok(json!({"plugins":self.plugin_rows(&selected,project)?}))
            }
            _ if automations::handles(&op) => {
                let _runtime = handle.enter();
                automations::dispatch(&op, payload, core)
            }
            _ if sidebar::handles(&op) => sidebar::dispatch(
                &manager,
                &op,
                path.as_deref(),
                id,
                payload,
                selected.id,
                &self.sidebar,
                core,
            ),
            _ => {
                if op == "model_info"
                    && payload.as_ref().and_then(|p| p["after_changes"].as_bool()) == Some(true)
                {
                    selected
                        .check(path.as_deref(), id, instance)?
                        .wait_for_settings()?;
                }
                if matches!(op.as_str(), "set_fast_mode" | "set_orch") {
                    selected.check(path.as_deref(), id, instance)?;
                }
                let archive = op == "archive"
                    && payload.as_ref().is_some_and(|p| p["archived"] == true)
                    && path
                        .as_ref()
                        .is_some_and(|p| sessions::workspace_paths_match(p, &selected.root))
                    && id == Some(selected.id);
                let changed = matches!(op.as_str(), "archive" | "pin" | "pin_global" | "rename");
                let appearance = op == "set_appearance";
                let settings = matches!(
                    op.as_str(),
                    "set_app_config" | "save_app_config" | "set_appearance"
                );
                let overview = op == "agent_overview";
                let runtime_info = op == "workspace_info";
                let edits_plugin = matches!(
                    op.as_str(),
                    "remove_mcp"
                        | "add_mcp"
                        | "plugin_install"
                        | "plugin_uninstall"
                        | "plugin_settings"
                );
                let _manifest = edits_plugin
                    .then(|| {
                        core.manifests
                            .try_write()
                            .map_err(|_| "其他窗口正在连接或编辑插件，请稍后再试")
                    })
                    .transpose()?;
                let refresh = if edits_plugin {
                    self.prepare_edit(
                        core,
                        &selected,
                        &op,
                        payload.as_ref().ok_or("缺少插件身份")?,
                    )?
                } else {
                    Vec::new()
                };
                let write_config = op == "save_app_config";
                let read_config = op == "get_app_config";
                // Keep model validation and revision checks under the same
                // lock as publication for every desktop window.
                let _model_lock = if (read_config || write_config)
                    && core.root.is_none()
                    && core.profile != "custom"
                {
                    let home = husk_host::profile::model_dir(&core.paths.config_dir);
                    let guard = locks::model_lock(home).map_err(|e| e.to_string())?;
                    crate::home::check_models(home).map_err(|e| e.to_string())?;
                    Some(guard)
                } else {
                    None
                };
                let original = if read_config || write_config {
                    Some(settings::revision(&core.paths)?)
                } else {
                    None
                };
                let payload = if write_config {
                    let mut input = payload.ok_or("缺少设置内容")?;
                    if input["revision"].as_str() != original.as_deref() {
                        return Err(
                            "其他窗口或外部程序已更新模型配置，请重新打开设置后再保存".into()
                        );
                    }
                    Some(input["config"].take())
                } else {
                    payload
                };
                let mut result = if op == "plugin_uninstall" {
                    let args = payload.ok_or("缺少插件身份")?;
                    let root = if selected.project.is_some() {
                        &selected.root
                    } else {
                        &core.paths.config_dir
                    };
                    SessionManager::remove_plugin(
                        root,
                        args["id"].as_str().ok_or("缺少插件 ID")?,
                        args["source"].as_str().ok_or("缺少插件来源")?,
                        &core.paths,
                    )?;
                    json!({"success":true})
                } else if matches!(op.as_str(), "plugin_install" | "plugin_settings") {
                    let mut args = payload.ok_or("缺少插件清单")?;
                    let manifest = if op == "plugin_settings" {
                        let root = if selected.project.is_some() {
                            &selected.root
                        } else {
                            &core.paths.config_dir
                        };
                        let (_, mut value) = husk_host::plugins::selected_manifest(
                            root,
                            &core.paths,
                            args["id"].as_str().ok_or("缺少插件 ID")?,
                            args["source"].as_str().ok_or("缺少插件来源")?,
                        )?;
                        let before = value["settings"].as_object().ok_or("插件没有配置项")?;
                        let next = args["settings"].as_object().ok_or("无效的插件配置")?;
                        if value["schemaVersion"] != 2
                            || next.len() != before.len()
                            || !next.keys().all(|k| before.contains_key(k))
                        {
                            return Err("无效的插件配置".into());
                        }
                        value["settings"] = args["settings"].take();
                        value
                    } else {
                        args["manifest"].take()
                    };
                    if args["id"] != manifest["id"] {
                        return Err("插件 ID 不匹配".into());
                    }
                    let workspace = if args["repoLocal"] == true {
                        selected.project.as_ref().ok_or("请先打开工作区")?;
                        Some(selected.root.as_path())
                    } else {
                        None
                    };
                    WorkspaceCore::install_plugin(
                        &core.paths,
                        workspace,
                        args["source"].as_str(),
                        manifest,
                    )?;
                    json!({"success":true})
                } else {
                    sessions::dispatch(
                        manager,
                        op,
                        id,
                        path,
                        payload,
                        selected.id,
                        &core.paths,
                        handle,
                    )?
                };
                if runtime_info {
                    result["runtime"]["loaded_workspaces"] =
                        json!(core.projects.lock().unwrap().len());
                    result["runtime"]["protocol"] = json!(VERSION);
                    result["runtime"]["format"] = json!(FORMAT);
                    result["runtime"]["worker_issue"] = json!(core.runtime.as_ref().err());
                }
                if let Some(original) = original {
                    let current = settings::revision(&core.paths)?;
                    if read_config && current != original {
                        return Err("配置已变化，请重新加载".into());
                    }
                    if write_config {
                        core.refresh_models();
                    }
                    result["revision"] = json!(current);
                }
                if overview {
                    result["grantTarget"] = json!(self.grant_target(&selected));
                    if let Some(project) = selected.project.as_ref() {
                        result["plugins"] = json!(self.plugin_rows(&selected, project)?);
                    }
                }
                if edits_plugin {
                    // A changed manifest invalidates grants in every loaded
                    // workspace. Closed ones revalidate before their next use.
                    for project in refresh {
                        project.host.plugin_overview(None, 0)?;
                    }
                    core.windows
                        .events
                        .send(Arc::new(json!({"control":"plugins"})));
                }
                if changed || settings {
                    core.windows.events.send(Arc::new(
                        json!({"control":if settings{"settings"}else{"workspace"}, "appearance":appearance}),
                    ));
                }
                if archive {
                    result["active"] = match self.after_removal(core) {
                        Ok(next) => json!(next.id),
                        Err(error) => {
                            let mut warnings = result["warnings"].take();
                            if !warnings.is_array() {
                                warnings = json!([]);
                            }
                            warnings.as_array_mut().unwrap().push(json!(error));
                            result["warnings"] = warnings;
                            json!(0)
                        }
                    };
                    result["switched"] = json!(true);
                }
                Ok(result)
            }
        }
    }

    fn snapshot(&self, sel: &Selection, core: &Service) -> Result<Value, String> {
        if sel.id == 0 {
            return Ok(json!({"active":0,"history":[],"editor_active":false}));
        }
        let store = sel.manager()?.active_store().ok_or("No active workspace")?;
        let stream = sel.stream(core)?;
        let local = sel.manager()?.conflict_history(sel.id);
        let mut view = sessions::session_view(&store, sel.id, local.as_deref())?;
        if sel.view.is_some() {
            if let Some(rows) = view["history"].as_array_mut() {
                sel.manager()?.display_device_previews(sel.id, rows);
            }
        }
        view["stream"] = json!(stream);
        view["editor_active"] = json!(sel.view.is_none());
        if let Some(project) = &sel.project {
            view["interrupted_requests"] =
                json!(project.host.interrupted(sel.id, &core.generation)?);
        }
        Ok(view)
    }
}

fn drain_command(cmd: &UiCommand) -> bool {
    match cmd {
        UiCommand::SetQueuedAt {
            expected, items, ..
        }
        | UiCommand::SetQueued { expected, items } => {
            let mut old = expected.iter();
            items.len() < expected.len() && items.iter().all(|item| old.any(|v| v == item))
        }
        UiCommand::Cancel
        | UiCommand::ToolDecision { .. }
        | UiCommand::ChildDecision { .. }
        | UiCommand::AnswerQuestion { .. }
        | UiCommand::StopChild { .. }
        | UiCommand::StopChildren
        | UiCommand::RevokeSessionTool { .. } => true,
        _ => false,
    }
}

pub(super) fn bump_sidebar_revision() {
    sidebar::Mutation::for_op("new").bump_now();
}

fn read_or_settle(op: &str, payload: Option<&Value>) -> bool {
    if op == "switch_workspace" && payload.is_some_and(|v| v.get("links").is_some()) {
        return false;
    }
    // A save during drain must be a pure revocation. The policy owner
    // compares the full normalized settings under the live-device lock.
    (op == "device_settings"
        && payload.is_some_and(|p| matches!(p["action"].as_str(), Some("get" | "save"))))
        || (op == "set_plugin_enabled" && payload.is_some_and(|p| p["enabled"] == false))
        || op == "automation_stop"
        || (op == "automation_toggle" && payload.is_some_and(|p| p["enabled"] == false))
        || matches!(
            op,
            "automation_list"
                | "automation_runs"
                | "workspace_info"
                | "draft"
                | "agent_overview"
                | "open"
                | "switch_workspace"
                | "stream_status"
                | "recover_view"
                | "ack_queue"
                | "ui_stats"
                | "window_focus"
                | "semantic_cancel"
                | "cancel_search"
                | "semantic_progress"
                | "receipt"
                | "device_image"
                | "ack_request"
                | "execution"
                | "resolve"
                | "model_info"
                | "list"
                | "history_page"
                | "history_raw"
                | "active_children"
                | "bg_list"
                | "bg_logs"
                | "get_appearance"
                | "get_default_prefs"
                | "get_onboarding_state"
        )
        || sidebar::handles(op)
        || (op == "bg_control"
            && payload.is_some_and(|p| p["action"] == "kill" || p["action"] == "remove"))
}
