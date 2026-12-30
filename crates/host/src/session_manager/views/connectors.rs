//! One registry per workspace. The editor never gets a binding or activates
//! saved desktop grants. Neither a manifest nor the old "enabled" bit grants
//! execution. A changed revision loses its routing before the next dispatch.
mod binding;
mod grants;
mod hooks;
mod identity;
pub(super) use identity::validate as validate_manifest;
mod listing;
mod oauth;

#[cfg(feature = "wasm")]
mod wasm;
use super::WorkspaceCore;
use agent_kernel::{plugins::PluginRouter, tools::ToolResult};
use agent_plugin::{McpClient, McpPlugin, Plugin, PluginCommand, PluginManifest};
pub(crate) use binding::Binding;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex, RwLock,
    },
};
use tokio::sync::watch;
#[cfg(feature = "wasm")]
use wasm::WasmPlugin;

const STALE: &str = "插件状态或清单已更改，请刷新后重试";
const BUSY: &str = "请在工作区会话空闲后启用或重连";

pub(super) fn valid_name(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

fn hex(bytes: impl AsRef<[u8]>) -> String {
    bytes.as_ref().iter().map(|b| format!("{b:02x}")).collect()
}

#[derive(Clone)]
enum Scope {
    Once(String, u64),
    Session(u64),
    Client(String),
    Process,
    Workspace,
}
impl Scope {
    fn name(&self) -> &'static str {
        match self {
            Self::Once(..) => "once",
            Self::Session(_) => "session",
            Self::Client(_) => "client",
            Self::Process => "process",
            Self::Workspace => "workspace",
        }
    }
    fn permits(&self, caller: Option<&str>, instance: u64) -> bool {
        match self {
            Self::Once(key, id) => caller == Some(key) && *id == instance,
            Self::Session(id) => *id == instance,
            Self::Client(key) => caller == Some(key),
            Self::Process | Self::Workspace => true,
        }
    }
}
struct Live {
    package: super::plugin_package::Contributions,
    manifest: PluginManifest,
    plugin: Option<Arc<dyn Plugin>>,
    revision: String,
    scope: Scope,
    revoked: watch::Sender<bool>,
    used: AtomicBool,
    scratch: tempfile::TempDir,
}
pub(super) fn is_package(manifest: &PluginManifest) -> bool {
    !matches!(manifest.kind, Some(agent_plugin::PluginKind::Mcp))
        && (manifest.entry.is_none()
            || matches!(manifest.kind, Some(agent_plugin::PluginKind::Wasm)))
}

fn missing_reference(text: &str, available: impl FnOnce() -> Vec<Arc<Live>>) -> Option<String> {
    let mut required = crate::commands::plugin_references(text).peekable();
    required.peek()?;
    let tools = available()
        .into_iter()
        .filter(|item| item.has_package_tools())
        .map(|item| item.manifest.id.clone())
        .collect::<std::collections::HashSet<_>>();
    required.find(|id| !tools.contains(*id)).map(String::from)
}

impl Live {
    fn has_package_tools(&self) -> bool {
        is_package(&self.manifest)
            && self
                .plugin
                .as_ref()
                .is_some_and(|p| !p.tool_names().is_empty())
    }
    fn available(&self) -> bool {
        !*self.revoked.borrow()
            && !self.used.load(Ordering::Acquire)
            && self.plugin.as_ref().is_none_or(|p| p.connected())
    }
    fn revoke(&self) {
        self.revoked.send_replace(true);
    }
    async fn cancelled(&self) {
        let mut rx = self.revoked.subscribe();
        let _ = rx.wait_for(|v| *v).await;
    }
    fn commands(&self) -> impl Iterator<Item = PluginCommand> + '_ {
        self.manifest
            .capabilities
            .commands
            .iter()
            .map(|c| PluginCommand {
                plugin_id: self.manifest.id.clone(),
                name: c.name.clone(),
                description: c.description.clone(),
                action: c.action.clone(),
            })
    }
}

#[derive(Default)]
struct Registry {
    epoch: u64,
    restored: bool,
    errors: BTreeMap<String, String>,
}

pub(crate) struct Connectors {
    pub(super) root: PathBuf,
    paths: agent_paths::AppPaths,
    // Serializes grant mutations. No waiting on a handshake while holding the
    // manager or routing lock. A revocation can interrupt an active tool.
    registry: Mutex<Registry>,
    live: RwLock<BTreeMap<String, Arc<Live>>>,
    pub(super) publish: std::sync::OnceLock<super::EventSink>,
}

impl Connectors {
    pub(super) fn new(root: PathBuf, paths: agent_paths::AppPaths) -> Self {
        Self {
            root,
            paths,
            registry: Default::default(),
            live: Default::default(),
            publish: Default::default(),
        }
    }

    pub(super) fn can_release(&self) -> bool {
        self.live.try_read().is_ok_and(|entries| {
            entries
                .values()
                .all(|live| matches!(live.scope, Scope::Workspace) || *live.revoked.borrow())
        })
    }

    fn denied(&self) -> Vec<PathBuf> {
        let mut list = crate::sandbox_prefs::protected_paths(&self.paths);
        list.extend([self.paths.data_dir.clone(), self.paths.config_dir.clone()]);
        list
    }

    fn connect(&self, entry: identity::Candidate, scope: Scope) -> Result<Arc<Live>, String> {
        if let Some(error) = entry.error {
            return Err(error);
        }
        let manifest = entry.manifest;
        let scratch = tempfile::Builder::new()
            .prefix("husk-plugin-")
            .tempdir()
            .map_err(|e| e.to_string())?;
        if !manifest.capabilities.hooks.is_empty() {
            hooks::check(&scratch, &self.denied())?;
        }
        let plugin: Option<Arc<dyn Plugin>> = match &manifest.entry {
            None => None,
            #[cfg(feature = "wasm")]
            Some(_) if matches!(manifest.kind, Some(agent_plugin::PluginKind::Wasm)) => Some(
                Arc::new(WasmPlugin::load(manifest.clone()).map_err(|_| "WASM 加载失败")?),
            ),
            Some(_) => {
                let mut m = manifest.clone();
                m.dir = scratch.path().to_owned();
                oauth::resolve(&mut m, &self.paths)?;
                let denied = self.denied();
                // Linux delivers PR_SET_PDEATHSIG when the *spawning thread*
                // exits. A short-lived desktop RPC cannot own a session's
                // child. Spawn on the process-lifetime plugin pool and keep
                // both the sandbox and parent-death protection active.
                let rt = crate::session_manager::plugin_runtime();
                let connecting = rt.spawn(async move {
                    tokio::time::timeout(
                        std::time::Duration::from_secs(8),
                        McpClient::start(&m, crate::profile::CORE_ID, &denied),
                    )
                    .await
                });
                let client = rt
                    .block_on(connecting)
                    .map_err(|_| "MCP 连接任务结束")?
                    .map_err(|_| "MCP 握手超时")?
                    .map_err(|_| "沙箱或 MCP 握手失败，请检查入口、网络和授权")?;
                // McpClient owns the transport credentials. Never expose its manifest.
                Some(Arc::new(McpPlugin {
                    manifest: manifest.clone(),
                    client,
                }))
            }
        };
        Ok(Arc::new(Live {
            package: entry.package,
            manifest,
            plugin,
            revision: entry.revision,
            scope,
            scratch,
            revoked: watch::channel(false).0,
            used: AtomicBool::new(false),
        }))
    }

    fn matching(&self, caller: Option<&str>, instance: u64) -> Vec<Arc<Live>> {
        self.matching_if(caller, instance, |_| true)
    }

    fn matching_if(
        &self,
        caller: Option<&str>,
        instance: u64,
        include: impl Fn(&Live) -> bool,
    ) -> Vec<Arc<Live>> {
        let live: Vec<_> = self
            .live
            .read()
            .unwrap()
            .values()
            .filter(|l| l.scope.permits(caller, instance) && l.available() && include(l))
            .cloned()
            .collect();
        if live.is_empty() {
            return live;
        }
        let sources: std::collections::BTreeSet<_> = live
            .iter()
            .map(|item| item.manifest.dir.as_path())
            .collect();
        let found = self.discover_if(|dir| sources.contains(dir));
        live.into_iter()
            .filter(|item| {
                let same = found
                    .get(&item.manifest.dir.to_string_lossy().to_string())
                    .is_some_and(|c| c.error.is_none() && c.revision == item.revision);
                if !same {
                    item.revoke();
                }
                same && item.available()
            })
            .collect()
    }

    fn grants_changed(&self) {
        if let Some(publish) = self.publish.get() {
            publish(Arc::new(json!({"control":"plugins","root":self.root})));
        }
    }

    fn retire(&self, filter: impl Fn(&Arc<Live>) -> bool) {
        let mut live = self.live.write().unwrap();
        let previous = live.len();
        live.retain(|_, item| {
            if filter(item) {
                item.revoke();
                false
            } else {
                true
            }
        });
        if live.len() != previous {
            drop(live);
            self.grants_changed();
        }
    }
}
