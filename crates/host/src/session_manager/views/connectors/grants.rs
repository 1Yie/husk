//! Workspace grants are private to the selected profile. Exact digests only.
//! Session, connection, process and one-shot grants never reach disk.
use super::*;
use std::io::Write;

type Saved = BTreeMap<String, String>;

impl Connectors {
    fn file(&self) -> PathBuf {
        let name = hex(Sha256::digest(self.root.as_os_str().as_encoded_bytes()));
        self.paths
            .config_dir
            .join("connector-grants")
            .join(format!("{name}.json"))
    }
    pub(super) fn saved(&self) -> Result<Saved, String> {
        let path = self.file();
        if path.is_symlink() || path.parent().unwrap().is_symlink() {
            return Err("授权目录不可使用链接".into());
        }
        if !path.try_exists().map_err(|e| e.to_string())? {
            return Ok(Saved::new());
        }
        husk_private_fs::check_dir(path.parent().unwrap()).map_err(|_| "授权目录必须私有")?;
        let file = husk_private_fs::read_file(&path).map_err(|_| "授权文件不可共享或重定向")?;
        use std::io::Read;
        let mut data = Vec::new();
        file.take(1024 * 1024)
            .read_to_end(&mut data)
            .map_err(|e| e.to_string())?;
        if data.len() >= 1024 * 1024 {
            return Err("授权文件过大".into());
        }
        serde_json::from_slice(&data).map_err(|_| "授权文件已损坏，已拒绝使用".into())
    }
    pub(super) fn save(&self, values: &Saved) -> Result<(), String> {
        let path = self.file();
        let dir = path.parent().unwrap();
        if path.is_symlink() {
            return Err("授权文件不可使用链接".into());
        }
        husk_private_fs::private_dir(dir).map_err(|e| e.to_string())?;
        let mut tmp = tempfile::NamedTempFile::new_in(dir).map_err(|e| e.to_string())?;
        tmp.write_all(&serde_json::to_vec(values).map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string())?;
        tmp.as_file().sync_all().map_err(|e| e.to_string())?;
        tmp.persist(&path).map_err(|e| e.to_string())?;
        #[cfg(unix)]
        std::fs::File::open(dir)
            .and_then(|d| d.sync_all())
            .map_err(|e| e.to_string())?;
        Ok(())
    }
}

impl WorkspaceCore {
    pub fn connector_borrowed(&self, source: &str) -> bool {
        self.connectors
            .live
            .read()
            .unwrap()
            .get(source)
            .is_some_and(|l| !matches!(l.scope, Scope::Workspace) && !*l.revoked.borrow())
    }

    /// Only a desktop opening the workspace may resume persistent grants.
    pub fn resume_connectors(&self) -> Result<(), String> {
        let c = &self.connectors;
        let mut r = c.registry.lock().unwrap();
        if r.restored {
            return Ok(());
        }
        let mut saved = c.saved()?;
        let mut dirty = false;
        if !saved.is_empty() {
            let mut found = c.discover();
            saved.retain(|source, revision| {
                let Some(candidate) = found
                    .remove(source)
                    .filter(|v| v.error.is_none() && v.revision == *revision)
                else {
                    dirty = true;
                    return false;
                };
                if let Err(e) = self.install(source, candidate, Scope::Workspace, false) {
                    r.errors.insert(source.to_owned(), e);
                }
                true
            });
        }
        if dirty {
            c.save(&saved)?;
        }
        r.restored = true;
        Ok(())
    }

    fn install(
        &self,
        source: &str,
        candidate: identity::Candidate,
        scope: Scope,
        persist: bool,
    ) -> Result<(), String> {
        let c = &self.connectors;
        if c.live
            .read()
            .unwrap()
            .iter()
            .any(|(s, l)| s != source && l.available() && l.manifest.id == candidate.manifest.id)
        {
            return Err("同名插件已启用".into());
        }
        if matches!(scope, Scope::Once(..)) {
            let m = &candidate.manifest;
            if m.entry.is_none()
                || !m.capabilities.hooks.is_empty()
                || !m.capabilities.context_providers.is_empty()
                || m.capabilities
                    .commands
                    .iter()
                    .any(|cmd| !cmd.action.starts_with("tool:"))
            {
                return Err("单次授权仅适用于工具调用".into());
            }
        }
        if !self.idle() {
            return Err(BUSY.into());
        }
        let item = c.connect(candidate, scope)?;
        if !c
            .discover()
            .get(source)
            .is_some_and(|v| v.error.is_none() && v.revision == item.revision)
        {
            return Err(STALE.into());
        }
        let mgr = self.manager.lock().map_err(|e| e.to_string())?;
        if !mgr.handles.values().all(Self::can_stop) {
            return Err(BUSY.into());
        }
        if let Scope::Session(instance) | Scope::Once(_, instance) = item.scope {
            if !mgr
                .handles
                .values()
                .any(|h| h.lifecycle.live() && h.lifecycle.instance() == instance)
            {
                return Err(STALE.into());
            }
        }
        if persist {
            let mut saved = c.saved()?;
            if matches!(item.scope, Scope::Workspace) {
                saved.insert(source.into(), item.revision.clone());
                c.save(&saved)?;
            } else if saved.remove(source).is_some() {
                c.save(&saved)?;
            }
        }
        if let Some(old) = c.live.write().unwrap().insert(source.into(), item) {
            old.revoke();
        }
        Ok(())
    }
    pub fn revoke_window(&self, key: &str) {
        // Serialize against a handshake that may be publishing just as the
        // owning connection dies. A stale request cannot publish afterwards.
        let c = &self.connectors;
        let _guard = c.registry.lock().unwrap();
        c.retire(|l| matches!(&l.scope,Scope::Client(k)|Scope::Once(k,_) if k==key));
    }

    pub fn change_connector(
        &self,
        source: String,
        revision: String,
        expected: u64,
        action: &str,
    ) -> Result<Value, String> {
        self.change_scoped(
            &json!({"source":source,"revision":revision,"epoch":expected}),
            action,
            None,
            0,
        )?;
        Ok(json!(true))
    }

    pub fn change_scoped(
        &self,
        args: &Value,
        action: &str,
        caller: Option<&str>,
        instance: u64,
    ) -> Result<Value, String> {
        let source = args["source"].as_str().ok_or(STALE)?;
        let revision = args["revision"].as_str().ok_or(STALE)?;
        let c = &self.connectors;
        let mut r = c.registry.lock().unwrap();
        if Some(r.epoch) != args["epoch"].as_u64() {
            return Err(STALE.into());
        }
        let active = c.live.read().unwrap().get(source).cloned();
        let mut found = c.discover();
        let candidate = found.remove(source);
        if caller.is_some()
            && args["id"].as_str()
                != candidate
                    .as_ref()
                    .map(|v| v.manifest.id.as_str())
                    .or_else(|| active.as_ref().map(|v| v.manifest.id.as_str()))
        {
            return Err(STALE.into());
        }
        match action {
            "disable" => {
                if active
                    .as_ref()
                    .is_some_and(|l| !l.scope.permits(caller, instance))
                {
                    return Err("此授权由其他窗口或会话持有".into());
                }
                let mut saved = c.saved()?;
                if !active.as_ref().is_some_and(|l| l.revision == revision)
                    && !saved.get(source).is_some_and(|s| s == revision)
                {
                    return Err(STALE.into());
                }
                if saved.remove(source).is_some() {
                    c.save(&saved)?;
                }
                if let Some(old) = c.live.write().unwrap().remove(source) {
                    old.revoke();
                }
            }
            "enable" | "reconnect" => {
                let candidate = candidate
                    .filter(|entry| entry.revision == revision)
                    .ok_or(STALE)?;
                let scope = if action == "reconnect" {
                    match active.as_ref() {
                        Some(l)
                            if l.revision == revision
                                && !l.used.load(Ordering::Acquire)
                                && !*l.revoked.borrow()
                                && l.scope.permits(caller, instance) =>
                        {
                            l.scope.clone()
                        }
                        // A transient startup failure leaves no live binding. A
                        // matching persisted grant is sufficient only for the
                        // desktop in this workspace, never for a temporary scope.
                        None if caller.is_some()
                            && candidate.error.is_none()
                            && c.saved()?.get(source).is_some_and(|v| v == revision) =>
                        {
                            Scope::Workspace
                        }
                        _ => return Err(STALE.into()),
                    }
                } else {
                    if active
                        .as_ref()
                        .is_some_and(|l| l.available() && l.revision == revision)
                    {
                        return Err(STALE.into());
                    }
                    match caller {
                        None => Scope::Process,
                        Some(key) => match args["scope"].as_str().unwrap_or("client") {
                            "workspace" => Scope::Workspace,
                            "client" => Scope::Client(key.into()),
                            "session" if instance > 0 => Scope::Session(instance),
                            "once" if instance > 0 => Scope::Once(key.into(), instance),
                            _ => return Err("无效授权范围".into()),
                        },
                    }
                };
                if let Err(e) = self.install(source, candidate, scope, action != "reconnect") {
                    r.errors.insert(source.to_string(), e.clone());
                    return Err(e);
                }
            }
            _ => return Err(STALE.into()),
        }
        r.errors.remove(source);
        r.epoch += 1;
        drop(r);
        if action == "reconnect" && caller.is_some() {
            let items = self.plugin_overview(caller, instance)?;
            let row = items.iter().find(|p| p["dir"] == source).ok_or(STALE)?;
            return Ok(
                json!({"ok":row["connected"],"serverVersion":row["serverVersion"],"tools":row["tools"],"error":row["error"]}),
            );
        }
        Ok(json!(true))
    }
}
