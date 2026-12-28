use super::*;
#[derive(Clone, Serialize, Deserialize, Default, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct Config {
    pub enabled: bool,
    pub block_agent: bool,
    // Preserve the former element-highlight opt-out.
    #[serde(alias = "disableHighlight")]
    pub disable_cursor: bool,
    pub disable_smooth: bool,
    pub disable_click_feedback: bool,
}
pub type Listener = Box<dyn Fn(Value) + Send + Sync>;
pub(super) struct Service {
    pub(super) settings: RwLock<Config>,
    pub(super) listener: Listener,
    pub(super) slots: Mutex<HashMap<(PathBuf, i64), Arc<Slot>>>,
}
pub(super) static SERVICE: OnceLock<Service> = OnceLock::new();
/// A native driver only applies a public, daemon-owned snapshot.
pub fn init(config: Config, listener: Listener) {
    let _ = SERVICE.set(Service {
        settings: RwLock::new(config),
        listener,
        slots: Mutex::new(HashMap::new()),
    });
}
pub fn apply(c: Config) -> Result<(), String> {
    let hub = SERVICE.get().ok_or("浏览器服务未启动")?;
    {
        let mut current = hub.settings.write().unwrap();
        if *current == c {
            return Ok(());
        }
        *current = c.clone();
    }
    if !c.enabled {
        retire_all()
    } else if c.block_agent || c.disable_cursor {
        let slots: Vec<_> = hub.slots.lock().unwrap().values().cloned().collect();
        for slot in slots {
            if c.block_agent {
                slot.cancel_task();
            } else {
                slot.page.lock().unwrap().clear_cursor();
            }
        }
    }
    (hub.listener)(json!({"settings":true,"enabled":c.enabled}));
    Ok(())
}
pub fn current() -> Config {
    SERVICE
        .get()
        .map(|s| s.settings.read().unwrap().clone())
        .unwrap_or_default()
}
pub fn enabled() -> bool {
    SERVICE
        .get()
        .is_some_and(|s| s.settings.read().unwrap().enabled)
}

pub fn agent_enabled() -> bool {
    SERVICE.get().is_some_and(|s| {
        let settings = s.settings.read().unwrap();
        settings.enabled && !settings.block_agent
    })
}
