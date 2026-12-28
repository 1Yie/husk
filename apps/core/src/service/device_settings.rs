//! The profile owner is the only authority for device policy. Opening a
//! native channel, persisting a change and revoking live links are serialized.
//! No driver, credentials or screenshots travel with a settings snapshot.
use super::*;
use husk_host::{browser, desktop::ComputerSettings, device::Link};
use sha2::{Digest, Sha256};
use std::sync::{Mutex, Weak};

#[derive(Clone, Copy, Deserialize, PartialEq, Debug)]
#[serde(rename_all = "lowercase")]
enum Kind {
    Computer,
    Browser,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Edit {
    kind: Kind,
    action: String,
    config: Option<Value>,
}

#[derive(Debug)]
struct Grant {
    link: Weak<Link>,
    computer: bool,
    browser: bool,
    selected: Option<Kind>,
}

#[derive(Default, Debug)]
struct LiveLinks(Vec<Grant>);

impl LiveLinks {
    fn prune(&mut self) {
        self.0
            .retain(|g| g.link.upgrade().is_some_and(|l| !l.is_closed()));
    }
    fn computer_busy(&self) -> bool {
        self.0.iter().any(|g| {
            g.selected == Some(Kind::Computer)
                && g.link.upgrade().is_some_and(|link| !link.is_closed())
        })
    }
    fn offered(&self, link: &Weak<Link>, kind: Kind) -> Option<usize> {
        let index = self.0.iter().position(|g| Weak::ptr_eq(&g.link, link))?;
        let grant = &self.0[index];
        if let Some(selected) = grant.selected {
            return (selected == kind).then_some(index);
        }
        match kind {
            Kind::Browser if grant.browser => Some(index),
            Kind::Computer if grant.computer && !self.computer_busy() => Some(index),
            _ => None,
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Capabilities {
    pub(super) revision: u64,
    browser: bool,
    computer: bool,
}

// The sender belongs exclusively to the original window's event connection.
// Only the first authorized tool call may allocate its native channel.
struct Foreground {
    live: Arc<Mutex<LiveLinks>>,
    link: Weak<Link>,
    ready: tokio::sync::mpsc::Sender<Value>,
    ticket: String,
}
impl std::fmt::Debug for Foreground {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Foreground").finish_non_exhaustive()
    }
}
impl husk_host::device::Offer for Foreground {
    fn available(&self, browser: bool) -> bool {
        self.live.lock().is_ok_and(|live| {
            live.offered(&self.link, Kind::from_browser(browser))
                .is_some()
        })
    }
    fn activate(&self, browser: bool) -> Result<(), String> {
        let mut live = self.live.lock().map_err(|e| e.to_string())?;
        let kind = Kind::from_browser(browser);
        let index = live
            .offered(&self.link, kind)
            .ok_or("设备已停用或正在使用中")?;
        let grant = &mut live.0[index];
        if !self.link.upgrade().is_some_and(|l| !l.is_closed()) {
            return Err("设备任务已结束".into());
        }
        if grant.selected.is_none() {
            grant.selected = Some(kind);
            self.ready
                .try_send(json!({
                    "control":"device_ready","ticket":self.ticket,"browser":browser
                }))
                .map_err(|_| "设备窗口已断开")?;
        }
        Ok(())
    }
}

pub(super) struct Devices {
    dir: PathBuf,
    live: Arc<Mutex<LiveLinks>>,
}

struct Document {
    path: PathBuf,
    stored: Value,
    public: Value,
    legacy: Option<String>,
}

impl Kind {
    fn from_browser(browser: bool) -> Self {
        if browser {
            Self::Browser
        } else {
            Self::Computer
        }
    }
    fn normalize(self, value: Value) -> Result<Value> {
        ensure!(value["enabled"].is_boolean(), "无效的设备开关");
        match self {
            Self::Computer => Ok(serde_json::to_value(serde_json::from_value::<
                ComputerSettings,
            >(value)?)?),
            Self::Browser => Ok(serde_json::to_value(serde_json::from_value::<
                browser::Config,
            >(value)?)?),
        }
    }
    fn name(self) -> &'static str {
        match self {
            Self::Computer => "computer",
            Self::Browser => "browser",
        }
    }
}
fn allowed(config: &Value) -> bool {
    config["enabled"] == true && config["blockAgent"] != true
}

// Both snapshots have been normalized for the same device. A drain may
// tighten either switch, but may never grant access or change preferences.
fn only_revokes(current: &Value, next: &Value) -> bool {
    let mut expected = current.clone();
    if next["enabled"] == false {
        expected["enabled"] = false.into();
    }
    if next["blockAgent"] == true {
        expected["blockAgent"] = true.into();
    }
    if expected == *current {
        return false;
    }
    expected.as_object_mut().unwrap().remove("revision");
    expected == *next
}

fn revoke(live: &mut LiveLinks, kind: Kind) {
    live.0.retain_mut(|grant| {
        let Some(link) = grant.link.upgrade().filter(|l| !l.is_closed()) else {
            return false;
        };
        if let Some(selected) = grant.selected {
            if selected != kind {
                return true;
            }
        } else {
            match kind {
                Kind::Browser => grant.browser = false,
                Kind::Computer => grant.computer = false,
            }
            if grant.browser || grant.computer {
                return true;
            }
        }
        link.close();
        false
    });
}

impl Devices {
    pub(super) fn new(dir: PathBuf) -> Self {
        Self {
            dir,
            live: Arc::default(),
        }
    }

    fn read(&self, kind: Kind) -> Result<Document> {
        husk_private_fs::private_dir(&self.dir)?;
        let path = self.dir.join(format!("{}.json", kind.name()));
        let (mut stored, revision) = match path.symlink_metadata() {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                (json!({"enabled":true}), "missing".to_string())
            }
            Err(e) => return Err(e.into()),
            Ok(_) => {
                let mut bytes = Vec::new();
                husk_private_fs::read_file(&path)?
                    .take(65537)
                    .read_to_end(&mut bytes)?;
                ensure!(bytes.len() <= 65536, "设备设置文件过大");
                let hash = Sha256::digest(&bytes)
                    .iter()
                    .map(|b| format!("{b:02x}"))
                    .collect();
                (serde_json::from_slice(&bytes)?, hash)
            }
        };
        let mut public = kind.normalize(stored.clone())?;
        public["revision"] = json!(revision);
        let mut legacy = None;
        if kind == Kind::Browser {
            let obj = stored.as_object_mut().context("Invalid browser settings")?;
            for name in ["endpoint", "legacyAccount"] {
                if let Some(value) = obj.remove(name) {
                    let account = value.as_str().context("Invalid legacy marker")?;
                    if !account.is_empty() {
                        ensure!(legacy.is_none(), "Duplicate legacy marker");
                        legacy = Some(account.to_string());
                    }
                }
            }
            obj.remove("disableHighlight");
        }
        Ok(Document {
            path,
            stored,
            public,
            legacy,
        })
    }

    pub(super) fn snapshot(&self) -> Value {
        let Ok(_guard) = self.live.lock() else {
            return Value::Null;
        };
        let mut out = json!({});
        for kind in [Kind::Browser, Kind::Computer] {
            if let Ok(doc) = self.read(kind) {
                out[kind.name()] = doc.public;
            }
        }
        out
    }

    fn write(
        &self,
        mut doc: Document,
        edit: Edit,
        draining: bool,
        live: &mut LiveLinks,
    ) -> Result<Document> {
        let kind = edit.kind;
        let config = edit.config.context("缺少要修改的设置")?;
        ensure!(
            config.get("legacyAccount").is_none() && config.get("endpoint").is_none(),
            "禁止修改旧版凭据标记"
        );
        ensure!(
            config["revision"] == doc.public["revision"],
            "设备设置已被其他窗口修改，请刷新后重试"
        );
        let next = match edit.action.as_str() {
            "save" => {
                let next = kind.normalize(config)?;
                ensure!(
                    !draining || only_revokes(&doc.public, &next),
                    "正在退出，暂时只能关闭控制或禁止智能体操作。"
                );
                // Stop existing claims after validation, before any fallible
                // disk I/O. A failed save still reports an error to the UI.
                if !allowed(&next) {
                    revoke(live, kind);
                }
                next
            }
            "clearLegacy" if kind == Kind::Browser && !draining => {
                if let Some(account) = doc.legacy.take() {
                    // Only a marker from the private profile may name an
                    // account. The renderer cannot set or read the name.
                    match keyring::Entry::new("Husk Browser Pilot", &account)
                        .and_then(|entry| entry.delete_credential())
                    {
                        Ok(()) | Err(keyring::Error::NoEntry) => (),
                        Err(_) => anyhow::bail!("系统钥匙串未能删除旧令牌"),
                    }
                }
                kind.normalize(doc.public)?
            }
            _ => anyhow::bail!("未知设备设置操作"),
        };
        doc.stored
            .as_object_mut()
            .context("Invalid settings")?
            .extend(next.as_object().unwrap().clone());
        if let Some(account) = doc.legacy {
            doc.stored["legacyAccount"] = json!(account);
        }
        doc.stored["_version"] = json!(shell::identity()?);
        let bytes = serde_json::to_vec_pretty(&doc.stored)?;
        ensure!(bytes.len() <= 65536, "设备设置文件过大");
        let mut temp = tempfile::NamedTempFile::new_in(&self.dir)?;
        std::io::Write::write_all(&mut temp, &bytes)?;
        temp.as_file().sync_all()?;
        temp.persist(doc.path)?;
        crate::format::sync(&self.dir)?;
        self.read(kind)
    }
}

impl Service {
    pub(super) fn device_settings(&self, args: Value, draining: bool) -> Result<Value, String> {
        let edit: Edit = serde_json::from_value(args).map_err(|e| e.to_string())?;
        let kind = edit.kind;
        let mut live = self.devices.live.lock().map_err(|e| e.to_string())?;
        let mut doc = self.devices.read(kind);
        let changed = edit.action != "get";
        if changed {
            doc = doc.and_then(|old| self.devices.write(old, edit, draining, &mut live));
        }
        // Includes a partial persist (e.g. parent fsync failed). If the
        // policy is unreadable never keep an earlier grant alive.
        let current = doc.as_ref().ok().map(|d| allowed(&d.public));
        if current != Some(true)
            && (!changed || !self.devices.read(kind).is_ok_and(|d| allowed(&d.public)))
        {
            revoke(&mut live, kind);
        }
        if changed {
            self.windows.events.send(Arc::new(
                json!({"control":"device_settings","kind":kind.name()}),
            ));
        }
        let result = doc.map_err(|e| e.to_string())?;
        Ok(json!({"config":result.public,"legacy":result.legacy.is_some()}))
    }

    pub(super) fn offer_devices(
        &self,
        link: &Arc<Link>,
        available: Capabilities,
        ticket: String,
        ready: tokio::sync::mpsc::Sender<Value>,
    ) {
        // An unreadable setting disables only that family. A chat prompt
        // still goes through when the entire native service is unavailable.
        let Ok(mut live) = self.devices.live.lock() else {
            link.close();
            return;
        };
        live.prune();
        let enabled = |kind| self.devices.read(kind).is_ok_and(|d| allowed(&d.public));
        let computer = available.computer && enabled(Kind::Computer);
        let browser = available.browser && enabled(Kind::Browser);
        if !computer && !browser {
            link.close();
            return;
        }
        live.0.push(Grant {
            link: Arc::downgrade(link),
            computer,
            browser,
            selected: None,
        });
        link.offer(Box::new(Foreground {
            live: self.devices.live.clone(),
            link: Arc::downgrade(link),
            ticket,
            ready,
        }));
    }

    pub(super) fn submit_device(
        &self,
        view: &SessionView,
        text: String,
        client: &str,
        key: &str,
        caller: Option<String>,
        retry: bool,
    ) -> Result<Value, String> {
        let receipt = view.checked_request(
            if retry {
                "device_retry"
            } else {
                "device_prompt"
            },
            text,
            client,
            key,
            &self.generation,
            caller,
            |link| {
                let kind = Kind::from_browser(link.explicit_target().ok_or("请指定设备")?);
                let mut live = self.devices.live.lock().map_err(|e| e.to_string())?;
                live.prune();
                let doc = self.devices.read(kind).map_err(|e| e.to_string())?;
                if !allowed(&doc.public) {
                    return Err("设备控制已关闭或禁止智能体操作".into());
                }
                if kind == Kind::Computer && live.computer_busy() {
                    return Err("另一窗口正在控制电脑".into());
                }
                live.0.push(Grant {
                    link: Arc::downgrade(link),
                    computer: kind == Kind::Computer,
                    browser: kind == Kind::Browser,
                    selected: Some(kind),
                });
                Ok(())
            },
        )?;
        Ok(receipt)
    }
}
