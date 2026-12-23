use super::*;
#[derive(Clone, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct Config {
    pub enabled: bool,
    // Only persisted as a local migration marker. Never returned to the UI.
    #[serde(default, alias = "endpoint", skip_serializing_if = "String::is_empty")]
    legacy_account: String,
    pub block_agent: bool,
    // Preserve the former element-highlight opt-out.
    #[serde(alias = "disableHighlight")]
    pub disable_cursor: bool,
    pub disable_smooth: bool,
    pub disable_click_feedback: bool,
}
pub type Listener = Box<dyn Fn(Value) + Send + Sync>;
pub(super) struct Service {
    pub(super) file: PathBuf,
    pub(super) settings: RwLock<Config>,
    pub(super) listener: Listener,
    pub(super) slots: Mutex<HashMap<(PathBuf, i64), Arc<Slot>>>,
}
pub(super) static SERVICE: OnceLock<Service> = OnceLock::new();
static SAVING: AsyncMutex<()> = AsyncMutex::const_new(());
pub fn init(file: PathBuf, listener: Listener) {
    let config: Config = match std::fs::read(&file) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Config {
            enabled: true,

            ..Default::default()
        },
        Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_default(),
        Err(_) => Config::default(),
    };
    let _ = SERVICE.set(Service {
        file,
        settings: RwLock::new(config),
        listener,
        slots: Mutex::new(HashMap::new()),
    });
}
pub async fn configure(action: &str, mut c: Config) -> Result<Value, String> {
    let hub = SERVICE.get().ok_or("浏览器服务未启动")?;
    let _guard = SAVING.lock().await;
    let old = hub.settings.read().unwrap().clone();
    if action == "get" {
        let mut public = old;
        let legacy = !std::mem::take(&mut public.legacy_account).is_empty();
        return Ok(json!({"config":public,"legacy":legacy}));
    }
    if action == "clearLegacy" {
        let mut clean = old;
        let account = std::mem::take(&mut clean.legacy_account);
        if !account.is_empty() {
            // No password reads. The old account is from disk, never an IPC argument.
            match keyring::Entry::new("Husk Browser Pilot", &account)
                .and_then(|e| e.delete_credential())
            {
                Ok(()) | Err(keyring::Error::NoEntry) => (),
                Err(_) => return Err("系统钥匙串未能删除旧令牌".into()),
            }
            persist(hub, &clean)?;
            *hub.settings.write().unwrap() = clean;
        }
        return Ok(Value::Null);
    }
    c.legacy_account = old.legacy_account.clone();
    if action != "save" {
        return Err("未知设置操作".into());
    }
    persist(hub, &c)?;
    *hub.settings.write().unwrap() = c.clone();
    if !c.enabled {
        shutdown().await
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
    Ok(Value::Null)
}
pub fn enabled() -> bool {
    SERVICE
        .get()
        .is_some_and(|s| s.settings.read().unwrap().enabled)
}

fn persist(hub: &Service, c: &Config) -> Result<(), String> {
    let dir = hub.file.parent().ok_or("无配置目录")?;
    std::fs::create_dir_all(dir).map_err(|_| "无法创建配置目录")?;
    let mut file = tempfile::NamedTempFile::new_in(dir).map_err(|_| "无法创建设置文件")?;
    serde_json::to_writer(&mut file, &c).map_err(|_| "无法写入设置")?;
    file.persist(&hub.file).map_err(|_| "无法保存设置")?;
    Ok(())
}

pub(crate) fn agent_enabled() -> bool {
    SERVICE.get().is_some_and(|s| {
        let settings = s.settings.read().unwrap();
        settings.enabled && !settings.block_agent
    })
}
