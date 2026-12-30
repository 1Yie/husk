//! One storage owner per profile. Bind a connection to one authorized workspace.
//! Editor, desktop and diagnostic connections have distinct capability checks.
mod automations;
mod device_settings;
mod reply;
mod shell;
mod timing;
mod upgrade;
use anyhow::{ensure, Context, Result};
use husk_context::memory::MemoryStore;
use husk_host::{
    command::UiCommand,
    session_manager::{SessionView, WorkspaceCore},
};
use husk_ipc::{locks, managed};
use serde::Deserialize;
use serde_json::{json, Value};
#[cfg(unix)]
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
#[cfg(windows)]
use tokio::net::windows::named_pipe::NamedPipeServer as Stream;
#[cfg(unix)]
use tokio::net::UnixStream as Stream;
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    sync::Semaphore,
    time::timeout,
};

use husk_ipc::protocol::{Hello, BUILD, FEATURES, FORMAT, VERSION};
const CLIENTS: usize = 64;

// Historical Office identities may have been recorded before or after
// Windows canonicalization. Derive only aliases of the known product paths,
// even when the old directory has already been moved away.
#[cfg(windows)]
fn office_alias(path: &Path) -> Option<PathBuf> {
    use std::path::{Component, Prefix};
    let Component::Prefix(prefix) = path.components().next()? else {
        return None;
    };
    let spelling = path.to_str()?.replace('/', "\\");
    let other = match prefix.kind() {
        Prefix::Disk(_) => format!(r"\\?\{spelling}"),
        Prefix::VerbatimDisk(_) => spelling.strip_prefix(r"\\?\")?.to_owned(),
        Prefix::UNC(..) => format!(r"\\?\UNC\{}", spelling.strip_prefix(r"\\")?),
        Prefix::VerbatimUNC(..) => format!(r"\\{}", spelling.strip_prefix(r"\\?\UNC\")?),
        _ => return None,
    };
    Some(other.into())
}

#[cfg(windows)]
#[test]
fn office_alias_preserves_known_workspace_identity() {
    for (plain, extended) in [
        (
            r"C:\Users\demo\husk\data\office",
            r"\\?\C:\Users\demo\husk\data\office",
        ),
        (
            r"\\server\share\husk\office",
            r"\\?\UNC\server\share\husk\office",
        ),
    ] {
        assert_eq!(
            office_alias(Path::new(plain)).as_deref(),
            Some(Path::new(extended))
        );
        assert_eq!(
            office_alias(Path::new(extended)).as_deref(),
            Some(Path::new(plain))
        );
        let temp = tempfile::tempdir().unwrap();
        let db = temp.path().join("memory.db");
        let previous = MemoryStore::open(&db, Path::new(extended)).unwrap();
        previous.upsert_fact("old office note", 1.0).unwrap();
        let current = temp.path().join("office");
        let owner = MemoryStore::open(&db, temp.path()).unwrap();
        let sources = [
            PathBuf::from(plain),
            office_alias(Path::new(plain)).unwrap(),
        ];
        owner.rebind_moved_workspace(&sources, &current).unwrap();
        let moved = MemoryStore::open(&db, &current).unwrap();
        assert_eq!(moved.workspace_id(), previous.workspace_id());
        assert_eq!(moved.list_facts(10).unwrap().len(), 1);
    }
}

/// Run after the verified snapshot has been installed and legacy session
/// formats imported, under the profile lock and before accepting any clients.
/// Both writes are idempotent, including after an interrupted first launch.
fn restore_office_identity(data: &Path, memory: &MemoryStore) -> Result<()> {
    let Some(base) = dirs::data_dir() else {
        return Ok(());
    };
    let office = data.join("office");
    let mut old = managed::legacy_names()
        .iter()
        .map(|name| base.join(name).join("office"))
        .collect::<Vec<_>>();
    for name in managed::PREVIOUS_CORES {
        old.push(base.join(name).join("data").join("office"));
        if let Some(home) = data.parent() {
            old.push(home.join(name).join("data").join("office"));
        }
    }
    #[cfg(windows)]
    {
        let aliases = old
            .iter()
            .filter_map(|p| office_alias(p))
            .collect::<Vec<_>>();
        old.extend(aliases);
    }
    // The named workspace can still point to a legacy folder even if a
    // path-keyed project also exists there. Only accept known product roots.
    let store = husk_store::SessionStore::open_existing(&office);
    let named = store
        .as_ref()
        .and_then(|store| store.recorded_root())
        .and_then(|root| old.iter().find(|path| **path == root).cloned());
    // Reopened projects keep their own recent entries and must never become
    // fallback candidates merely because their paths once belonged to Office.
    old.retain(|path| husk_store::SessionStore::open_existing(path).is_none());
    let sources = named.iter().chain(&old).cloned().collect::<Vec<_>>();
    memory
        .rebind_moved_workspace(&sources, &office)
        .map_err(anyhow::Error::msg)?;
    if let (Some(store), Some(_)) = (store, named) {
        store.rebind_root(&office)?;
    }
    let key = "recent_workspaces";
    let Ok(Some(mut items)) =
        husk_store::try_global_get::<Vec<husk_host::prefs::RecentWorkspace>>(key)
    else {
        // A malformed optional list must not prevent opening a known project.
        return Ok(());
    };
    if items.iter().any(|item| old.contains(&item.path)) {
        items.sort_by_key(|item| std::cmp::Reverse(item.last_opened));
        let mut found = false;
        items.retain_mut(|item| {
            if old.contains(&item.path) {
                item.path = office.clone();
                item.name = "工作".into();
            }
            item.path != office || !std::mem::replace(&mut found, true)
        });
        husk_store::global_put(key, &items)?;
    }
    Ok(())
}

struct Core {
    host: Arc<WorkspaceCore>,
    memory: MemoryStore,
    info: Value,
    memory_version: Arc<std::sync::atomic::AtomicU64>,
    generation: String,
}
type ProjectSlot = Arc<std::sync::Mutex<Option<Arc<Core>>>>;
const WORKSPACE_UNAVAILABLE: &str = "工作区暂时不可用，请稍后重新打开。";
struct Service {
    // Grants may handshake concurrently. Manifest mutations need a coherent
    // view of every active workspace sharing this profile.
    manifests: std::sync::RwLock<()>,
    settings: std::sync::Mutex<()>,
    automations: Arc<automations::Manager>,
    devices: device_settings::Devices,
    windows: shell::Windows,
    upgrade: upgrade::Upgrade,
    discovery: PathBuf,
    profile: &'static str,
    grant_file: Option<PathBuf>,
    gate: husk_host::admission::Admission,
    memory_version: Arc<std::sync::atomic::AtomicU64>,
    projects: std::sync::Mutex<std::collections::HashMap<PathBuf, ProjectSlot>>,
    generation: String,
    token: [u8; 32],
    editor_token: [u8; 32],
    grant_root: Option<PathBuf>,
    grants: Option<husk_acp_server::GrantReader>,
    root: Option<PathBuf>,
    paths: agent_paths::AppPaths,
    runtime: Result<husk_host::code_mode::HostCodeModeConfig, String>,
}

impl Core {
    fn can_retire(project: &Arc<Self>) -> bool {
        Arc::strong_count(project) == 1
            && Arc::strong_count(&project.host) == 1
            && project.host.can_release()
    }

    fn execution(
        &self,
        view: &SessionView,
        action: husk_host::code_mode::HostExecutionAction,
    ) -> Result<Value, String> {
        use husk_host::code_mode::HostExecutionAction;
        let detail = self.info["worker_issue"].as_str();
        if matches!(action, HostExecutionAction::SetScriptTool(true)) {
            if let Some(reason) = detail {
                return Err(reason.into());
            }
        }
        let mut status = view.execution(action)?;
        if status["fallback_reason"] == "runtime_unavailable" {
            status["fallback_detail"] =
                json!(detail.unwrap_or("工作区隔离环境未能通过会话初始化检查。"));
        }
        Ok(status)
    }
}

impl Service {
    fn project(&self, root: &Path) -> Result<Arc<Core>> {
        let slot = {
            let mut projects = self
                .projects
                .lock()
                .map_err(|_| anyhow::anyhow!("workspace registry unavailable"))?;
            if self.gate.status().0 {
                projects
                    .get(root)
                    .context("正在准备更新，请稍后再试。")?
                    .clone()
            } else {
                projects.entry(root.to_owned()).or_default().clone()
            }
        };
        // Only simultaneous opens of this workspace wait for its initialization.
        let mut entry = slot
            .lock()
            .map_err(|_| anyhow::anyhow!("workspace initialization failed"))?;
        if let Some(existing) = entry.as_ref() {
            if !existing.host.desktop_manager().is_poisoned() {
                return Ok(existing.clone());
            }
            // The previous client unwound while changing this workspace.
            // Never hand the partial manager to another window or reset its
            // lock. Under the per-root slot, rebuild from durable state only
            // once the same retirement checks as the idle sweep have passed.
            ensure!(
                !self.gate.status().0 && Core::can_retire(existing),
                WORKSPACE_UNAVAILABLE
            );
            existing.host.release_resources();
            *entry = None;
        }
        ensure!(!self.gate.status().0, "正在准备更新，请稍后再试。");
        husk_store::SessionStore::open(root)?;
        let memory = MemoryStore::open(&self.paths.data_dir.join("memory.db"), root)
            .map_err(anyhow::Error::msg)?;
        let host = WorkspaceCore::start_with_runtime(
            root.to_owned(),
            self.paths.clone(),
            self.runtime.as_ref().ok().cloned(),
        )?;
        ensure!(
            husk_store::session_storage_warning().is_none(),
            "persistent session storage unavailable"
        );
        let tx = self.windows.events.clone();
        host.publish_events(move |event| {
            tx.send(event);
        });
        let project = Arc::new(Core {
            host,
            memory,
            memory_version: self.memory_version.clone(),
            info: json!({"pid":std::process::id(),"workspace":root,"version":VERSION,"features":FEATURES,"format":FORMAT,"build":BUILD,
                "transport":if cfg!(windows){"Named pipe"}else{"Unix socket"},
                "config":husk_llm::AppConfig::default_path(husk_host::profile::model_dir(&self.paths.config_dir)),"database":self.paths.data_dir.join("memory.db"),
                "worker_issue":self.runtime.as_ref().err(),
                "managed":self.root.is_none(),"profile":self.profile}),
            generation: self.generation.clone(),
        });
        *entry = Some(project.clone());
        Ok(project)
    }
    /// Run on a timer, independently of request volume. A cloned slot is
    /// already an attachment in progress. Holding the map while testing its
    /// strong count prevents a new opener from racing the removal.
    fn collect_inactive(self: &Arc<Self>, previous: &mut std::collections::HashSet<PathBuf>) {
        let shutdown = self.gate.shutdown_requested();
        let Ok(mut projects) = self.projects.try_lock() else {
            return;
        };
        let mut next = std::collections::HashSet::new();
        let mut candidates = Vec::new();
        projects.retain(|root, slot| {
            if Arc::strong_count(slot) != 1 {
                return true;
            }
            let Ok(entry) = slot.try_lock() else {
                return true;
            };
            let Some(project) = entry.as_ref() else {
                return false;
            };
            let failed = project.host.desktop_manager().is_poisoned();
            if (shutdown && !failed) || !Core::can_retire(project) {
                return true;
            }
            if failed || previous.contains(root) {
                candidates.push((root.clone(), slot.clone()));
            } else {
                next.insert(root.clone());
            }
            true
        });
        *previous = next;
        drop(projects);
        if candidates.is_empty() {
            return;
        }
        // Never perform journal syncs on the listener thread or under the
        // project map lock. Recheck ownership after transferring the slot.
        // A concurrent opener of this root may wait only for its own cleanup.
        // An unusable manager cannot participate in a freeze. Permit only
        // its exclusive cleanup during system shutdown, before the seal.
        let job = if shutdown {
            self.gate.settle()
        } else {
            self.gate.enter()
        };
        let Some(job) = job else { return };
        let core = self.clone();
        tokio::task::spawn_blocking(move || {
            let _job = job;
            for (root, slot) in candidates {
                let Ok(mut entry) = slot.try_lock() else {
                    continue;
                };
                // The map and this batch are the only permissible references.
                if Arc::strong_count(&slot) != 2 || !entry.as_ref().is_some_and(Core::can_retire) {
                    continue;
                }
                if let Some(project) = entry.take() {
                    project.host.prepare_retirement();
                    project.host.release_resources();
                }
                if let Ok(mut projects) = core.projects.try_lock() {
                    if Arc::strong_count(&slot) == 2
                        && projects.get(&root).is_some_and(|s| Arc::ptr_eq(s, &slot))
                    {
                        projects.remove(&root);
                    }
                }
            }
        });
    }

    fn idle(&self) -> bool {
        !husk_context::memory::semantic::loading()
            && self.gate.status().1 == 0
            && self.projects.lock().is_ok_and(|projects| {
                projects.values().all(|slot| {
                    slot.try_lock()
                        .is_ok_and(|p| p.as_ref().is_none_or(|p| p.host.idle()))
                })
            })
    }
}

#[cfg(unix)]
fn check_tree(dir: &Path, uid: u32) -> Result<()> {
    let mut todo = vec![dir.to_owned()];
    while let Some(path) = todo.pop() {
        let m = path.symlink_metadata()?;
        ensure!(
            m.uid() == uid && (m.is_dir() || (m.is_file() && m.nlink() == 1)),
            "unsafe pilot storage entry"
        );
        if m.is_dir() {
            for entry in fs::read_dir(path)? {
                todo.push(entry?.path());
            }
        }
    }
    Ok(())
}

pub fn run() -> Result<()> {
    let mut args = std::env::args_os().skip(1);
    let base = PathBuf::from(
        args.next()
            .context("expected a private husk-core-* temporary directory")?,
    );
    let custom = if base == Path::new("--config-dir") {
        Some(PathBuf::from(args.next().context("Missing config directory")?).canonicalize()?)
    } else {
        None
    };
    let mut grant_file = None;
    let mut grant_root = None;
    let allow_mcp = match args.next() {
        None => false,
        Some(arg) if arg == "--editor-mcp" => true,
        Some(arg) if arg == "--editor-grants" => {
            let file = PathBuf::from(args.next().context("Missing grant file")?).canonicalize()?;
            let workspace =
                PathBuf::from(args.next().context("Missing grant workspace")?).canonicalize()?;
            ensure!(
                workspace.is_dir() && !file.starts_with(&workspace),
                "Invalid editor grant location"
            );
            grant_file = Some(file);
            grant_root = Some(workspace);
            true
        }
        _ => anyhow::bail!("Unknown core option"),
    };
    ensure!(
        args.next().is_none() && std::env::var_os("AGENT_SESSION_DB").is_none(),
        "invalid pilot arguments or storage override"
    );
    let automatic = base == Path::new("--managed") || custom.is_some();
    let dir = if let Some(cfg) = custom.as_ref() {
        managed::custom_profile(cfg)?
    } else if automatic {
        managed::storage()?
    } else {
        base.canonicalize()?
    };
    let tmp = std::env::temp_dir().canonicalize()?;
    ensure!(
        automatic
            || !base.is_symlink()
                && dir.parent() == Some(tmp.as_path())
                && dir
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with("husk-core-"),
        "expected a dedicated pilot directory under the system temporary directory"
    );
    #[cfg(windows)]
    ensure!(automatic, "Use --managed on Windows");
    managed::check_dir(&dir)?;
    let permit = locks::startup_permit(&dir)?;
    let owner = locks::owner_file(&dir)?;
    fs2::FileExt::try_lock_exclusive(&owner).context("core profile already in use")?;
    drop(permit);
    if automatic && custom.is_none() {
        crate::offline::relocate(&dir)?;
    }
    if automatic {
        crate::format::validate(&dir)?;
    }
    if automatic && custom.is_none() {
        ensure!(managed::legacy_sources(&dir)?.is_none(),
          "发现旧版 Husk 资料。请打开 Husk 完成导入，或运行 husk-core --migrate-legacy。要保留旧资料并从空白开始，请运行 husk-core --init-empty。");
    }
    #[cfg(unix)]
    if !automatic {
        // SAFETY: geteuid has no preconditions.
        check_tree(&dir, unsafe { libc::geteuid() })?;
    }
    let root = (!automatic).then(|| dir.join("workspace"));
    if let Some(root) = &root {
        fs::create_dir_all(root)?;
    }
    let workspace_name = husk_host::profile::install_core()?;
    if automatic && custom.is_none() {
        crate::home::initialize_models(&dir)?;
        husk_host::profile::install_shared_models(&dir)?;
    }
    let discovery = dir.join("config");
    let paths = if let Some(config) = custom.as_ref() {
        managed::private_dir(&discovery)?;
        agent_paths::AppPaths::new(config, config.join("data"), workspace_name)
    } else {
        agent_paths::AppPaths::new(&discovery, dir.join("data"), workspace_name)
    };
    for path in [&paths.config_dir, &paths.data_dir] {
        if custom.as_ref() == Some(path) {
            // Caller-selected config directory; never change its permissions.
        } else if automatic {
            managed::private_dir(path)?;
        } else {
            fs::create_dir_all(path)?;
        }
        for entry in [
            "config.toml",
            "config.json",
            "memory.db",
            "conversations",
            "editor-mcp.json",
        ] {
            let file = path.join(entry);
            if let Ok(meta) = file.symlink_metadata() {
                #[cfg(windows)]
                {
                    ensure!(meta.is_dir() || meta.is_file(), "Invalid storage entry");
                    husk_ipc::windows::check_path(&file)?;
                    if meta.is_file() {
                        husk_ipc::windows::read_file(&file)?;
                    }
                }
                #[cfg(unix)]
                ensure!(
                    !meta.is_symlink() && (!meta.is_file() || meta.nlink() == 1),
                    "Redirected core storage"
                );
            }
        }
    }
    husk_host::device::clean_observations(&paths.data_dir)?;
    timing::init(&paths.data_dir);
    let grants: Option<husk_acp_server::GrantReader> = if allow_mcp {
        let file = grant_file
            .get_or_insert_with(|| paths.config_dir.join("editor-mcp.json"))
            .clone();
        let read = move || {
            crate::format::read_json::<std::collections::HashMap<String, Value>>(&file, 1024 * 1024)
        };
        let approved = read().context("Invalid editor grant file")?;
        Some(Arc::new(move || {
            let current = read()?;
            ensure!(current == approved, "Editor grant policy changed");
            Ok(current)
        }))
    } else {
        None
    };
    let mut editor_token = [0; 32];
    getrandom::fill(&mut editor_token).map_err(|_| anyhow::anyhow!("random generation failed"))?;
    let mut token = [0; 32];
    if automatic {
        getrandom::fill(&mut token).map_err(|_| anyhow::anyhow!("random generation failed"))?;
    } else {
        std::io::stdin()
            .read_exact(&mut token)
            .context("launcher token missing")?;
    }
    ensure!(token != editor_token, "invalid credentials");
    let mut nonce = [0; 16];
    getrandom::fill(&mut nonce).map_err(|_| anyhow::anyhow!("random generation failed"))?;
    let generation = nonce.iter().map(|b| format!("{b:02x}")).collect();
    husk_host::office::init_store(paths.data_dir.clone());
    let runtime = if automatic && custom.is_none() {
        husk_host::runtime::installed_code_mode_runtime(&paths)
    } else {
        Err("此资料未启用桌面隔离执行。".into())
    };
    let core = Arc::new(Service {
        manifests: Default::default(),
        settings: Default::default(),
        automations: automations::Manager::new(&paths.data_dir, automatic && custom.is_none()),
        devices: device_settings::Devices::new(dir.join("native")),
        windows: shell::Windows::default(),
        upgrade: Default::default(),
        discovery,
        profile: if custom.is_some() {
            "custom"
        } else if automatic {
            managed::name()
        } else {
            "pilot"
        },
        grant_file,
        grant_root,
        gate: Default::default(),
        runtime,
        memory_version: Default::default(),
        projects: Default::default(),
        root,
        paths,
        editor_token,
        grants,
        generation,
        token,
    });
    if let Some(root) = &core.root {
        core.project(root)?;
    } else {
        // Fail before publishing discovery data when the database is occupied.
        let memory = MemoryStore::open(&core.paths.data_dir.join("memory.db"), &dir)
            .map_err(anyhow::Error::msg)?;
        if automatic && custom.is_none() {
            restore_office_identity(&core.paths.data_dir, &memory)?;
        }
    }
    let preferences =
        husk_host::prefs::checked_defaults().context("Cannot load profile defaults")?;
    if automatic {
        crate::format::initialize(&dir)?;
    }
    husk_host::session_manager::SessionManager::initialize_profile_defaults(
        &core.paths,
        Some(&preferences),
    );
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let db = core.paths.data_dir.join("memory.db");
    let retired = core.discovery.join("retired.json");
    let generation = core.generation.clone();
    let result = rt.block_on(serve(core.clone()));
    let fences = core
        .workspaces()
        .map_err(anyhow::Error::msg)?
        .into_iter()
        .map(|(_, project)| {
            if core.upgrade.stopping() {
                project.host.release_resources();
            }
            project.host.shutdown_fence()
        })
        .collect::<Vec<_>>();
    drop(core);
    drop(rt);
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    // A successful freeze stops new work. The old process still owns all
    // storage until actor runtimes, event relays and the database have exited.
    while fences.iter().any(|fence| fence.strong_count() > 0) {
        ensure!(
            std::time::Instant::now() < deadline,
            "Workspace did not finish shutdown"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    drain_memory(&db, deadline)?;
    result?;
    if automatic {
        // A lock alone cannot distinguish orderly shutdown from a crash.
        let mut receipt = tempfile::NamedTempFile::new_in(retired.parent().unwrap())?;
        serde_json::to_writer(
            receipt.as_file_mut(),
            &json!({"generation":generation,"format":FORMAT,"build":BUILD}),
        )?;
        receipt.as_file_mut().sync_all()?;
        receipt.persist(&retired)?;
        crate::format::sync(retired.parent().unwrap())?;
    }
    Ok(())
}

fn drain_memory(db: &Path, deadline: std::time::Instant) -> Result<()> {
    while !MemoryStore::close_if_idle(db).map_err(anyhow::Error::msg)? {
        ensure!(
            std::time::Instant::now() < deadline,
            "Memory store still in use at shutdown"
        );
        std::thread::sleep(Duration::from_millis(25));
    }
    Ok(())
}

#[cfg(unix)]
struct Listener(tokio::net::UnixListener, tempfile::TempDir);
#[cfg(unix)]
impl Listener {
    fn bind(_: &str) -> Result<(Self, PathBuf)> {
        let runtime = tempfile::Builder::new()
            .prefix("husk-")
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir_in("/tmp")?;
        let socket = runtime.path().join("core.sock");
        let listener = tokio::net::UnixListener::bind(&socket)?;
        fs::set_permissions(&socket, fs::Permissions::from_mode(0o600))?;
        Ok((Self(listener, runtime), socket))
    }
    async fn accept(&mut self) -> Result<Stream> {
        let _keep_private_directory = &self.1;
        loop {
            let (socket, _) = self.0.accept().await?;
            // SAFETY: geteuid has no preconditions.
            if socket.peer_cred().map(|c| c.uid()).ok() == Some(unsafe { libc::geteuid() }) {
                return Ok(socket);
            }
        }
    }
}
#[cfg(windows)]
fn listen(path: &Path, first: bool) -> std::io::Result<Stream> {
    use husk_private_fs::windows::descriptor;
    use std::ptr;
    use tokio::net::windows::named_pipe::ServerOptions;
    use windows_sys::Win32::Security::SECURITY_ATTRIBUTES;

    descriptor(|sd| {
        let mut attrs = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: sd,
            bInheritHandle: 0,
        };
        // SAFETY: CreateNamedPipeW copies the descriptor before returning.
        unsafe {
            ServerOptions::new()
                .first_pipe_instance(first)
                .reject_remote_clients(true)
                .create_with_security_attributes_raw(path, ptr::from_mut(&mut attrs).cast())
        }
    })
}

#[cfg(windows)]
struct Listener(Stream, PathBuf);
#[cfg(windows)]
impl Listener {
    fn bind(generation: &str) -> Result<(Self, PathBuf)> {
        let path = husk_ipc::windows::endpoint(generation);
        Ok((Self(listen(&path, true)?, path.clone()), path))
    }
    async fn accept(&mut self) -> Result<Stream> {
        loop {
            let accepted = self.0.connect().await;
            let next = listen(&self.1, false)?;
            let peer = std::mem::replace(&mut self.0, next);
            match accepted {
                Ok(()) => return Ok(peer),
                // A client can close its handle between CreateFile and
                // ConnectNamedPipe. Retire this instance only.
                Err(e) if matches!(e.raw_os_error(), Some(109 | 232 | 233)) => continue,
                Err(e) => return Err(e.into()),
            }
        }
    }
}

// Cargo and installers can atomically replace an executable without changing
// its version or IPC protocol. Remember the launch path before publishing it.
// A missing file during a build is not evidence that a replacement is ready.
fn watch_executable() -> impl Fn() -> bool {
    let original = std::env::current_exe().ok().and_then(|path| {
        let metadata = path.symlink_metadata().ok()?;
        metadata.is_file().then_some((path, metadata))
    });
    move || {
        let Some((path, previous)) = &original else {
            return false;
        };
        let Ok(current) = path.symlink_metadata() else {
            return false;
        };
        if !current.is_file() || current.len() == 0 {
            return false;
        }
        #[cfg(unix)]
        {
            (previous.dev(), previous.ino()) != (current.dev(), current.ino())
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            previous.creation_time() != current.creation_time()
                || previous.last_write_time() != current.last_write_time()
                || previous.len() != current.len()
        }
    }
}

async fn serve(core: Arc<Service>) -> Result<()> {
    let executable_replaced = watch_executable();
    // A launcher may signal as soon as the first ticket becomes visible.
    // Keep the receivers alive even when accept or a timer wins select.
    #[cfg(unix)]
    let (mut interrupt, mut terminate) = {
        use tokio::signal::unix::{signal, SignalKind};
        (
            signal(SignalKind::interrupt())?,
            signal(SignalKind::terminate())?,
        )
    };
    #[cfg(windows)]
    let mut interrupt = tokio::signal::windows::ctrl_c()?;
    let (mut listener, socket) = Listener::bind(&core.generation)?;
    // Only the profile lock holder can retire a previous generation.
    #[cfg(unix)]
    if core.root.is_none() {
        retire_endpoint(&core.discovery.join("desktop.ticket"));
    }
    let mut tickets = Vec::new();
    for (role, token) in [("desktop", core.token), ("editor", core.editor_token)] {
        if role == "desktop" && (core.root.is_some() || core.profile == "custom") {
            continue;
        }
        let mut ticket = tempfile::NamedTempFile::new_in(&core.discovery)?;
        serde_json::to_writer(
            ticket.as_file_mut(),
            &json!({
                "socket":socket,"version":VERSION,"generation":core.generation,
                "token":token,"role":role,"profile":core.profile,"grants":core.grant_file,"pid":std::process::id()
            }),
        )?;
        let path = core.discovery.join(format!("{role}.ticket"));
        #[cfg(windows)]
        husk_ipc::windows::protect_new(ticket.path())?;
        ticket.persist(&path)?;
        tickets.push(path);
    }
    let slots = Arc::new(Semaphore::new(CLIENTS));
    println!(
        "{}",
        json!({"socket":socket,"generation":core.generation,"version":VERSION,"pid":std::process::id()})
    );
    let mut incoming = None;
    let mut idle_since = None;
    let mut inactive = std::collections::HashSet::new();
    let mut sweep = std::time::Instant::now();
    loop {
        core.expire(None);
        let shutdown_requested = core.gate.shutdown_requested();
        let draining = core.gate.status().0;
        let stopping = core.upgrade.stopping();
        let vacant = slots.available_permits() == CLIENTS;
        if stopping && vacant {
            for path in &tickets {
                let _ = fs::remove_file(path);
            }
            return Ok(());
        }
        if (!draining || shutdown_requested) && sweep.elapsed() >= Duration::from_secs(5) {
            core.collect_inactive(&mut inactive);
            if !draining && !shutdown_requested {
                core.automations.tick(&core);
            }
            sweep = std::time::Instant::now();
        }
        // Idle expiration requires no clients. A system shutdown instead
        // waits for actual work, including all active editor requests. Give
        // subscribers time to inspect the drain or settle a just-cleared
        // blocker, then close idle sockets through the same verified barrier.
        if !stopping && !core.upgrade.active() && (vacant || shutdown_requested) && core.idle() {
            let since = idle_since.get_or_insert_with(std::time::Instant::now);
            let idle_timeout = Duration::from_secs(if core.profile == "custom" { 2 } else { 90 });
            let replaced = executable_replaced();
            let keep_alive = core.automations.keep_alive() && !replaced;
            let ready = if shutdown_requested {
                vacant || since.elapsed() >= Duration::from_secs(1)
            } else {
                core.root.is_none()
                    && !keep_alive
                    && (since.elapsed() >= idle_timeout || replaced)
            };
            if ready && (shutdown_requested || core.gate.drain()) {
                let check = core.clone();
                let finished = tokio::task::spawn_blocking(move || {
                    let frozen =
                        check.freeze(std::time::Instant::now() + Duration::from_secs(5))?;
                    check.finish_stop(frozen);
                    Ok::<_, String>(())
                })
                .await?;
                if finished.is_ok() {
                    continue;
                }
                if !shutdown_requested {
                    core.gate.resume();
                    idle_since = None;
                }
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
        } else if !shutdown_requested {
            // A signal starts a one-off grace period at the first quiet
            // boundary. Repeated status calls must not continually restart it.
            // Both idle() and the exclusive seal still have to pass on exit.
            idle_since = None;
        }
        // A fresh connection can arrive between idle ticks. Recheck before
        // admitting it. On retirement, remove discovery tickets before closing
        // this socket so the normal startup lock can hand off to one owner.
        if let Some(stream) = incoming.take() {
            let Ok(slot) = slots.clone().try_acquire_owned() else {
                continue;
            };
            let handle = tokio::runtime::Handle::current();
            let core = core.clone();
            std::thread::Builder::new()
                .name("core-client".into())
                .spawn(move || {
                    let _slot = slot;
                    let _ = client(handle, stream, &core);
                })?;
            continue;
        }
        // Keep cancellation and blocker inspection reachable while draining.
        let accepting = !stopping;
        tokio::select! {
            _ = tokio::time::sleep(Duration::from_millis(if draining || stopping {100}else{1000})) => {},
            _ = core.upgrade.closed(), if !stopping=>{},
            _ = async {
                #[cfg(unix)]
                tokio::select! {
                    _ = interrupt.recv() => {},
                    _ = terminate.recv() => {},
                }
                #[cfg(windows)]
                interrupt.recv().await;
            }, if !shutdown_requested => {
                core.gate.shutdown();
                core.phase("draining");
            }
            result = listener.accept(), if accepting => {
                if !shutdown_requested { idle_since=None; }
                incoming = Some(result?);
            }
        }
    }
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
enum Request {
    DevicePrompt {
        text: String,
        request_id: Option<String>,
        client_id: Option<String>,
    },
    DevicePoll {
        claim: Option<u64>,
        #[serde(default)]
        wait: bool,
    },
    DeviceCheck {
        request: u64,
    },
    DeviceStage {
        request: u64,
        digest: String,
    },
    DeviceChunk {
        request: u64,
        offset: usize,
        data: String,
    },
    DeviceReply {
        request: u64,
        #[serde(default)]
        offset: usize,
        #[serde(default)]
        more: bool,
        digest: Option<String>,
        result: Result<String, String>,
    },
    Receipt {
        id: Option<i64>,
        request_id: String,
        client_id: Option<String>,
    },
    Info,
    Connectors,
    ChangeConnector {
        generation: String,
        epoch: u64,
        source: String,
        revision: String,
        action: String,
    },
    Tick,
    Draft {
        id: i64,
    },
    Edit {
        action: String,
        value: String,
    },
    List,
    Create,
    Attach {
        id: i64,
    },
    History {
        before: Option<usize>,
    },
    Inspect {
        id: i64,
        before: Option<usize>,
    },
    Event,
    Options,
    Configure {
        key: String,
        value: String,
        provider: Option<String>,
    },
    Enqueue {
        text: String,
        request_id: Option<String>,
        client_id: Option<String>,
    },
    Queue {
        expected: Vec<String>,
        items: Vec<String>,
        revision: u64,
    },
    Answer {
        request_id: u64,
        answer: String,
    },
    Execution,
    ScriptTool {
        enabled: bool,
    },
    Strategy {
        strategy: husk_host::code_mode::ExecutionStrategy,
    },
    Resolve {
        view_id: String,
        revision: u64,
        decision: husk_host::code_mode::UserPublicationDecision,
    },
    Prompt {
        text: String,
        request_id: Option<String>,
        client_id: Option<String>,
    },
    Cancel,
    Decide {
        request_id: u64,
        approved: bool,
    },
    Recall {
        query: String,
    },
    ReplaceNote {
        scope: husk_context::memory::PersonaScope,
        key: String,
        expected: String,
        text: String,
    },
    Remember {
        text: String,
    },
    Memory,
}

impl Request {
    // Deny new operations by default. Queue edits can only delete entries,
    // preserving order and multiplicity; dispatch still checks revision and CAS.
    fn allowed_while_draining(&self) -> bool {
        use Request::*;
        match self {
            Info
            | Receipt { .. }
            | Tick
            | Draft { .. }
            | List
            | Inspect { .. }
            | Attach { .. }
            | History { .. }
            | Event
            | Options
            | Execution
            | Resolve { .. }
            | Answer { .. }
            | Decide { .. }
            | DevicePoll { .. }
            | DeviceCheck { .. }
            | DeviceStage { .. }
            | DeviceChunk { .. }
            | DeviceReply { .. }
            | Cancel
            | Memory
            | Recall { .. }
            | Connectors => true,
            Queue {
                expected, items, ..
            } => {
                let mut old = expected.iter();
                items.len() < expected.len() && items.iter().all(|item| old.any(|v| v == item))
            }
            _ => false,
        }
    }
}

async fn frame(input: &mut BufReader<Stream>) -> Result<Vec<u8>> {
    let mut data = Vec::new();
    input
        .take(husk_ipc::protocol::LINE_LIMIT as u64)
        .read_until(b'\n', &mut data)
        .await?;
    ensure!(data.last() == Some(&b'\n'), "missing or oversized frame");
    Ok(data)
}
async fn respond(input: &mut BufReader<Stream>, value: Value) -> Result<()> {
    reply::Channel::Window.send(input, value).await
}

/// Named pipes cannot half-close. The editor relay sends bounded chunks with
/// an explicit zero-length EOF. Keep reading replies until the ACP task exits.
async fn editor_bridge(
    stream: Stream,
    root: PathBuf,
    core: &Service,
    grants: Option<husk_acp_server::GrantReader>,
) -> Result<()> {
    let (mut read, mut write) = tokio::io::split(stream);
    let (bridge, agent) = tokio::io::duplex(65536);
    let (mut replies, mut requests) = tokio::io::split(bridge);
    let input = async {
        let mut buf = [0u8; 16384];
        loop {
            let size = read.read_u32().await? as usize;
            ensure!(size <= buf.len(), "Editor chunk too large");
            if size == 0 {
                requests.shutdown().await?;
                return Ok::<_, anyhow::Error>(());
            }
            read.read_exact(&mut buf[..size]).await?;
            requests.write_all(&buf[..size]).await?;
        }
    };
    let output = async {
        let mut buf = [0u8; 16384];
        loop {
            let n = replies.read(&mut buf).await?;
            if n == 0 {
                return Ok::<_, anyhow::Error>(());
            }
            timeout(Duration::from_secs(10), write.write_all(&buf[..n])).await??;
        }
    };
    let server =
        husk_acp_server::editor(agent, root, core.paths.clone(), grants, core.gate.clone());
    let exchange = async {
        tokio::pin!(server);
        tokio::select! {
            result = &mut server => result,
            result = input => {
                result?;
                server.await
            }
        }
    };
    tokio::try_join!(output, exchange)?;
    Ok(())
}

fn handshake(core: &Service) -> Value {
    json!({"ok":true,"version":VERSION,"build":BUILD,"features":FEATURES,"format":FORMAT,"generation":core.generation})
}

fn client(handle: tokio::runtime::Handle, socket: Stream, core: &Arc<Service>) -> Result<()> {
    let mut input = BufReader::new(socket);
    let (editor, hello) = handle.block_on(async {
        timeout(Duration::from_secs(5), async {
            let mut token = [0; 32];
            input.read_exact(&mut token).await?;
            let editor = token == core.editor_token;
            ensure!(editor || token == core.token, "authentication failed");
            let hello: Hello = serde_json::from_slice(&frame(&mut input).await?)?;
            ensure!(
                hello.compatible()
                    && hello.generation == core.generation
                    && !(hello.window && editor),
                "incompatible core"
            );
            ensure!(
                !editor || input.buffer().is_empty(),
                "Wait for handshake before sending ACP"
            );
            Ok::<_, anyhow::Error>((editor, hello))
        })
        .await
    })??;
    if hello.window {
        ensure!(
            core.profile == managed::name() && !editor && hello.workspace.is_none(),
            "Not a window credential"
        );
        handle.block_on(respond(&mut input, handshake(core)))?;
        return shell::serve(handle, input, core);
    }
    let framed = hello.required_features.iter().any(|f| f == "editor_eof");
    let root = match (&core.root, hello.workspace) {
        (Some(root), None) => root.clone(),
        (None, Some(root)) if root.is_absolute() => managed::workspace(&root)?,
        _ => anyhow::bail!("workspace not authorized"),
    };
    ensure!(!editor || !core.gate.status().0, "Core shutting down");
    let opening = core
        .gate
        .enter()
        .or_else(|| (!editor).then(|| core.gate.settle()).flatten())
        .context("Core is stopping")?;
    let project = core.project(&root)?;
    drop(opening);
    handle.block_on(respond(&mut input, handshake(core)))?;
    if editor {
        // --editor-mcp is an explicit profile-wide policy. A client-provided
        // --mcp-config is limited to its original root and explicit opt-in.
        // Never open a pathname supplied by a connection.
        let grants = match &core.grant_root {
            Some(allowed) if allowed != &root || hello.editor_grants != core.grant_file => None,
            _ => core.grants.clone(),
        };
        let connection = async {
            if framed {
                editor_bridge(input.into_inner(), root, core, grants).await
            } else {
                husk_acp_server::editor(
                    input.into_inner(),
                    root,
                    core.paths.clone(),
                    grants,
                    core.gate.clone(),
                )
                .await
            }
        };
        return handle.block_on(async {
            tokio::select! {_ = core.upgrade.closed()=>Ok(()), result=connection=>result}
        });
    }
    let mut view = None;
    loop {
        let bytes = handle.block_on(async {
            tokio::select! {
                _=core.upgrade.closed()=>anyhow::bail!("Core is stopping"),
                frame=timeout(Duration::from_secs(120),frame(&mut input))=>frame?,
            }
        })?;
        let reply = match serde_json::from_slice::<Request>(&bytes) {
            Ok(req) => {
                let job = core.gate.enter();
                let job = job.or_else(|| {
                    req.allowed_while_draining()
                        .then(|| core.gate.settle())
                        .flatten()
                });
                if job.is_none() {
                    json!({"error":"核心正在退出，请先处理未完成的任务"})
                } else {
                    let _grant = matches!(&req, Request::ChangeConnector { .. })
                        .then(|| core.manifests.read().unwrap());
                    match dispatch(core, &project, &mut view, req) {
                        Ok(value) => json!({"result":value}),
                        Err(error) => json!({"error":error}),
                    }
                }
            }
            Err(_) => json!({"error":"invalid request"}),
        };
        handle.block_on(reply::Channel::Desktop.send(&mut input, reply))?;
    }
}

fn submit(
    view: &mut SessionView,
    core: &Core,
    op: &str,
    text: String,
    key: Option<String>,
    client: Option<String>,
) -> Result<Value, String> {
    let client = client.as_deref().unwrap_or("desktop");
    if let Some(key) = key {
        return view.request(op, text, client, &key, &core.generation);
    }
    // Protocol v1 clients expect a boolean. Still retain their input on crash.
    let mut nonce = [0; 16];
    getrandom::fill(&mut nonce).map_err(|e| e.to_string())?;
    view.request(
        op,
        text,
        client,
        &format!("{:032x}", u128::from_le_bytes(nonce)),
        &core.generation,
    )?;
    Ok(json!(true))
}

fn dispatch(
    service: &Service,
    core: &Core,
    slot: &mut Option<SessionView>,
    req: Request,
) -> Result<Value, String> {
    use Request::*;
    match req {
        Info => {
            let mut info = core.info.clone();
            info["device_settings"] = service.devices.snapshot();
            Ok(info)
        }
        Receipt {
            id,
            request_id,
            client_id,
        } => {
            let id = id
                .or_else(|| slot.as_ref().map(SessionView::id))
                .ok_or("Missing session")?;
            core.host.receipt(
                id,
                client_id.as_deref().unwrap_or("desktop"),
                &request_id,
                &core.generation,
            )
        }
        Connectors => {
            let mut list = core.host.connectors()?;
            list["generation"] = json!(core.generation);
            Ok(list)
        }
        ChangeConnector {
            generation,
            epoch,
            source,
            revision,
            action,
        } => {
            if generation != core.generation {
                return Err("连接已中断，请核对会话记录后再操作。".into());
            }
            core.host.change_connector(source, revision, epoch, &action)
        }
        Draft { id } => core.host.draft(id),
        Tick => Ok(json!(format!(
            "{}-{}-{}:{}",
            core.generation,
            core.memory_version
                .load(std::sync::atomic::Ordering::Acquire),
            core.host.revision(),
            core.host.draft_version()
        ))),
        List => core.host.sessions(),
        Inspect { id, before } => {
            let mut snapshot = core.host.inspect(id, before)?;
            snapshot["generation"] = json!(core.generation);
            snapshot["interrupted_requests"] =
                json!(core.host.interrupted(id, &core.generation)?);
            Ok(snapshot)
        }
        Create | Attach { .. } => {
            let id = if let Attach { id } = req {
                Some(id)
            } else {
                None
            };
            let view = core.host.attach(id)?;
            let result =
                json!({"id":view.id(),"instance":view.instance(),"generation":core.generation});
            *slot = Some(view);
            Ok(result)
        }
        Recall { query } => Ok(json!(core.memory.memory_block(&query)?)),
        ReplaceNote {
            scope,
            key,
            expected,
            text,
        } => {
            let saved = core.memory.replace_persona(scope, &key, &expected, &text)?;
            core.memory_version
                .fetch_add(1, std::sync::atomic::Ordering::Release);
            Ok(json!(saved))
        }
        Remember { text } => {
            let saved = core.memory.remember_note(&text)?;
            core.memory_version
                .fetch_add(1, std::sync::atomic::Ordering::Release);
            Ok(json!(saved))
        }
        Memory => {
            let notes = core
                .memory
                .all_persona()?
                .into_iter()
                .map(|p| json!({"key":p.key,"value":p.value,"scope":p.scope}))
                .collect::<Vec<_>>();
            let facts = core
                .memory
                .review_rows()?
                .into_iter()
                .map(|row| json!({"id":row.id,"text":row.text()}))
                .collect::<Vec<_>>();
            Ok(json!({"notes":notes, "facts":facts}))
        }
        request => {
            let view = slot.as_mut().ok_or("attach a session first")?;
            let cmd = match request {
                DevicePrompt {
                    text,
                    request_id,
                    client_id,
                } => {
                    let legacy = request_id.is_none();
                    let key = request_id
                        .map(Ok)
                        .unwrap_or_else(shell::identity)
                        .map_err(|e| e.to_string())?;
                    let result = service.submit_device(
                        view,
                        text,
                        client_id.as_deref().unwrap_or("desktop"),
                        &key,
                        None,
                        false,
                    )?;
                    return Ok(if legacy { json!(true) } else { result });
                }
                DevicePoll { claim, .. } => return view.device_poll(claim),
                DeviceCheck { .. } | DeviceStage { .. } => return Err("需要专用设备连接".into()),
                DeviceChunk {
                    request,
                    offset,
                    data,
                } => return view.device_chunk(request, offset, &data),
                DeviceReply {
                    request,
                    result,
                    digest,
                    offset,
                    more,
                } => return view.device_reply(request, result, digest.as_deref(), offset, more),
                History { before } => return view.snapshot(before, 50),
                Event => return view.poll_event(),
                Edit { action, value } => return view.edit(&action, &value),
                Options => return view.options(),
                Configure {
                    key,
                    value,
                    provider,
                } => {
                    return view
                        .configure(&key, &value, provider.as_deref())
                        .map(|_| json!(true))
                }
                Enqueue {
                    text,
                    request_id,
                    client_id,
                } => return submit(view, core, "enqueue", text, request_id, client_id),
                Queue {
                    expected,
                    items,
                    revision,
                } => UiCommand::SetQueuedAt {
                    expected,
                    items,
                    revision,
                },
                Answer { request_id, answer } => UiCommand::AnswerQuestion { request_id, answer },
                Execution => {
                    return core.execution(view, husk_host::code_mode::HostExecutionAction::Status)
                }
                ScriptTool { enabled } => {
                    return core.execution(
                        view,
                        husk_host::code_mode::HostExecutionAction::SetScriptTool(enabled),
                    )
                }
                Strategy { strategy } => {
                    return core.execution(
                        view,
                        husk_host::code_mode::HostExecutionAction::SetScriptTool(
                            strategy.script_tool_enabled(),
                        ),
                    )
                }
                Resolve {
                    view_id,
                    revision,
                    decision,
                } => {
                    return core.execution(
                        view,
                        husk_host::code_mode::HostExecutionAction::Resolve {
                            view_id,
                            revision,
                            decision,
                        },
                    )
                }
                Prompt {
                    text,
                    request_id,
                    client_id,
                } => return submit(view, core, "prompt", text, request_id, client_id),
                Cancel => UiCommand::Cancel,
                Decide {
                    request_id,
                    approved,
                } => UiCommand::ToolDecision {
                    request_id,
                    approved,
                    action: None,
                },
                _ => unreachable!(),
            };
            view.submit(cmd)?;
            Ok(json!(true))
        }
    }
}

#[cfg(unix)]
fn retire_endpoint(ticket: &Path) {
    use std::os::unix::fs::FileTypeExt;
    let Ok(m) = ticket.symlink_metadata() else {
        return;
    };
    if !m.is_file() || m.nlink() != 1 || m.mode() & 0o077 != 0 {
        return;
    }
    let Ok(file) = husk_private_fs::read_file(ticket) else {
        return;
    };
    let Ok(info) = serde_json::from_reader::<_, Value>(file.take(4096)) else {
        return;
    };
    let Some(socket) = info["socket"].as_str().map(Path::new) else {
        return;
    };
    let Some(parent) = socket.parent() else {
        return;
    };
    if parent.parent() != Some(Path::new("/tmp"))
        || !parent
            .file_name()
            .is_some_and(|name| name.to_string_lossy().starts_with("husk-"))
        || socket != parent.join("core.sock")
        || managed::check_dir(parent).is_err()
    {
        return;
    }
    let Ok(meta) = socket.symlink_metadata() else {
        return;
    };
    // SAFETY: geteuid has no preconditions. Never remove a live or ambiguous endpoint.
    if !meta.file_type().is_socket()
        || meta.uid() != unsafe { libc::geteuid() }
        || meta.nlink() != 1
    {
        return;
    }
    if std::os::unix::net::UnixStream::connect(socket)
        .is_err_and(|e| e.kind() == std::io::ErrorKind::ConnectionRefused)
    {
        if fs::remove_file(socket).is_ok() {
            let _ = fs::remove_dir(parent);
        }
    }
}
