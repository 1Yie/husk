//! Desktop-only built-ins. Never inherit browser authority into a child context.
mod files;
mod page;
mod settings;
mod tabs;
pub use agent_browser::{allowed_web_url, PageReply, CURSOR_SCRIPT, SCRIPT};
use agent_kernel::permissions::CallRisk;
use agent_kernel::tools::registry::{
    Review, ToolClass, ToolCtx, ToolError, ToolRegistry, ToolResult, ToolSpec,
};
use futures::FutureExt;
pub(crate) use page::begin_page_task;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex, OnceLock, RwLock,
    },
    time::Duration,
};
use tokio::sync::Mutex as AsyncMutex;

pub(crate) use settings::agent_enabled;
use settings::SERVICE;
pub use settings::{configure, enabled, init, Config};

pub struct Slot {
    root: PathBuf,
    id: i64,
    changed: tokio::sync::Notify,
    retired: AtomicBool,
    page: Mutex<page::Page>,
    page_action: AsyncMutex<()>,
}
impl Slot {
    fn new(root: PathBuf, id: i64) -> Self {
        Self {
            root,
            id,
            changed: Default::default(),
            retired: AtomicBool::new(false),
            page: Mutex::default(),
            page_action: AsyncMutex::default(),
        }
    }
    fn event(&self, status: &str, open: bool) {
        if let Some(h) = SERVICE.get() {
            (h.listener)(json!({"root":self.root,"id":self.id,"status":status,"open":open}))
        }
    }
    fn retire(&self) {
        self.retired.store(true, Ordering::Release);
        self.cancel_task();
        self.event("closed", false);
    }
}
pub fn slot(root: &Path, id: i64) -> Result<Arc<Slot>, String> {
    lookup(root, id, true).ok_or_else(|| "请先在设置中启用浏览器".into())
}
fn lookup(root: &Path, id: i64, create: bool) -> Option<Arc<Slot>> {
    let hub = SERVICE.get()?;
    let mut slots = hub.slots.lock().unwrap();
    let key = (root.to_owned(), id);
    if create && enabled() {
        return Some(
            slots
                .entry(key)
                .or_insert_with(|| Arc::new(Slot::new(root.to_owned(), id)))
                .clone(),
        );
    }
    slots.get(&key).cloned()
}
pub fn remove(root: &Path, id: Option<i64>) {
    if let Some(hub) = SERVICE.get() {
        hub.slots.lock().unwrap().retain(|(r, i), slot| {
            if r != root || id.is_some_and(|id| *i != id) {
                return true;
            }
            slot.retire();
            false
        })
    }
}
pub fn peek_slot(root: &Path, id: i64) -> Option<Arc<Slot>> {
    lookup(root, id, false)
}
pub(crate) fn deactivate(root: &Path, id: i64) {
    if let Some(slot) = lookup(root, id, false) {
        slot.cancel_task();
        slot.event("deactivated", false);
    }
}
pub fn hide_page(root: &Path, id: i64, label: &str, covered: bool) {
    if let Some(slot) = lookup(root, id, false) {
        if covered {
            slot.cover_page(label)
        } else {
            slot.hide_page(label)
        }
    }
}
pub async fn shutdown() {
    if let Some(hub) = SERVICE.get() {
        let slots = std::mem::take(&mut *hub.slots.lock().unwrap());
        for s in slots.values() {
            s.retire()
        }
    }
}
#[derive(Default)]
struct Binding(Mutex<Option<(Arc<Slot>, u64)>>);

pub(crate) fn install(registry: &mut ToolRegistry, ctx: &mut ToolCtx, id: i64) {
    if id <= 0 || SERVICE.get().is_none() {
        return;
    }
    let binding = Arc::new(Binding::default());
    ctx.ext.insert(binding.clone());
    ctx.ext
        .insert(Arc::new(agent_coding::policy::BrowserAvailable(Box::new(
            move || settings::agent_enabled() && binding.0.lock().unwrap().is_some(),
        ))));
    register_specs(registry);
}

fn register_specs(registry: &mut ToolRegistry) {
    for (name, schema) in agent_browser::catalog(cfg!(target_os = "macos")) {
        let files = matches!(name, "browser_screenshot" | "browser_download");
        let readonly = matches!(
            name,
            "browser_snapshot" | "browser_find" | "browser_wait" | "browser_extract"
        );
        let review: Option<Arc<dyn Fn(&Value, &Arc<ToolCtx>) -> Review + Send + Sync>> = if readonly
        {
            None
        } else if name == "browser_screenshot" {
            Some(Arc::new(|_, _| Review {
                risk: CallRisk::Normal,
                action: Some("screenshot".into()),
                ..Default::default()
            }))
        } else {
            Some(Arc::new(move |args, _| {
                let summary = match name {
                    "browser_upload" => args
                        .get("file")
                        .and_then(|v| v.as_str())
                        .map(|f| format!("browser_upload {f}")),
                    "browser_open" | "browser_navigate" => args
                        .get("url")
                        .and_then(|v| v.as_str())
                        .map(|u| format!("{name} {u}")),
                    _ => None,
                };
                Review {
                    risk: CallRisk::RequiresApproval,
                    action: Some(name.into()),
                    summary,
                    ..Default::default()
                }
            }))
        };
        registry.register(crate::control::guarded(ToolSpec {
            name,
            schema,
            readonly,
            class: if files {
                ToolClass::WorkspaceMutation
            } else {
                ToolClass::SessionMutation
            },
            network: matches!(
                name,
                "browser_open"
                    | "browser_navigate"
                    | "browser_act"
                    | "browser_upload"
                    | "browser_download"
            ),
            staged: false,
            review,
            cancel_aware: false,
            exec: Arc::new(move |args, ctx| {
                async move {
                    let binding = ctx
                        .ext
                        .get::<Binding>()
                        .filter(|_| ctx.depth == 0)
                        .and_then(|b| b.0.lock().unwrap().clone())
                        .ok_or_else(|| {
                            ToolError::Failed(
                                "Start a browser task in the current conversation.".into(),
                            )
                        })?;
                    binding
                        .0
                        .dispatch(binding.1, name, args)
                        .await
                        .map_err(ToolError::Failed)
                }
                .boxed()
            }),
        }));
    }
}
#[cfg(test)]
mod tests;
