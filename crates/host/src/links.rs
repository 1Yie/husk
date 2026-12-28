//! Linked workspaces — the host's one write path for directory grants.
//!
//! Workspace preferences are the only active source. Old session files stay
//! untouched and cannot silently widen another conversation's permissions.
//! The sidebar, approval cards and link tool share one hub.
//!
//! - a grant is validated before it is stored ([`crate::link_policy::validate`])
//!   and on reload. Replacing the granted directory with a symlink must not
//!   transfer access to the new target.
//! - every write is a locked read-modify-write, so a grant from the approval
//!   card cannot overwrite one the sidebar just made;
//! - a change refreshes **every live session of that workspace**, not only the
//!   one that asked. Otherwise `取消关联` would leave another window writing to
//!   a directory the user just revoked.
//!
//! The hub is per workspace and shared by `Arc`, resolved through
//! [`hub_for`] — the manager and each actor build their own view of it without
//! threading one more field through `SessionConfig`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, Weak};

use agent_capabilities::{LinkedRoot, LinkedRoots, RootAccess};
use husk_store::{LinkedRootPref, SessionStore};

use crate::link_policy;

/// One live session of the workspace, as the hub sees it.
struct Live {
    id: i64,
    roots: Weak<LinkedRoots>,
    notices: tokio::sync::mpsc::Sender<String>,
}

/// An unavailable stored path remains removable and has no effective access.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct LinkEntry {
    pub path: PathBuf,
    pub access: Option<String>,
}

/// The grants of one workspace, and the sessions reaching through them.
pub struct LinkHub {
    root: PathBuf,
    live: Mutex<Vec<Live>>,
}

impl LinkHub {
    /// The hub for `root`, shared with everyone else asking for the same
    /// workspace. A `Weak` registry: a hub nobody holds any more is rebuilt
    /// (with no sessions in it) rather than kept alive by the map.
    pub fn for_workspace(root: &Path) -> Arc<Self> {
        static HUBS: OnceLock<Mutex<HashMap<PathBuf, Weak<LinkHub>>>> = OnceLock::new();
        let canon = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
        let map = HUBS.get_or_init(|| Mutex::new(HashMap::new()));
        let mut map = map.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(hub) = map.get(&canon).and_then(Weak::upgrade) {
            return hub;
        }
        let hub = Arc::new(Self {
            root: canon.clone(),
            live: Mutex::new(Vec::new()),
        });
        // Workspaces come and go over a long-lived process; drop the hubs
        // nobody holds any more instead of letting the map grow by one entry
        // per workspace ever opened.
        if map.len() > 32 {
            map.retain(|_, weak| weak.strong_count() > 0);
        }
        map.insert(canon, Arc::downgrade(&hub));
        hub
    }

    /// The workspace this hub governs.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Track a live session's handle. Called once per actor, at spawn: the
    /// handle is the same `Arc` its tool context holds, so [`Self::refresh`]
    /// reaches the tools of a session that is mid-turn.
    pub fn register(
        &self,
        id: i64,
        roots: &Arc<LinkedRoots>,
        notices: &tokio::sync::mpsc::Sender<String>,
    ) {
        let mut live = self.lock();
        live.retain(|l| l.id != id && l.roots.strong_count() > 0);
        roots.set(self.effective());
        live.push(Live {
            id,
            roots: Arc::downgrade(roots),
            notices: notices.clone(),
        });
    }

    pub fn effective(&self) -> Vec<LinkedRoot> {
        let Some(store) = self.store() else {
            return Vec::new();
        };
        link_policy::normalize(self.kept(store.load_prefs().linked_roots.iter()))
    }

    /// Unavailable directories remain removable but confer no access.
    pub fn listing(&self) -> Result<Vec<LinkEntry>, String> {
        let _guard = self.lock();
        let store = self.store().ok_or("工作区存储不可用")?;
        let prefs = store.try_load_prefs().map_err(|e| e.to_string())?;
        Ok(self.rows(&prefs.linked_roots))
    }

    /// Previewing a folder must not create a workspace in the recents fallback.
    pub fn setup(&self) -> Result<(Option<String>, Vec<LinkEntry>), String> {
        let _guard = self.lock();
        let Some(store) = SessionStore::open_existing(&self.root) else {
            return Ok((None, Vec::new()));
        };
        let prefs = store.try_load_prefs().map_err(|e| e.to_string())?;
        Ok((prefs.project_name, self.rows(&prefs.linked_roots)))
    }

    // Persisted paths were canonical at approval time. A redirect requires
    // a new grant, and the old row remains available for revocation.
    fn saved_path(&self, path: &Path) -> Result<PathBuf, String> {
        let actual = link_policy::validate(path, &self.root)?;
        if actual != path {
            return Err("关联目录已重定向，请重新授权".into());
        }
        Ok(actual)
    }

    fn rows(&self, prefs: &[LinkedRootPref]) -> Vec<LinkEntry> {
        let mut rows = Vec::<LinkEntry>::new();
        let mut valid = Vec::new();
        for pref in prefs {
            let path = match self.saved_path(&pref.path) {
                Ok(path) => {
                    valid.push(LinkedRoot {
                        path: path.clone(),
                        access: link_policy::access_from_label(&pref.access),
                    });
                    path
                }
                Err(_) => pref.path.clone(),
            };
            if !rows.iter().any(|r| r.path == path) {
                rows.push(LinkEntry { path, access: None });
            }
        }
        for root in link_policy::normalize(valid) {
            if let Some(row) = rows.iter_mut().find(|r| r.path == root.path) {
                row.access = Some(root.access.as_str().to_owned());
            }
        }
        rows
    }

    /// Validate the whole setup before publishing a single preference update.
    /// A grant approved while the form was open must not be overwritten.
    pub fn configure(
        &self,
        before: &[LinkEntry],
        after: &[LinkEntry],
        name: Option<&str>,
    ) -> Result<(), String> {
        if before == after && name.is_none() {
            return Ok(());
        }
        let mut live = self.lock();
        let store = self.store().ok_or("工作区存储不可用")?;
        let mut next = Vec::new();
        for entry in after {
            if let Some(access) = entry.access.as_deref() {
                if !matches!(access, "read" | "readwrite") {
                    return Err("无效的目录权限".into());
                }
                let path = link_policy::validate(&entry.path, &self.root)?;
                if next.iter().any(|r: &LinkedRootPref| r.path == path) {
                    return Err("目录已关联".into());
                }
                next.push(LinkedRootPref {
                    path,
                    access: access.to_owned(),
                });
            }
        }
        store
            .update_prefs(|prefs| -> Result<(), String> {
                if self.rows(&prefs.linked_roots) != before {
                    return Err("关联目录已变化，请重新选择主目录".into());
                }
                for entry in after.iter().filter(|r| r.access.is_none()) {
                    let saved = prefs
                        .linked_roots
                        .iter()
                        .find(|r| r.path == entry.path)
                        .filter(|_| before.contains(entry))
                        .ok_or("失效目录只能移除")?;
                    next.push(saved.clone());
                }
                if let Some(name) = name {
                    prefs.project_name = Some(name.trim())
                        .filter(|n| !n.is_empty())
                        .map(str::to_owned);
                }
                if before != after {
                    prefs.linked_roots = next;
                }
                Ok(())
            })
            .map_err(|e| e.to_string())??;
        if before != after {
            self.publish(&store, &mut live);
        }
        Ok(())
    }

    pub fn install(self: &Arc<Self>, ctx: &mut agent_kernel::tools::ToolCtx) {
        let hub = self.clone();
        ctx.install_workspace_grant(Arc::new(move |action, path, access| {
            let hub = hub.clone();
            Box::pin(async move {
                if action != "link:workspace" {
                    return Err("仅支持工作区授权".into());
                }
                let target = hub.root.join(path);
                hub.grant_directory(&link_policy::grant_target(&target), access)
            })
        }));
    }

    pub fn grant_directory(&self, path: &Path, access: &str) -> Result<(), String> {
        let canon = link_policy::validate(path, &self.root)?;
        let access = link_policy::access_from_label(access);
        self.update(|links| {
            set_link(links, &canon, access);
            true
        })
    }

    pub fn revoke(&self, path: &Path) -> Result<(), String> {
        self.update(|links| {
            let len = links.len();
            links.retain(|link| !link_policy::same_path(&link.path, path));
            links.len() != len
        })
    }

    pub fn set_access(&self, path: &Path, access: &str) -> Result<(), String> {
        let canon = link_policy::validate(path, &self.root)?;
        let access = link_policy::access_from_label(access);
        self.update(|links| {
            let mut found = false;
            // A stale row pointing at a new target needs a fresh grant.
            for link in links.iter_mut().filter(|l| l.path == canon) {
                link.access = access.as_str().to_string();
                found = true;
            }
            found
        })
    }

    fn update(&self, edit: impl FnOnce(&mut Vec<LinkedRootPref>) -> bool) -> Result<(), String> {
        let mut live = self.lock();
        let store = self.store().ok_or("工作区存储不可用")?;
        if !store
            .update_prefs(|prefs| edit(&mut prefs.linked_roots))
            .map_err(|e| e.to_string())?
        {
            return Err("目录未关联到本工作区".into());
        }
        self.publish(&store, &mut live);
        Ok(())
    }

    /// Recompute every live session's list and tell it what changed. Both the
    /// tools (through the shared handle, at once) and the model (a notice it
    /// reads on its next turn) learn about it here.
    pub fn refresh(&self) {
        let mut live = self.lock();
        let Some(store) = self.store() else { return };
        self.publish(&store, &mut live);
    }

    fn publish(&self, store: &SessionStore, live: &mut Vec<Live>) {
        let list = link_policy::normalize(self.kept(store.load_prefs().linked_roots.iter()));
        live.retain(|l| l.roots.strong_count() > 0);
        for entry in live {
            let Some(roots) = entry.roots.upgrade() else {
                continue;
            };
            let before = roots.snapshot();
            if list[..] != before[..] {
                roots.set(list.clone());
                let _ = entry
                    .notices
                    .try_send(crate::session_manager::links_notice(&list));
            }
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Vec<Live>> {
        self.live.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn store(&self) -> Option<SessionStore> {
        SessionStore::open(&self.root).ok()
    }

    /// Stored grants that still pass the policy. A path that no longer
    /// validates (hand-edited, moved into the workspace, gone) is dropped from
    /// the reachable list and said out loud once — silently honouring it is
    /// how a stale file becomes a hole.
    fn kept<'a>(&self, prefs: impl Iterator<Item = &'a LinkedRootPref>) -> Vec<LinkedRoot> {
        prefs
            .filter_map(|pref| match self.saved_path(&pref.path) {
                Ok(canon) => Some(LinkedRoot {
                    path: canon,
                    access: link_policy::access_from_label(&pref.access),
                }),
                Err(reason) => {
                    tracing::warn!(
                        path = %pref.path.display(),
                        %reason,
                        "ignoring a stored linked workspace that no longer validates"
                    );
                    None
                }
            })
            .collect()
    }
}

/// Add or update one grant by canonical path — canonical, so `/a/../b` and
/// `/b` cannot become two entries with different access.
pub fn set_link(links: &mut Vec<LinkedRootPref>, canon: &Path, access: RootAccess) {
    let label = access.as_str().to_string();
    if let Some(existing) = links
        .iter_mut()
        .find(|l| link_policy::same_path(&l.path, canon))
    {
        existing.path = canon.to_path_buf();
        existing.access = label;
        return;
    }
    links.push(LinkedRootPref {
        path: canon.to_path_buf(),
        access: label,
    });
}

/// The hub of `root`. A free function so the manager and an actor being
/// assembled reach the same instance without passing one through every call.
pub fn hub_for(root: &Path) -> Arc<LinkHub> {
    LinkHub::for_workspace(root)
}
