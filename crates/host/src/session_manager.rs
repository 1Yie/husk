//! `session_manager` — multi-session kernel wiring, frontend-agnostic.
//!
//! Each session owns a `SessionActor` on its own `kernel-rt` thread, so a
//! background turn keeps running when the user switches away. Every actor's
//! `UiEvent` stream is forwarded into one channel tagged with its `SessionId`.
//! `SessionStore` snapshots history at turn boundaries; `open_session` resumes
//! from the last snapshot.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use crate::prefs::project_name;
use crate::session::{Lifecycle, SessionActor, SessionConfig};
use agent_ipc::UiEvent;
use agent_kernel::channels::{UiSink, UiStatsSnapshot};
use agent_llm::{AppConfig, FastTier, ProviderFactory};
use agent_paths::AppPaths;
use agent_store::{SessionMeta, SessionStore};
use serde::{Deserialize, Serialize};

mod assembly;
mod dispatch;
pub use dispatch::Controlled;

pub struct SessionEvent {
    pub root: String,
    pub id: i64,
    pub owner: agent_kernel::tools::delegate::ChildOwner,
    pub event: UiEvent,
    lifecycle: std::sync::Weak<Lifecycle>,
}

impl SessionEvent {
    /// Advance once per logical event before transport retries.
    pub fn next_cursor(&self) -> Option<(u64, u64)> {
        let origin = self.lifecycle.upgrade()?;
        origin.attached().then(|| {
            (
                origin.instance(),
                origin
                    .sequence
                    .fetch_add(1, std::sync::atomic::Ordering::AcqRel)
                    + 1,
            )
        })
    }

    /// Check the producing instance without taking the manager lock for each delta.
    pub fn attached(&self) -> bool {
        self.lifecycle.upgrade().is_some_and(|l| l.attached())
    }
}

pub type SessionEvents = tokio::sync::mpsc::Receiver<SessionEvent>;

/// Detailed model description exposed to the UI.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelDetails {
    pub provider: String,
    pub model: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub reasoning: bool,
    #[serde(default)]
    pub supports_fast_mode: bool,
    #[serde(default)]
    pub supports_ultra_fast_mode: bool,
    #[serde(default)]
    pub thinking_level_map: Option<HashMap<String, Option<String>>>,
    #[serde(default)]
    pub available_levels: Vec<String>,
    /// Context window from the model's config entry — `None` means the
    /// engine's 256_000 default applies.
    #[serde(default)]
    pub context_window: Option<u64>,
    /// Maximum output tokens (`maxTokens`) — `None` means the adapter's own
    /// default cap applies. Shown in the model picker's detail line.
    #[serde(default)]
    pub max_tokens: Option<u32>,
    /// Pricing ($/1M tokens) from the model's config entry — `None` means
    /// "cost unknown, don't render a meter". The frontend turns the last
    /// `Usage` event into a $ figure against these rates.
    #[serde(default)]
    pub cost: Option<agent_llm::ModelCost>,
}

/// Aggregated model information for UI dropdowns.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionModelInfo {
    pub active_provider: String,
    pub active_model: String,
    #[serde(default)]
    pub active_thinking_level: Option<String>,
    #[serde(default)]
    pub active_fast_mode: FastTier,
    #[serde(default)]
    pub active_orch: crate::orch::Mode,
    #[serde(default)]
    pub orch_configured: bool,
    #[serde(default)]
    pub active_permission_mode: Option<String>,
    #[serde(default)]
    pub permission_modes: Vec<String>,
    /// Active agent mode (`build` | `plan` | `goal`) — the composer's
    /// mode picker reads this on load.
    #[serde(default)]
    pub active_agent_mode: Option<String>,
    /// Whether the reported provider and model identify a configured choice.
    #[serde(default)]
    pub configured: bool,
    pub config_path: Option<String>,
    pub models: Vec<ModelDetails>,
}

/// One conversation row inside a project (sidebar project tree).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectSessionRow {
    pub id: i64,
    pub title: String,
    pub preview: String,
    /// Unix seconds of last activity — the sidebar's cross-project "recent"
    /// list merges rows by this key.
    pub updated_at: u64,
    /// Only ever true for the active workspace's active session.
    pub active: bool,
    /// Live turn flag. Only the active workspace has actors to report it,
    /// so rows of other projects always read `false`.
    pub running: bool,
    /// Pinned within the workspace — leads the project's list.
    pub pinned: bool,
    /// Pinned globally — leads the cross-project 会话 list.
    #[serde(default)]
    pub pinned_global: bool,
    /// Archived — the sidebar shows it only under 已归档.
    #[serde(default)]
    pub archived: bool,
}

/// The store a sidebar session op addresses — see `edit_session_at`.
enum SessionTarget {
    Active,
    Other(SessionStore),
    Missing,
}

/// One project (workspace) with its full conversation list.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectOverview {
    pub root: String,
    pub name: String,
    pub last_opened: u64,
    /// This is the kernel's active workspace.
    pub current: bool,
    /// The built-in office pseudo-workspace (`~/.local/share/husk/office`)
    /// — the sidebar renders it as a fixed「办公」section instead of a
    /// regular project, and its sessions stay readable from every mode.
    #[serde(default)]
    pub office: bool,
    /// Every persisted conversation, newest first.
    pub sessions: Vec<ProjectSessionRow>,
}

/// What the project tree needs from the manager, copied out under its lock:
/// which store backs each project and the live overlay of every actor. Reading
/// the stores (`build`) parses every session index on disk — half a second on
/// a long-lived install — so it runs after the lock is released. Holding the
/// manager for that long stalled the event forwarder behind it, and every
/// event of every running session arrived late.
pub struct ProjectsSnapshot {
    projects: Vec<SnapshotProject>,
}

/// Memory-only capture. Resolving project paths/recents and opening stores is
/// deliberately deferred until the shell has released its manager mutex.
pub struct SidebarSeed {
    workspace_root: std::path::PathBuf,
    workspace_active: bool,
    store: Arc<SessionStore>,
    active_id: i64,
    live: HashMap<i64, (String, bool)>,
    parked: HashMap<String, HashMap<i64, (String, bool)>>,
}

/// A shell's lock-free sidebar input, not another cache. `project.sessions` is
/// empty; the shell chooses whether to list or read individual metas.
pub struct SidebarProjectSource {
    pub project: ProjectOverview,
    pub store: Option<Arc<SessionStore>>,
    pub live: HashMap<i64, (String, bool)>,
    pub active_id: i64,
}

pub const SIDEBAR_TEXT_CHARS: usize = 512;

/// Sidebar-only text projection: bound each field without splitting UTF-8.
/// These are Unicode scalars, not bytes; full-list/edit paths keep the original.
pub fn sidebar_text(text: &str) -> String {
    text.chars().take(SIDEBAR_TEXT_CHARS).collect()
}

impl SidebarProjectSource {
    pub fn row(&self, meta: SessionMeta) -> ProjectSessionRow {
        let live = self.live.get(&meta.id);
        ProjectSessionRow {
            id: meta.id,
            title: sidebar_text(&meta.title),
            preview: sidebar_text(
                live.map(|(preview, _)| preview.as_str())
                    .unwrap_or(&meta.preview),
            ),
            updated_at: meta.updated_at,
            active: self.project.current && meta.id == self.active_id,
            running: live.is_some_and(|(_, running)| *running),
            pinned: meta.pinned,
            pinned_global: meta.pinned_global,
            archived: meta.archived,
        }
    }
}

struct SnapshotProject {
    root: String,
    name: String,
    last_opened: u64,
    current: bool,
    office: bool,
    store: StoreRef,
    /// `(preview, running)` per live actor, keyed by session id.
    live: HashMap<i64, (String, bool)>,
    /// The active session of the current project — `0` everywhere else.
    active_id: i64,
}

/// Which store backs a project. Opening one reads its workspace row from disk,
/// so the snapshot keeps the path and `build` opens it.
enum StoreRef {
    /// The active workspace's store, already open on the manager.
    Open(Arc<SessionStore>),
    /// Any other project — opened only if it has session data.
    Existing(std::path::PathBuf),
}

impl StoreRef {
    fn open(self) -> Option<Arc<SessionStore>> {
        match self {
            Self::Open(store) => Some(store),
            Self::Existing(root) => SessionStore::open_existing(&root).map(Arc::new),
        }
    }
}

impl ProjectsSnapshot {
    /// Open only the single project matching `matches`, avoiding 16+ redundant
    /// `SessionStore::open_existing` calls on single-row queries (`sidebar_row`
    /// and `session_title`).
    pub fn sidebar_source_matching(
        self,
        mut matches: impl FnMut(&std::path::Path) -> bool,
    ) -> Option<SidebarProjectSource> {
        let p = self
            .projects
            .into_iter()
            .find(|p| matches(std::path::Path::new(&p.root)))?;
        Some(SidebarProjectSource {
            store: p.store.open(),
            live: p
                .live
                .into_iter()
                .map(|(id, (preview, running))| (id, (sidebar_text(&preview), running)))
                .collect(),
            active_id: p.active_id,
            project: ProjectOverview {
                root: p.root,
                name: p.name,
                last_opened: p.last_opened,
                current: p.current,
                office: p.office,
                sessions: Vec::new(),
            },
        })
    }

    /// Call after releasing the manager lock: opening an inactive store reads
    /// its workspace row. The result owns only handles and live projections.
    pub fn sidebar_sources(self) -> Vec<SidebarProjectSource> {
        self.projects
            .into_iter()
            .map(|p| SidebarProjectSource {
                store: p.store.open(),
                live: p
                    .live
                    .into_iter()
                    .map(|(id, (preview, running))| (id, (sidebar_text(&preview), running)))
                    .collect(),
                active_id: p.active_id,
                project: ProjectOverview {
                    root: p.root,
                    name: p.name,
                    last_opened: p.last_opened,
                    current: p.current,
                    office: p.office,
                    sessions: Vec::new(),
                },
            })
            .collect()
    }
    /// Read every project's session list from disk. No manager state is
    /// touched, so this must run without the manager lock.
    pub fn build(self) -> Vec<ProjectOverview> {
        self.projects
            .into_iter()
            .map(|p| {
                let sessions = p
                    .store
                    .open()
                    .map(|store| {
                        store
                            .list()
                            .into_iter()
                            .map(|m| {
                                let live = p.live.get(&m.id);
                                ProjectSessionRow {
                                    id: m.id,
                                    title: m.title,
                                    preview: live
                                        .map(|(preview, _)| preview.clone())
                                        .unwrap_or(m.preview),
                                    updated_at: m.updated_at,
                                    active: p.current && m.id == p.active_id,
                                    running: live.is_some_and(|(_, running)| *running),
                                    pinned: m.pinned,
                                    pinned_global: m.pinned_global,
                                    archived: m.archived,
                                }
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                ProjectOverview {
                    root: p.root,
                    name: p.name,
                    last_opened: p.last_opened,
                    current: p.current,
                    office: p.office,
                    sessions,
                }
            })
            .collect()
    }
}

impl SidebarSeed {
    /// Resolve outside the manager lock. The old full-list API uses this same
    /// project/office/parked identity logic, but does not use a paging cache.
    pub fn snapshot(self) -> ProjectsSnapshot {
        let canon = self
            .workspace_root
            .canonicalize()
            .unwrap_or(self.workspace_root);
        let office_root = crate::office::office_root().map(|p| p.canonicalize().unwrap_or(p));
        let recents = crate::prefs::load_recent_workspaces();
        let office_current = self.workspace_active && office_root.as_ref() == Some(&canon);
        let mut out = Vec::new();
        if self.workspace_active {
            out.push(SnapshotProject {
                root: canon.to_string_lossy().into_owned(),
                name: project_name(&canon, self.store.load_prefs().project_name),
                last_opened: 0,
                current: true,
                office: office_current,
                store: StoreRef::Open(self.store),
                live: self.live,
                active_id: self.active_id,
            });
        }
        if !office_current {
            if let Some(root) = &office_root {
                let key = root.to_string_lossy().into_owned();
                out.push(SnapshotProject {
                    live: self.parked.get(&key).cloned().unwrap_or_default(),
                    root: key,
                    name: project_name(root, None),
                    last_opened: 0,
                    current: false,
                    office: true,
                    store: StoreRef::Existing(root.clone()),
                    active_id: 0,
                });
            }
        }
        for w in recents {
            let canon = w.path.canonicalize().unwrap_or(w.path);
            let root = canon.to_string_lossy().into_owned();
            if let Some(existing) = out.iter_mut().find(|p| p.root == root) {
                existing.last_opened = w.last_opened;
                continue;
            }
            out.push(SnapshotProject {
                live: self.parked.get(&root).cloned().unwrap_or_default(),
                root,
                name: w.name,
                last_opened: w.last_opened,
                current: false,
                office: false,
                store: StoreRef::Existing(canon),
                active_id: 0,
            });
        }
        // Keep parked workspaces with active running turns visible even if they
        // fell past the 15-entry recents cap (or their dir briefly vanished), so
        // live background actors are never orphaned out of reach.
        let mut extra_parked: Vec<_> = self
            .parked
            .into_iter()
            .filter(|(root, live)| {
                live.values().any(|(_, running)| *running) && !out.iter().any(|p| p.root == *root)
            })
            .collect();
        extra_parked.sort_by(|a, b| a.0.cmp(&b.0));
        for (root, live) in extra_parked {
            let path = std::path::PathBuf::from(&root);
            let is_office = office_root.as_ref() == Some(&path);
            let name = project_name(&path, None);
            out.push(SnapshotProject {
                live,
                root,
                name,
                last_opened: 0,
                current: false,
                office: is_office,
                store: StoreRef::Existing(path),
                active_id: 0,
            });
        }
        ProjectsSnapshot { projects: out }
    }
}

fn live_overlay(handles: Option<&HashMap<i64, SessionHandle>>) -> HashMap<i64, (String, bool)> {
    handles
        .into_iter()
        .flatten()
        .filter(|(_, h)| h.lifecycle.live())
        .map(|(id, h)| (*id, (h.preview.clone(), h.running)))
        .collect()
}

/// A session's live handles — the actor runs on its own thread; these are
/// the UI's write endpoints into it.
pub struct SessionHandle {
    lifecycle: Arc<Lifecycle>,
    pub code_mode: Option<Arc<crate::code_mode::HostCodeModeHandler>>,
    #[allow(dead_code)]
    pub id: i64,
    cmd_tx: tokio::sync::mpsc::Sender<crate::command::UiCommand>,
    approvals: Arc<agent_kernel::approval::ApprovalInbox>,
    /// `AnswerQuestion` resolves the parked ask_question oneshot — same
    /// bypass-the-pump channel as `decision`.
    ask: Arc<agent_kernel::tools::registry::AskChannel>,
    permissions: Arc<std::sync::RwLock<agent_kernel::permissions::PermissionGate>>,
    /// The session's live agent mode — `SetAgentMode` writes here mid-turn
    /// so the next sampling round dispatches against the swapped registry.
    agent_mode: Arc<std::sync::RwLock<String>>,
    /// The session's live thinking level — the engine's shared slot. Read by
    /// `model_info` so the UI shows the session's actual value, which may
    /// differ from the stored default after a prefs change.
    thinking_level: Arc<std::sync::RwLock<Option<String>>>,
    /// What a background subagent is stopped by. The turn flag above is cleared
    /// at every turn start, so a child that outlives its turn needs this one.
    background_cancel: Arc<std::sync::atomic::AtomicBool>,
    pub child_owner: agent_kernel::tools::delegate::ChildOwner,
    fast_mode: Arc<std::sync::RwLock<FastTier>>,
    orch: crate::orch::Preference,
    /// Last deployment confirmed by the actor.
    model: Arc<std::sync::RwLock<(String, String)>>,
    steer_tx: tokio::sync::mpsc::Sender<String>,
    /// The manager commits parked prompts here even while the actor is busy.
    queue: Arc<Mutex<std::collections::VecDeque<String>>>,
    /// Direct cancel flag — set `true` to abort the in-flight turn. Bypasses
    /// the command pump so a Cancel isn't queued behind `run_turn`.
    cancel: Arc<std::sync::atomic::AtomicBool>,
    shutdown: Arc<tokio::sync::Notify>,
    /// Sidebar preview — updated from events + turn boundaries.
    pub preview: String,
    /// True while this session's actor is mid-turn (drives the ⟳ marker).
    pub running: bool,
    /// This session's UI event queue — kept here so the shell can read the
    /// delivery counters (coalesced/dropped deltas, queue high-water mark)
    /// without reaching into the actor.
    ui: UiSink,
    /// The session's background jobs — listed and controlled from here, not
    /// through the pump, so a kill lands while a turn is running.
    bg_jobs: Arc<agent_tools_shell::bg::BgRegistry>,
    /// The entries the actor read back from the session's job record — listed
    /// ahead of the live jobs and removable from here.
    bg_restored: crate::session::BgRestored,
    /// The session's linked workspaces — the same handle the actor's tool
    /// context reads, so a grant applies to the next call without the pump.
    pub linked_roots: Arc<agent_capabilities::LinkedRoots>,
    /// The actor's notice channel — a mid-session grant is announced on
    /// the model's next turn through it.
    notices: tokio::sync::mpsc::Sender<String>,
}

impl Drop for SessionHandle {
    fn drop(&mut self) {
        use std::sync::atomic::Ordering;
        self.lifecycle.close();
        self.cancel.store(true, Ordering::Release);
        self.background_cancel.store(true, Ordering::Release);
        self.ask.clear();
        agent_kernel::tools::delegate::abort_children(self.child_owner);
        self.shutdown.notify_one();
    }
}
// Trust and toggle files are shared across workspace runtimes. Serialize their
// read-modify-write operations, releasing the guard before any handshake.
static PLUGIN_SETTINGS: Mutex<()> = Mutex::new(());

/// A reload holds only the owning workspace's lock, including during boot.
pub struct WorkspacePlugins {
    pub router: crate::plugins::RuntimePluginHandle,
    hooks: agent_kernel::hooks::HookChain,
    root: std::path::PathBuf,
    paths: AppPaths,
    reload: Mutex<()>,
}

impl WorkspacePlugins {
    fn start(root: &std::path::Path, paths: &AppPaths) -> Arc<Self> {
        let workspace = Arc::new(Self {
            router: Arc::new(std::sync::RwLock::new(None)),
            hooks: agent_kernel::hooks::HookChain::new(),
            root: root.to_owned(),
            paths: paths.clone(),
            reload: Mutex::new(()),
        });
        workspace.refresh_in_background();
        workspace
    }

    fn refresh_in_background(self: &Arc<Self>) {
        let loading = self.clone();
        std::thread::Builder::new()
            .name("workspace-plugins".into())
            .spawn(move || {
                loading.refresh(None);
            })
            .expect("start workspace plugin loader");
    }

    fn snapshot(&self) -> Option<Arc<agent_plugin::PluginManager>> {
        self.router
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    fn refresh(&self, reconnect: Option<&std::path::Path>) -> Vec<serde_json::Value> {
        let _guard = self.reload.lock().unwrap_or_else(|e| e.into_inner());
        let previous = self.snapshot();
        // Stdio reader tasks must outlive the call that initiated registration.
        let manager = plugin_runtime().block_on(agent_plugin::reload_with_reconnect(
            &self.root,
            &self.paths,
            &crate::sandbox_prefs::protected_paths(&self.paths),
            previous.as_deref(),
            reconnect,
        ));
        let status = manager.status();
        let hooks = crate::plugins::manifest_hooks(manager.hook_specs());
        let mut current = self.router.write().unwrap_or_else(|e| e.into_inner());
        self.hooks.replace(hooks);
        *current = Some(Arc::new(manager));
        status
    }

    fn selected(&self, id: &str, source: &str) -> Result<agent_plugin::PluginManifest, String> {
        let (path, raw) = crate::plugins::selected_manifest(&self.root, &self.paths, id, source)?;
        let mut manifest: agent_plugin::PluginManifest =
            serde_json::from_value(raw).map_err(|e| e.to_string())?;
        manifest.dir = path.parent().ok_or("缺少插件目录")?.to_owned();
        Ok(manifest)
    }

    pub fn reconnect(&self, id: &str, source: &str) -> Result<serde_json::Value, String> {
        let manifest = self.selected(id, source)?;
        if matches!(manifest.kind, Some(agent_plugin::PluginKind::Wasm))
            || !manifest
                .entry
                .as_ref()
                .is_some_and(serde_json::Value::is_object)
        {
            return Err("请选择 MCP 连接器".into());
        }
        let mut status = self
            .refresh(Some(&manifest.dir))
            .into_iter()
            .find(|s| s["id"] == id && s["dir"] == source)
            .ok_or("该连接器未加载，请检查同名配置")?;
        status["ok"] = status["connected"].clone();
        if status["ok"] != true && status["error"].as_str().unwrap_or_default().is_empty() {
            status["error"] = serde_json::json!("连接器已禁用");
        }
        Ok(status)
    }
}

/// The multi-session kernel manager — frontend-agnostic. Owns all live
/// actors' handles + the tagged event queue; the frontend keeps
/// `active_id` and renders that session's stream.
pub struct SessionManager {
    selection_epoch: u64,
    code_mode_runtime: Option<crate::code_mode::HostCodeModeConfig>,
    /// Where the host keeps config and workspace-local state. Supplied by the
    /// product, which knows its own name.
    paths: AppPaths,
    store: Arc<SessionStore>,
    provider_cfg: AppConfig,
    /// mtime of the config file at the last load. `None` means "reload on the
    /// next check" — the file was missing, or a reload could not be delivered.
    config_stamp: Option<std::time::SystemTime>,
    handles: HashMap<i64, SessionHandle>,
    /// Live actors of workspaces the user switched AWAY from — parked by
    /// canonical root so a background turn keeps running (and keeps its
    /// command/approval endpoints) until the user returns. Restored into
    /// `handles` on the next `switch_workspace` back. Product rule:
    /// switching never kills the turn — not even across workspaces.
    parked: HashMap<String, HashMap<i64, SessionHandle>>,
    /// Removed workspaces can still have an in-flight checkpoint writer.
    closing: Vec<(std::path::PathBuf, Arc<Lifecycle>)>,
    event_tx: tokio::sync::mpsc::Sender<SessionEvent>,
    plugins: Option<Arc<WorkspacePlugins>>,
    parked_plugins: HashMap<std::path::PathBuf, Arc<WorkspacePlugins>>,
    /// Sidebar metadata (persisted index + live preview overrides).
    pub metas: Vec<SessionMeta>,
    /// The session the stream is showing.
    pub active_id: i64,
    /// Active provider + model names — surfaced on the status bar.
    pub provider_name: String,
    pub model_name: String,
    /// The settings-pane default model (`active_model` in Agent 偏好) —
    /// fills the gap between a workspace's saved model and the config's
    /// own `active_*`. `None` → resolve_provider's config default.
    pub default_provider: Option<String>,
    pub default_model: Option<String>,
    /// Global subagent default `(provider, model)` — pushed into every actor
    /// so `delegate` children run on it. `None` → children follow the parent.
    pub subagent_model: Option<(String, String)>,
    /// Global subagent thinking level — pushed with `subagent_model`.
    /// `None` → children follow the parent session's level.
    pub subagent_thinking_level: Option<String>,
    /// Active thinking intensity level across sessions (e.g. "medium", "high").
    pub active_thinking_level: Option<String>,
    /// Active permission mode across sessions (e.g. "default", "acceptEdits", "auto").
    pub permission_mode: String,
    /// Active agent mode across sessions (`build` | `plan` | `goal`).
    pub agent_mode: String,
    /// Which mode the app opens in — `last` (上次使用) | `build` (编程) |
    /// `office` (工作).
    /// Mirrored from the persisted defaults so the settings pane can
    /// round-trip it; the boot decision itself already happened in
    /// `spawn_at`.
    pub default_workspace_mode: String,
    /// Fraction of the context window that triggers compaction — the
    /// settings UI's 70/80/90% choices; applies to actors spawned after set.
    pub compact_at: f32,
    /// Seconds an approval card may sit unanswered — the settings window's
    /// default for new sessions, broadcast to live ones when it changes.
    pub approval_timeout_secs: u64,
    /// The same bound for an `ask_question` card.
    pub question_timeout_secs: u64,
    /// Memory subsystem master switch — global default from the settings
    /// window; applies to sessions spawned after set.
    pub memory_enabled: bool,
    /// Model distillation switch — `false` keeps deterministic episode/fact
    /// writes but drops the per-turn summarizer model call.
    pub memory_distill: bool,
    /// Semantic recall switch — `false` scores recall on the hash vector even
    /// in a build that carries the sentence encoder.
    pub semantic_recall: bool,
    /// Workspace root (for git branch / cwd display).
    pub workspace_root: std::path::PathBuf,
    /// Workspace is open. `false` = empty state: no actors, no sessions.
    pub workspace_active: bool,
}

/// Process-lifetime runtime that owns plugin (MCP) background tasks.
/// Must outlive every `load_all`: the stdio demux reader is spawned on it.
pub(crate) fn plugin_runtime() -> &'static tokio::runtime::Runtime {
    static RT: std::sync::OnceLock<tokio::runtime::Runtime> = std::sync::OnceLock::new();
    RT.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("plugin-rt")
            .enable_all()
            .build()
            .expect("plugin runtime")
    })
}

impl SessionManager {
    /// Configure trusted process grants for actors created after this call.
    pub fn configure_code_mode_runtime(&mut self, config: crate::code_mode::HostCodeModeConfig) {
        self.code_mode_runtime = Some(config);
    }

    pub fn begin_execution_request(
        &self,
        root: &str,
        session_id: i64,
        action: crate::code_mode::HostExecutionAction,
    ) -> Result<tokio::sync::oneshot::Receiver<Result<serde_json::Value, String>>, String> {
        let handle = self
            .handle_at(root, session_id)
            .ok_or("session is not open in the requested workspace")?;
        if handle.running {
            return Err("execution control requires an idle session".into());
        }
        let (request, reply) =
            crate::code_mode::HostExecutionRequest::new(root.into(), session_id, action);
        handle
            .cmd_tx
            .try_send(crate::command::UiCommand::HostExecution(request))
            .map_err(|e| format!("execution control could not be queued: {e}"))?;
        Ok(reply)
    }

    /// Mutable access to a session's live handle in the ACTIVE workspace
    /// (sidebar running/preview).
    pub fn handle_mut(&mut self, id: i64) -> Option<&mut SessionHandle> {
        self.handles.get_mut(&id)
    }

    fn canonical_root_key(root: &str) -> std::borrow::Cow<'_, str> {
        let p = std::path::Path::new(root);
        match p.canonicalize() {
            Ok(c) => {
                let s = c.to_string_lossy();
                if s == root {
                    std::borrow::Cow::Borrowed(root)
                } else {
                    std::borrow::Cow::Owned(s.into_owned())
                }
            }
            Err(_) => std::borrow::Cow::Borrowed(root),
        }
    }

    /// Read-only twin of [`Self::handle_mut_at`] — a session's live handle
    /// wherever it lives (active workspace or `parked`).
    pub fn handle_at(&self, root: &str, id: i64) -> Option<&SessionHandle> {
        if self.workspace_root.to_string_lossy() == root {
            return self.handles.get(&id).filter(|h| h.lifecycle.live());
        }
        if let Some(h) = self.parked.get(root).and_then(|m| m.get(&id)) {
            return Some(h).filter(|h| h.lifecycle.live());
        }
        let canon = Self::canonical_root_key(root);
        if canon.as_ref() == root {
            return None;
        }
        if self.workspace_root.to_string_lossy() == canon.as_ref() {
            self.handles.get(&id)
        } else {
            self.parked.get(canon.as_ref())?.get(&id)
        }
        .filter(|h| h.lifecycle.live())
    }

    /// A session's background-job registry, wherever its actor lives. Cloned
    /// out so the caller can drop the manager lock before a `kill` waits on
    /// the monitor. `None` for a session with no live actor — it has no jobs.
    pub fn bg_registry(
        &self,
        root: &str,
        id: i64,
    ) -> Option<Arc<agent_tools_shell::bg::BgRegistry>> {
        self.handle_at(root, id).map(|h| h.bg_jobs.clone())
    }

    /// The 后台 view's list for a session: the entries earlier processes left
    /// in its record, then its live jobs; with no actor up, just the record.
    /// A job the record still calls running died with the process that ran it
    /// — the app was closed — so it reads as interrupted rather than as work
    /// still going.
    pub fn bg_jobs_for_display(&self, root: &str, id: i64) -> serde_json::Value {
        if let Some(h) = self.handle_at(root, id) {
            return crate::session::bg_snapshot(&h.bg_restored, &h.bg_jobs);
        }
        let saved = self.bg_store(root).and_then(|s| s.load_bg_jobs(id));
        serde_json::Value::Array(
            saved
                .map(crate::session::restored_bg_jobs)
                .unwrap_or_default(),
        )
    }

    /// Drop one restored entry from a session's job record, returning the list
    /// the pane should show. `None` when `job` is not a restored entry — a live
    /// job, which only its registry can remove.
    pub fn remove_bg_record(&self, root: &str, id: i64, job: &str) -> Option<serde_json::Value> {
        let store = self.bg_store(root)?;
        let is_job = |e: &serde_json::Value| e.get("id").and_then(|v| v.as_str()) == Some(job);
        if let Some(h) = self.handle_at(root, id) {
            {
                let mut restored = h.bg_restored.lock().ok()?;
                let before = restored.len();
                restored.retain(|e| !is_job(e));
                if restored.len() == before {
                    return None;
                }
            }
            // The registry did not change, so its feed will not write this.
            let _ = store.save_bg_jobs(id, &crate::session::bg_record(&h.bg_restored, &h.bg_jobs));
            return Some(crate::session::bg_snapshot(&h.bg_restored, &h.bg_jobs));
        }
        let mut list = crate::session::restored_bg_jobs(store.load_bg_jobs(id)?);
        list.retain(|e| !is_job(e));
        let jobs = serde_json::Value::Array(list);
        let _ = store.save_bg_jobs(id, &jobs);
        Some(jobs)
    }

    /// The store a session of `root` keeps its record in. Records sit in each
    /// workspace's own directory, so a parked workspace's session must not be
    /// looked up in the active one's.
    fn bg_store(&self, root: &str) -> Option<Arc<SessionStore>> {
        if self.workspace_root.to_string_lossy() == root {
            return Some(self.store.clone());
        }
        let canon = Self::canonical_root_key(root);
        if self.workspace_root.to_string_lossy() == canon.as_ref() {
            return Some(self.store.clone());
        }
        SessionStore::open_existing(std::path::Path::new(canon.as_ref())).map(Arc::new)
    }
    // ---- linked workspaces ------------------------------------------------

    /// The hub every grant of `root` goes through — the manager's ops and a
    /// running actor's approval card share one instance, so a grant made in a
    /// background window is live in this one too, and a revocation reaches
    /// every window that was already open.
    pub fn links_hub(&self, root: &str) -> Arc<crate::links::LinkHub> {
        crate::links::hub_for(std::path::Path::new(root), &self.paths)
    }

    /// Mutable access to a session's live handle wherever it lives — the
    /// event forwarder uses this since a background workspace's actor
    /// keeps emitting after a switch (its handle sits in `parked`).
    /// `root` is the canonical workspace root the event was tagged with.
    pub fn handle_mut_at(&mut self, root: &str, id: i64) -> Option<&mut SessionHandle> {
        if self.workspace_root.to_string_lossy() == root {
            return self.handles.get_mut(&id);
        }
        if self.parked.contains_key(root) {
            return self.parked.get_mut(root)?.get_mut(&id);
        }
        let canon = Self::canonical_root_key(root);
        if canon.as_ref() == root {
            return None;
        }
        if self.workspace_root.to_string_lossy() == canon.as_ref() {
            self.handles.get_mut(&id)
        } else {
            self.parked.get_mut(canon.as_ref())?.get_mut(&id)
        }
    }

    /// Boot: open the store, resume-or-create the first session, spawn its
    /// actor + forwarder.
    /// Boot the manager + return its `(session_id, UiEvent)` receiver.
    ///
    /// The receiver is the frontend's event tap — the iced shell drains it
    /// on `Tick`, the Tauri shell forwards it into `app.emit`. It's split
    /// out (rather than held on `self`) so the frontend can move it into a
    /// forwarder thread without partially moving the manager.
    pub fn spawn(paths: AppPaths) -> std::io::Result<(Self, SessionEvents)> {
        Self::spawn_at(None, paths)
    }

    /// Boot the manager at a specific workspace root (or current directory / most recent).
    pub fn spawn_at(
        root: Option<std::path::PathBuf>,
        paths: AppPaths,
    ) -> std::io::Result<(Self, SessionEvents)> {
        Self::spawn_at_with_runtime(root, paths, None)
    }

    /// Boot with app-owned grants before resuming or creating the first actor.
    pub fn spawn_with_code_mode_runtime(
        paths: AppPaths,
        runtime: crate::code_mode::HostCodeModeConfig,
    ) -> std::io::Result<(Self, SessionEvents)> {
        Self::spawn_at_with_runtime(None, paths, Some(runtime))
    }

    fn spawn_at_with_runtime(
        root: Option<std::path::PathBuf>,
        paths: AppPaths,
        runtime: Option<crate::code_mode::HostCodeModeConfig>,
    ) -> std::io::Result<(Self, SessionEvents)> {
        // The session database is a process-wide singleton, so its directory is
        // set once here rather than passed to every read.
        crate::office::init_store(paths.data_dir.clone());
        // Global user defaults — the settings window's stored preference.
        // Loaded up here because the「默认进入」row decides the boot root
        // below; every later layer reads this same snapshot.
        let defaults = crate::prefs::try_load_default_preferences();
        // Semantic recall is a switch on top of the build feature: the
        // embedding model is only loaded when the user asked for it, and
        // nothing about recall changes until it is up. Memory off means recall
        // off — the model is a download and a resident quarter-gigabyte, and
        // the master switch governs that cost.
        let (memory_on, semantic_on) = defaults
            .as_ref()
            .map(|d| (d.memory_enabled, d.semantic_recall))
            .unwrap_or((true, false));
        agent_context::memory::semantic::set_enabled(
            memory_on && semantic_on,
            paths.data_dir.join("models"),
        );
        // No explicit root → the boot workspace `default_workspace_mode`
        // asks for. Nothing to open → empty state (no cwd fallback — don't
        // silently attach the launch directory).
        let cwd: Option<std::path::PathBuf> = root
            .or_else(|| boot_workspace(defaults.as_ref(), &crate::prefs::load_recent_workspaces()));
        let cfg = AppConfig::load(&paths.config_dir, None).unwrap_or_default();
        // Only dedicated session forwarders block here. Slow shells
        // apply pressure to the per-session coalescing queues, never to
        // engine threads or to an unbounded global delta backlog.
        let (event_tx, event_rx) = tokio::sync::mpsc::channel(1024);
        let (_p, default_model, default_pname) = resolve_provider(&cfg);

        // Empty boot: inert store, no actors, no metas.
        let Some(cwd) = cwd else {
            let store = Arc::new(SessionStore::open_or_transient(
                &agent_store::app_data_dir().unwrap_or_else(|| std::path::PathBuf::from("/tmp")),
            )?);
            let defaults = crate::prefs::try_load_default_preferences();
            if let Some(d) = &defaults {
                crate::sandbox_prefs::set(crate::sandbox_prefs::SandboxLimits {
                    enabled: d.sandbox_enabled,
                    network: d
                        .sandbox_network
                        .as_deref()
                        .and_then(crate::sandbox_prefs::network_from_label),
                    max_memory_mb: d.sandbox_max_memory_mb,
                    max_processes: d.sandbox_max_processes,
                    allowed_domains: d.sandbox_allowed_domains.clone().unwrap_or_default(),
                    denied_domains: d.sandbox_denied_domains.clone().unwrap_or_default(),
                    extra_ro_mounts: agent_skills::scanner::global_skill_roots(),
                    extra_rw_mounts: Vec::new(),
                });
            }
            // No workspace yet — the settings-pane default pair is the only
            // override below config.active_* that can apply here.
            let (empty_pname, empty_model) = resolve_model_pair(
                &None,
                &None,
                defaults.as_ref(),
                &cfg.providers,
                (default_pname.clone(), default_model.clone()),
            );
            let mut mgr = Self {
                selection_epoch: 0,
                code_mode_runtime: None,
                paths: paths.clone(),
                plugins: None,
                parked_plugins: HashMap::new(),
                metas: Vec::new(),
                store,
                provider_cfg: cfg,
                config_stamp: Self::config_stamp_now(&paths.config_dir),
                handles: HashMap::new(),
                parked: HashMap::new(),
                closing: Vec::new(),
                event_tx,
                active_id: 0,
                provider_name: empty_pname,
                model_name: empty_model,
                default_provider: defaults.as_ref().and_then(|d| d.active_provider.clone()),
                default_model: defaults.as_ref().and_then(|d| d.active_model.clone()),
                subagent_model: defaults.as_ref().and_then(|d| d.subagent_pair()),
                subagent_thinking_level: defaults
                    .as_ref()
                    .and_then(|d| d.subagent_thinking_level.clone()),
                active_thinking_level: defaults.as_ref().and_then(|d| d.thinking_level.clone()),
                permission_mode: defaults
                    .as_ref()
                    .map(|d| d.permission_mode.clone())
                    .unwrap_or_else(|| crate::prefs::DEFAULT_PERMISSION_MODE.into()),
                agent_mode: defaults
                    .as_ref()
                    .map(|d| d.agent_mode.clone())
                    .unwrap_or_else(|| "build".into()),
                default_workspace_mode: defaults
                    .as_ref()
                    .map(|d| d.default_workspace_mode.clone())
                    .unwrap_or_else(|| "last".into()),
                compact_at: defaults
                    .as_ref()
                    .map(|d| d.compact_at)
                    .unwrap_or(agent_kernel::compaction::COMPACT_AT),
                approval_timeout_secs: defaults
                    .as_ref()
                    .map(|d| d.approval_timeout_secs)
                    .unwrap_or(crate::prefs::DEFAULT_APPROVAL_TIMEOUT_SECS),
                question_timeout_secs: defaults
                    .as_ref()
                    .map(|d| d.question_timeout_secs)
                    .unwrap_or(crate::prefs::DEFAULT_QUESTION_TIMEOUT_SECS),
                memory_enabled: defaults.as_ref().map(|d| d.memory_enabled).unwrap_or(true),
                memory_distill: defaults.as_ref().map(|d| d.memory_distill).unwrap_or(true),
                semantic_recall: defaults.as_ref().is_some_and(|d| d.semantic_recall),
                workspace_root: std::path::PathBuf::new(),
                workspace_active: false,
            };
            if let Some(runtime) = runtime {
                mgr.configure_code_mode_runtime(runtime);
            }
            return Ok((mgr, event_rx));
        };

        if crate::office::is_office_root(&cwd) {
            // The office dir lives under the app data dir and is created
            // lazily — create BEFORE canonicalizing so symlinked data dirs
            // (e.g. /var -> /private/var) resolve identically on first boot.
            let _ = std::fs::create_dir_all(&cwd);
        }
        let canon = cwd.canonicalize().unwrap_or_else(|_| cwd.clone());
        let store = Arc::new(SessionStore::open_or_transient(&canon)?);

        let prefs = workspace_layer(&canon, &store.load_prefs());
        crate::prefs::record_recent_workspace(&canon, prefs.project_name.clone());
        // `defaults` (loaded at the top of `spawn_at`) fills any gap the
        // workspace prefs leave. Absent file → built-ins.
        // Model resolution order: workspace's saved pair → the settings
        // pane's default pair (Agent 偏好 active_model) → the config's
        // active_provider/active_model → first provider fallback. Every
        // layer validates the provider still exists in `providers`.
        let (provider_name, model_name) = resolve_model_pair(
            &prefs.provider,
            &prefs.model,
            defaults.as_ref(),
            &cfg.providers,
            (default_pname.clone(), default_model.clone()),
        );
        let permission_mode = prefs
            .permission_mode
            .or_else(|| defaults.as_ref().map(|d| d.permission_mode.clone()))
            .unwrap_or_else(|| crate::prefs::DEFAULT_PERMISSION_MODE.into());
        let agent_mode = resolve_agent_mode(
            &canon,
            &prefs.agent_mode,
            defaults.as_ref().map(|d| &d.agent_mode),
        );
        let active_thinking_level = prefs
            .thinking_level
            .or_else(|| defaults.as_ref().and_then(|d| d.thinking_level.clone()));
        let compact_at = defaults
            .as_ref()
            .map(|d| d.compact_at)
            .unwrap_or(agent_kernel::compaction::COMPACT_AT);
        let approval_timeout_secs = defaults
            .as_ref()
            .map(|d| d.approval_timeout_secs)
            .unwrap_or(crate::prefs::DEFAULT_APPROVAL_TIMEOUT_SECS);
        let question_timeout_secs = defaults
            .as_ref()
            .map(|d| d.question_timeout_secs)
            .unwrap_or(crate::prefs::DEFAULT_QUESTION_TIMEOUT_SECS);
        let memory_enabled = defaults.as_ref().map(|d| d.memory_enabled).unwrap_or(true);
        let memory_distill = defaults.as_ref().map(|d| d.memory_distill).unwrap_or(true);
        let semantic_recall = defaults
            .as_ref()
            .map(|d| d.semantic_recall)
            .unwrap_or(false);
        // Sandbox overrides are process-global — seed the slot once so
        // process tools read them even before the settings window opens.
        if let Some(d) = &defaults {
            crate::sandbox_prefs::set(crate::sandbox_prefs::SandboxLimits {
                enabled: d.sandbox_enabled,
                network: d
                    .sandbox_network
                    .as_deref()
                    .and_then(crate::sandbox_prefs::network_from_label),
                max_memory_mb: d.sandbox_max_memory_mb,
                max_processes: d.sandbox_max_processes,
                allowed_domains: d.sandbox_allowed_domains.clone().unwrap_or_default(),
                denied_domains: d.sandbox_denied_domains.clone().unwrap_or_default(),
                extra_ro_mounts: agent_skills::scanner::global_skill_roots(),
                extra_rw_mounts: Vec::new(),
            });
        }

        let config_stamp = Self::config_stamp_now(&paths.config_dir);
        let mut mgr = Self {
            selection_epoch: 0,
            code_mode_runtime: None,
            plugins: Some(WorkspacePlugins::start(&canon, &paths)),
            parked_plugins: HashMap::new(),
            paths,
            metas: store.list(),
            store,
            provider_cfg: cfg,
            config_stamp,
            handles: HashMap::new(),
            parked: HashMap::new(),
            closing: Vec::new(),
            event_tx,
            active_id: 0,
            provider_name,
            model_name,
            default_provider: defaults.as_ref().and_then(|d| d.active_provider.clone()),
            default_model: defaults.as_ref().and_then(|d| d.active_model.clone()),
            subagent_model: defaults.as_ref().and_then(|d| d.subagent_pair()),
            subagent_thinking_level: defaults
                .as_ref()
                .and_then(|d| d.subagent_thinking_level.clone()),
            active_thinking_level,
            permission_mode,
            agent_mode,
            default_workspace_mode: defaults
                .as_ref()
                .map(|d| d.default_workspace_mode.clone())
                .unwrap_or_else(|| "last".into()),
            compact_at,
            approval_timeout_secs,
            question_timeout_secs,
            memory_enabled,
            memory_distill,
            semantic_recall,
            workspace_root: canon,
            workspace_active: true,
        };

        if let Some(runtime) = runtime {
            mgr.configure_code_mode_runtime(runtime);
        }
        // Resume the session the user last had open; fall back to the
        // most recent when it no longer exists, or start fresh.
        let first = mgr
            .store
            .last_active()
            .filter(|id| mgr.metas.iter().any(|m| m.id == *id))
            .or_else(|| mgr.metas.iter().find(|m| !m.archived).map(|m| m.id));
        match first {
            Some(id) => mgr.open_session(id)?,
            // Auto-create only for a workspace that has NEVER had a session —
            // one the user emptied by deleting them all stays empty until
            // they make a new one themselves.
            None => {
                if !mgr.store.ever_used() {
                    mgr.new_session()?;
                }
            }
        }
        Ok((mgr, event_rx))
    }

    fn park_for_switch(&mut self, canon: std::path::PathBuf) {
        // Park the outgoing workspace's handles keyed by its canonical
        // root — its actors keep running their turns (events stay tagged
        // with that root) and their command/approval endpoints stay live,
        // so switching back reconnects the still-running session instead
        // of respawning from the last snapshot. `handles.clear()` here
        // used to orphan every actor mid-turn: the stream kept flowing
        // but cancel/steer/approve became unreachable forever.
        let was_active = std::mem::replace(&mut self.workspace_active, true);
        crate::browser::deactivate(&self.workspace_root, self.active_id);
        let old_root = std::mem::replace(&mut self.workspace_root, canon);
        if old_root != self.workspace_root {
            if let Some(h) = self.active() {
                h.lifecycle.park();
            }
        }
        let old_handles = std::mem::take(&mut self.handles);
        if was_active && !old_handles.is_empty() {
            self.parked
                .insert(old_root.to_string_lossy().into_owned(), old_handles);
            if let Some(runtime) = self.plugins.take() {
                self.parked_plugins.insert(old_root, runtime);
            }
        }
    }

    /// Return to the coding welcome page without closing live office sessions.
    pub fn leave_office(&mut self) -> std::io::Result<()> {
        if !self.workspace_active {
            return Ok(());
        }
        if !crate::office::is_office_root(&self.workspace_root) {
            return Err(std::io::Error::other("当前工作区已切换"));
        }
        self.discard_if_empty(self.active_id);
        self.park_for_switch(std::path::PathBuf::new());
        self.workspace_active = false;
        self.active_id = 0;
        self.metas.clear();
        self.plugins = None;
        self.agent_mode = "build".into();
        Ok(())
    }

    /// Switch to another workspace directory: opens that workspace's session store,
    /// sets active workspace, records in recents, and loads or creates its session.
    pub fn switch_workspace(&mut self, new_root: std::path::PathBuf) -> std::io::Result<()> {
        // The office pseudo-workspace lives under the app data dir and is
        // created lazily on first entry — canonicalize + the workspace
        // scan need a real directory.
        if crate::office::is_office_root(&new_root) {
            let _ = std::fs::create_dir_all(&new_root);
        }
        let canon = new_root.canonicalize().unwrap_or_else(|_| new_root.clone());
        self.closing.retain(|(_, lifecycle)| lifecycle.closing());
        if self.closing.iter().any(|(root, _)| root == &canon) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::WouldBlock,
                "工作区仍在关闭，请稍后再打开",
            ));
        }
        let store = Arc::new(SessionStore::open(&canon)?);
        let mut metas = store.list();
        let first = store
            .last_active()
            .filter(|id| metas.iter().any(|m| m.id == *id && !m.archived))
            .or_else(|| metas.iter().find(|m| !m.archived).map(|m| m.id));
        let first = match first {
            Some(id) => {
                let handle = if canon == self.workspace_root {
                    self.handles.get(&id)
                } else {
                    self.parked
                        .get(canon.to_string_lossy().as_ref())
                        .and_then(|handles| handles.get(&id))
                };
                let history = Self::prepare_selection(&store, id, handle)?;
                Some((id, history))
            }
            None if !store.ever_used() => {
                let id = Self::create_session(&store)?;
                metas = store.list();
                Some((id, None))
            }
            None => None,
        };
        let prefs = workspace_layer(&canon, &store.load_prefs());
        let defaults = crate::prefs::try_load_default_preferences();
        let (_p, default_model, default_pname) = resolve_provider(&self.provider_cfg);
        // Same chain as spawn: workspace pair → Agent 偏好 default →
        // config active_* → first provider.
        let (provider_name, model_name) = resolve_model_pair(
            &prefs.provider,
            &prefs.model,
            defaults.as_ref(),
            &self.provider_cfg.providers,
            (default_pname, default_model),
        );
        self.default_provider = defaults.as_ref().and_then(|d| d.active_provider.clone());
        self.default_model = defaults.as_ref().and_then(|d| d.active_model.clone());
        self.permission_mode = prefs
            .permission_mode
            .or_else(|| defaults.as_ref().map(|d| d.permission_mode.clone()))
            .unwrap_or_else(|| crate::prefs::DEFAULT_PERMISSION_MODE.into());
        self.agent_mode = resolve_agent_mode(
            &canon,
            &prefs.agent_mode,
            defaults.as_ref().map(|d| &d.agent_mode),
        );
        self.active_thinking_level = prefs
            .thinking_level
            .or_else(|| defaults.and_then(|d| d.thinking_level));
        self.provider_name = provider_name;
        self.model_name = model_name;

        // Leaving the outgoing workspace: its empty active session goes now,
        // while `self.store` and `self.handles` still belong to it.
        if canon != self.workspace_root {
            self.discard_if_empty(self.active_id);
        }

        self.park_for_switch(canon);
        self.plugins = Some(match self.parked_plugins.remove(&self.workspace_root) {
            Some(runtime) => {
                // Global configuration may have changed while this workspace was parked.
                runtime.refresh_in_background();
                runtime
            }
            None => WorkspacePlugins::start(&self.workspace_root, &self.paths),
        });
        self.handles = self
            .parked
            .remove(&self.workspace_root.to_string_lossy().into_owned())
            .unwrap_or_default();
        self.store = store;
        self.metas = metas;
        self.active_id = 0;
        crate::prefs::record_recent_workspace(&self.workspace_root, prefs.project_name);

        if let Some((id, history)) = first {
            self.activate_session(id, history);
        }
        spawn_orphan_attachment_prune(
            self.workspace_root.clone(),
            self.store.clone(),
            std::time::Duration::from_secs(24 * 3600),
        );
        Ok(())
    }

    pub fn workspace_name(&self) -> String {
        if !self.workspace_active {
            return String::new();
        }
        project_name(&self.workspace_root, self.store.load_prefs().project_name)
    }

    /// List recent workspaces from the persistent recent_workspaces store.
    pub fn recent_workspaces(&self) -> Vec<crate::prefs::RecentWorkspace> {
        crate::prefs::load_recent_workspaces()
    }

    /// Drop a project from recents and tear down its actors (parked or
    /// active — a running turn is aborted). Session files stay on disk:
    /// reopening the folder restores history. Returns true when the ACTIVE
    /// workspace went away.
    pub fn remove_workspace(&mut self, root: &str) -> bool {
        let canon = std::path::Path::new(root)
            .canonicalize()
            .unwrap_or_else(|_| std::path::PathBuf::from(root));
        // The office pseudo-workspace is built-in — it can't be removed
        // from recents or torn down; its sessions live under its own
        // `office` namespace.
        if crate::office::is_office_root(&canon) {
            return false;
        }
        let key = canon.to_string_lossy().into_owned();
        crate::browser::remove(&canon, None);
        self.parked_plugins.remove(&canon);
        if let Some(handles) = self.parked.remove(&key) {
            self.close_workspace(&canon, handles);
        }
        crate::prefs::remove_recent_workspace(&canon);
        // The workspace's Serena server (if any) goes with it — a closed
        // project should not keep an indexed child process around.
        agent_tools_serena::shutdown(&canon);

        let active_canon = self
            .workspace_root
            .canonicalize()
            .unwrap_or_else(|_| self.workspace_root.clone());
        let was_active = self.workspace_active && active_canon == canon;
        if was_active {
            self.discard_if_empty(self.active_id);
            let handles = std::mem::take(&mut self.handles);
            self.close_workspace(&canon, handles);
            self.metas.clear();
            self.active_id = 0;
            self.workspace_active = false;
            self.plugins = None;
        }
        was_active
    }

    fn close_workspace(&mut self, root: &std::path::Path, handles: HashMap<i64, SessionHandle>) {
        self.closing.retain(|(_, lifecycle)| lifecycle.closing());
        for handle in handles.into_values() {
            let lifecycle = handle.lifecycle.clone();
            drop(handle);
            if lifecycle.closing() {
                self.closing.push((root.to_owned(), lifecycle));
            }
        }
    }

    /// The sidebar's project tree: the active workspace first, then every
    /// recent workspace, each carrying its full persisted conversation list
    /// (newest first).
    ///
    /// The office pseudo-workspace is always present — it's the sidebar's
    ///「办公」section, the entry point into office mode. Its sessions are
    /// listed (and openable) from every mode: reading the list never
    /// requires switching into it first.
    ///
    /// The active workspace is read from the *store* rather than
    /// `self.metas` — metas only refresh on structural ops and go stale the
    /// moment an actor persists a turn — and is overlaid with the live
    /// `running`/`active` flags from the handles. Other workspaces are
    /// store-only snapshots: only one workspace has live actors at a time.
    pub fn projects_overview(&self) -> Vec<ProjectOverview> {
        self.projects_snapshot().build()
    }

    /// The manager-side half of [`Self::projects_overview`]: paths, recency
    /// and the live actor overlay — no session index is read here. A shell
    /// that holds the manager behind a lock takes this under it and calls
    /// [`ProjectsSnapshot::build`] after letting go.
    pub fn projects_snapshot(&self) -> ProjectsSnapshot {
        self.sidebar_seed().snapshot()
    }

    /// No filesystem calls. Tauri resolves this seed and reads session data
    /// outside its manager lock, including on the two-second sidebar poll.
    pub fn sidebar_seed(&self) -> SidebarSeed {
        SidebarSeed {
            workspace_root: self.workspace_root.clone(),
            workspace_active: self.workspace_active,
            store: self.store.clone(),
            active_id: self.active_id,
            live: live_overlay(Some(&self.handles)),
            parked: self
                .parked
                .iter()
                .map(|(root, handles)| (root.clone(), live_overlay(Some(handles))))
                .collect(),
        }
    }

    /// Per-session usage records across every known workspace — the settings
    /// 统计 pane's raw material. Deliberately the RAW rows: bucketing by day
    /// needs the reader's timezone, and the frontend already has it, so
    /// aggregating here would only get the dates wrong.
    ///
    /// One entry per session that ever recorded usage (a session with no tokens
    /// yet contributes nothing but noise). `workspace` is the project's display
    /// name, for the per-project breakdown.
    pub fn usage_stats(&self) -> Vec<serde_json::Value> {
        // Recents give nicer names for the projects the user opened through this
        // install; everything else recovers its root from the stored manifest or
        // the history head (see `SessionStore`).
        let mut names: std::collections::HashMap<String, String> = std::collections::HashMap::new();
        for w in self.recent_workspaces() {
            names.insert(agent_store::workspace_key(&w.path), w.name.clone());
        }

        let mut out = Vec::new();
        for store in SessionStore::all_workspaces() {
            // Skip a store with nothing recorded before doing any IO heavy work
            // on its metadata.
            let sessions = store.list();
            if !sessions.iter().any(|m| m.usage.is_some()) {
                continue;
            }
            let root = store.recorded_root().or_else(|| {
                let r = store.recover_root_from_history();
                // Cache it so the next call skips the history read.
                if let Some(p) = &r {
                    store.record_root(p);
                }
                r
            });
            // A temp root is a test artefact, not a project: the kernel's own
            // tests open a store under `tempfile::tempdir()`, which lands here
            // as `/tmp/.tmpXXXX` and would otherwise dominate the breakdown
            // with dozens of one-session, 28-token entries.
            let tmp = std::env::temp_dir();
            if root.as_ref().is_some_and(|r| r.starts_with(&tmp)) {
                continue;
            }
            let key = store.dir_name().unwrap_or_else(|| "unknown".to_string());
            let name = root
                .as_ref()
                .and_then(|r| names.get(&agent_store::workspace_key(r)).cloned())
                .or_else(|| {
                    root.as_ref()
                        .map(|r| project_name(r, store.load_prefs().project_name))
                })
                .unwrap_or_else(|| format!("项目 {}", &key[..key.len().min(6)]));
            for m in sessions {
                let Some(u) = m.usage else { continue };
                out.push(serde_json::json!({
                    "session": m.id,
                    "title": m.title,
                    "workspace": name,
                    "ts": m.updated_at,
                    "prompt": u.prompt,
                    "completion": u.completion,
                    "cached": u.cached,
                    "cache_write": u.cache_write,
                    "context_window": u.context_window,
                    "model": u.model,
                    "provider": u.provider,
                    // The post-turn distillation pass is a side channel: its
                    // spend never enters `usage`, so a reader must not have to
                    // add it to the session's token count.
                    "distill_calls": m.distill.map(|d| d.calls).unwrap_or(0),
                    "distill_prompt": m.distill.map(|d| d.prompt).unwrap_or(0),
                    "distill_completion": m.distill.map(|d| d.completion).unwrap_or(0),
                }));
            }
        }
        out
    }

    /// Spawn an actor for `id` (resume from store if a snapshot exists).
    ///
    /// The session's own persisted `SessionMeta` settings win over the
    /// manager-level workspace default: a session that picked its own model /
    /// permission mode / agent mode / thinking level keeps it across a respawn,
    /// and is never silently re-seeded with whatever another session last set.
    /// `None` fields (a fresh or pre-settings session) fall back to the
    /// workspace default.
    fn spawn_actor(&mut self, id: i64, history: Option<Vec<agent_llm::types::ChatMessage>>) {
        let meta = self.metas.iter().find(|m| m.id == id).cloned();
        let launch = assembly::Assembly::capture(self).prepare(id, meta, history);
        self.handles.insert(id, launch());
    }

    /// Create a brand-new session (fresh actor, no history) and activate it.
    ///
    /// A new session's settings template is the WORKSPACE default — not the
    /// previous session's per-session choice. `mirror_active_settings` may have
    /// pointed `self.*` at the outgoing session, so we re-resolve the template
    /// from `prefs`+`defaults` here rather than trusting the display mirror.
    pub fn new_session(&mut self) -> std::io::Result<()> {
        if !self.workspace_active {
            return Err(std::io::Error::other("no active workspace"));
        }
        // Already sitting in an empty session — keep it rather than stacking
        // another empty one behind it.
        if self.is_discardable(self.active_id) {
            return Ok(());
        }
        let id = Self::create_session(&self.store)?;
        self.metas = self.store.list();
        self.activate_session(id, None);
        Ok(())
    }

    fn create_session(store: &SessionStore) -> std::io::Result<i64> {
        let id = store.next_id()?;
        // Reserve the id in the index so the sidebar lists it immediately.
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        store.upsert_meta(SessionMeta {
            id,
            title: "新会话".into(),
            preview: String::new(),
            updated_at: now,
            pinned: false,
            usage: None,
            // Fresh session — no per-session choices yet; every field falls
            // back to the workspace default at spawn.
            model: None,
            provider: None,
            permission_mode: None,
            agent_mode: None,
            thinking_level: None,
            queued_prompts: Vec::new(),
            ..Default::default()
        })?;
        if let Err(error) = store.set_last_active(id) {
            let _ = store.remove(id);
            return Err(error);
        }
        Ok(id)
    }

    fn require_session(store: &SessionStore, id: i64) -> std::io::Result<SessionMeta> {
        if id > 0 {
            if let Some(meta) = store.meta_checked(id)? {
                return Ok(meta);
            }
        }
        Err(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "session not found",
        ))
    }

    fn prepare_selection(
        store: &SessionStore,
        id: i64,
        handle: Option<&SessionHandle>,
    ) -> std::io::Result<Option<Vec<agent_llm::types::ChatMessage>>> {
        Self::require_session(store, id)?;
        let live = handle.and_then(|h| h.lifecycle.select().map(|was_parked| (h, was_parked)));
        let history = if live.is_some() {
            None
        } else {
            store.load_history_checked(id)?
        };
        if let Err(error) = store.set_last_active(id) {
            if let Some((h, true)) = live {
                h.lifecycle.park();
            }
            return Err(error);
        }
        Ok(history)
    }

    pub fn stream_status(&self, id: i64) -> Option<serde_json::Value> {
        let h = self.handles.get(&id)?;
        Some(serde_json::json!({
            "instance": h.lifecycle.instance(),
            "sequence": h.lifecycle.sequence.load(std::sync::atomic::Ordering::Acquire),
            "running": h.running || h.lifecycle.settling.load(std::sync::atomic::Ordering::Acquire),
            "conflict": h.lifecycle.conflicted(),
        }))
    }

    /// Reserve an ordering token before the desktop starts any page reads.
    pub fn begin_open(&mut self) -> u64 {
        self.selection_epoch += 1;
        self.selection_epoch
    }

    /// Keep the previous session available for cancel/approval during cold setup.
    pub fn finish_open(
        state: &Mutex<Self>,
        store: &Arc<SessionStore>,
        id: i64,
        selected: i64,
        epoch: u64,
        reload_conflict: bool,
    ) -> Result<(), String> {
        Self::prepare_open(state, store, id, selected, epoch, reload_conflict, || {})
    }

    fn prepare_open(
        state: &Mutex<Self>,
        store: &Arc<SessionStore>,
        id: i64,
        selected: i64,
        epoch: u64,
        reload_conflict: bool,
        before_read: impl FnOnce(),
    ) -> Result<(), String> {
        let lock = || {
            let mgr = state.lock().map_err(|e| e.to_string())?;
            if mgr.selection_epoch != epoch
                || !mgr.workspace_active
                || mgr.active_id != selected
                || !Arc::ptr_eq(&mgr.store, store)
            {
                return Err("工作区或会话已切换，请重新选择会话".to_string());
            }
            Ok(mgr)
        };
        let (mut setup, cold, stamp) = {
            let mgr = lock()?;
            if reload_conflict
                && !mgr
                    .handles
                    .get(&id)
                    .is_some_and(|h| h.lifecycle.conflicted())
            {
                return Err("会话已恢复，请重新选择".into());
            }
            if reload_conflict
                && mgr
                    .handles
                    .get(&id)
                    .and_then(|h| h.code_mode.as_ref())
                    .is_some_and(|h| h.has_unresolved_view())
            {
                return Err("请先处理待发布的工作区变更".into());
            }
            let cold = !mgr
                .handles
                .get(&id)
                .is_some_and(|h| h.lifecycle.live() && !reload_conflict);
            (assembly::Assembly::capture(&mgr), cold, mgr.config_stamp)
        };
        before_read();
        setup.resolve_defaults();
        let meta = Self::require_session(store, id).map_err(|e| e.to_string())?;
        let prepared = if cold {
            let history = store.load_history_checked(id).map_err(|e| e.to_string())?;
            let revision = history
                .as_deref()
                .map_or(0, SessionStore::history_revision_of);
            let launch = setup.prepare(id, Some(meta.clone()), history);
            if store.current_revision(id).map_err(|e| e.to_string())? != revision {
                return Err("加载期间历史已变更，请重新打开".into());
            }
            Some(launch)
        } else {
            None
        };
        let mut mgr = lock()?;
        if mgr.config_stamp != stamp
            || (cold
                && Self::require_session(store, id)
                    .map_err(|e| e.to_string())?
                    .updated_at
                    != meta.updated_at)
        {
            return Err("加载期间配置或会话已变更，请重新打开".into());
        }
        let live = mgr
            .handles
            .get(&id)
            .filter(|h| !reload_conflict && h.lifecycle.live());
        let selected_live = live.and_then(|h| h.lifecycle.select());
        if selected_live.is_none() && prepared.is_none() {
            drop(mgr);
            return Self::finish_open(state, store, id, selected, epoch, reload_conflict);
        }
        if let Err(error) = store.set_last_active(id) {
            if selected_live == Some(true) {
                live.unwrap().lifecycle.park();
            }
            return Err(error.to_string());
        }
        if selected != id {
            mgr.discard_if_empty(selected);
        }
        if selected_live.is_none() {
            mgr.handles.remove(&id);
            mgr.handles.insert(id, prepared.unwrap()());
        }
        if let Some(row) = mgr.metas.iter_mut().find(|m| m.id == id) {
            *row = meta;
        } else {
            mgr.metas.push(meta);
        }
        mgr.provider_name = setup.provider_name;
        mgr.model_name = setup.model_name;
        mgr.permission_mode = setup.permission_mode;
        mgr.agent_mode = setup.agent_mode;
        mgr.active_thinking_level = setup.active_thinking_level;
        mgr.select_handle(id);
        mgr.active_id = id;
        mgr.mirror_active_settings();
        Ok(())
    }

    /// Switch to an existing session — spawns its actor (resumed from the
    /// store) if not already live; the outgoing actor keeps running.
    ///
    /// Activating a session also re-points the manager's *displayed* settings
    /// at that session's own values: `model_info`'s fallback reports
    /// `self.provider_name`/`model_name`/mode/level, so leaving them on the
    /// previous session's choice is exactly the "wrong model in window B" bug.
    /// The session's authoritative values come from its `SessionMeta` (and the
    /// live handle slots); the manager fields are just the active mirror.
    pub fn open_session(&mut self, id: i64) -> std::io::Result<()> {
        if !self.workspace_active {
            return Err(std::io::Error::other("no active workspace"));
        }
        let history = Self::prepare_selection(
            &self.store,
            id,
            self.handles.get(&id).filter(|h| !h.lifecycle.conflicted()),
        )?;
        if self
            .handles
            .get(&id)
            .is_some_and(|h| h.lifecycle.conflicted())
        {
            self.handles.remove(&id);
        }
        if id != self.active_id {
            self.discard_if_empty(self.active_id);
        }
        // `self.metas` only refreshes on structural ops — a live session's
        // `persist_settings`/`persist_turn` lands on disk without touching
        // the cache, so spawning/mirroring off the stale copy restores the
        // session's PRE-swap model. Read fresh.
        self.metas = self.store.list();
        self.activate_session(id, history);
        Ok(())
    }

    fn select_handle(&mut self, id: i64) {
        self.selection_epoch += 1;
        if self.active_id != id {
            crate::browser::deactivate(&self.workspace_root, self.active_id);
            if let Some(h) = self.active() {
                h.lifecycle.park();
            }
        }
        self.handles.retain(|_, h| h.lifecycle.live());
        for handles in self.parked.values_mut() {
            handles.retain(|_, h| h.lifecycle.live());
        }
    }

    fn activate_session(&mut self, id: i64, history: Option<Vec<agent_llm::types::ChatMessage>>) {
        self.select_handle(id);
        // The manager's model / provider / mode / level fields are the
        // PREVIOUS session's mirror. Falling back to them for a session that
        // never pinned a field is how one session's change leaked into
        // another ("switched the model here and the other session changed
        // too"): `spawn_actor` and `mirror_active_settings` both use `self.*`
        // as the "workspace default". Re-resolve that default first; the
        // session's own pins and live slots override it below.
        self.restore_workspace_default_settings();
        if !self.handles.contains_key(&id) {
            self.spawn_actor(id, history);
        }
        self.active_id = id;
        self.mirror_active_settings();
    }

    /// Copy the ACTIVE session's settings into the manager's display fields so
    /// `model_info` and the status bar describe the session now in front — not
    /// the last one that happened to write them. Live handle slots (permission
    /// gate, agent mode, thinking level) are read directly; model/provider come
    /// from the session's `SessionMeta`. Fields the session never set keep the
    /// workspace default.
    fn mirror_active_settings(&mut self) {
        let id = self.active_id;
        if let Some(meta) = self.metas.iter().find(|m| m.id == id).cloned() {
            if let Some(p) = meta.provider.filter(|s| !s.is_empty()) {
                self.provider_name = p;
            }
            if let Some(m) = meta.model.filter(|s| !s.is_empty()) {
                self.model_name = m;
            }
            if let Some(v) = meta.permission_mode.filter(|s| !s.is_empty()) {
                self.permission_mode = v;
            }
            if let Some(v) = meta.agent_mode.filter(|s| !s.is_empty()) {
                self.agent_mode = v;
            }
            if meta.thinking_level.is_some() {
                self.active_thinking_level = meta.thinking_level;
            }
        }
        // Live handle slots override the persisted meta — a mid-session
        // `SetAgentMode`/`SetPermissionMode`/`SetThinkingLevel` writes the slot
        // before the meta round-trip, so the live value is fresher.
        if let Some(h) = self.handles.get(&id) {
            if let Ok(g) = h.permissions.read() {
                self.permission_mode = g.mode().as_str().to_string();
            }
            if let Ok(m) = h.agent_mode.read() {
                self.agent_mode = m.clone();
            }
            if let Ok(l) = h.thinking_level.read() {
                self.active_thinking_level = l.clone();
            }
            if let Ok(pm) = h.model.read() {
                let (p, m) = pm.clone();
                if !p.is_empty() {
                    self.provider_name = p;
                }
                if !m.is_empty() {
                    self.model_name = m;
                }
            }
        }
    }

    /// Re-resolve the WORKSPACE default settings (workspace prefs → global
    /// defaults → built-ins) into `self.*`. Called before spawning a NEW
    /// session: a fresh session's template is the workspace default, and
    /// `self.*` may currently be mirroring another session's per-session
    /// choice. Same precedence as `spawn_at`/`switch_workspace`.
    fn restore_workspace_default_settings(&mut self) {
        let mut setup = assembly::Assembly::capture(self);
        setup.resolve_defaults();
        self.provider_name = setup.provider_name;
        self.model_name = setup.model_name;
        self.permission_mode = setup.permission_mode;
        self.agent_mode = setup.agent_mode;
        self.active_thinking_level = setup.active_thinking_level;
        self.memory_enabled = setup.memory_enabled;
        self.memory_distill = setup.memory_distill;
        self.compact_at = setup.compact_at;
        self.approval_timeout_secs = setup.approval_timeout_secs;
        self.question_timeout_secs = setup.question_timeout_secs;
    }

    /// Delete a session — abort its turn, drop the actor handle (closing
    /// the command channel ends its loop), and remove the store data.
    /// If it was active, switch to the most recent remaining session —
    /// when none are left the workspace stays empty (`active_id = 0`)
    /// until the user creates one.
    /// Move `active_id` off `id` to the first openable non-archived session
    /// (or `0` when none can be opened).
    pub fn switch_away_if_active(&mut self, id: i64) -> Vec<String> {
        let mut warnings = Vec::new();
        if self.active_id != id {
            return warnings;
        }
        self.active_id = 0;
        let candidates: Vec<i64> = self
            .metas
            .iter()
            .filter(|m| m.id != id && !m.archived)
            .map(|m| m.id)
            .collect();
        for next in candidates {
            match self.open_session(next) {
                Ok(()) => break,
                Err(error) => {
                    warnings.push(format!("打开下一会话失败: {error}"));
                }
            }
        }
        warnings
    }

    pub fn delete_session(&mut self, id: i64) -> std::io::Result<Vec<String>> {
        if !self.workspace_active {
            return Err(std::io::Error::other("no active workspace"));
        }
        Self::require_session(&self.store, id)?;
        let mut warnings = self.remove_session(id)?;
        warnings.extend(self.switch_away_if_active(id));
        Ok(warnings)
    }

    /// Errors precede the tombstone. After commit the actor must stop even
    /// when cleanup fails; callers receive those failures as warnings.
    fn remove_session(&mut self, id: i64) -> std::io::Result<Vec<String>> {
        if self
            .handles
            .get(&id)
            .and_then(|h| h.code_mode.as_ref())
            .is_some_and(|h| h.has_unresolved_view())
        {
            return Err(std::io::Error::other(
                "Resolve or explicitly discard the Code Mode private view before deleting this session",
            ));
        }
        let mut warnings = Vec::new();
        if let Err(error) = self.store.remove(id) {
            // A cleanup operation can fail after the tombstone was committed.
            // In that case the actor must still be stopped and the active
            // session moved away; a failed tombstone read stays fail-closed.
            if !self.store.is_deleted_checked(id)? {
                return Err(error);
            }
            warnings.push(format!("会话已删除，清理失败: {error}"));
        }
        crate::browser::remove(&self.workspace_root, Some(id));
        self.handles.remove(&id);
        self.metas = self.store.list();
        // Reclaim orphaned `.husk/attachments/` files off-lock so full-history
        // scans never stall the global manager mutex (keeping recent files
        // within the grace window so unsent drafts are never disturbed).
        spawn_orphan_attachment_prune(
            self.workspace_root.clone(),
            self.store.clone(),
            std::time::Duration::from_secs(3600),
        );
        Ok(warnings)
    }

    /// Fork the local side of a conflict, otherwise copy persisted history.
    pub fn fork_session(&mut self, id: i64) -> std::io::Result<i64> {
        if !self.workspace_active {
            return Err(std::io::Error::other("no active workspace"));
        }
        let src = Self::require_session(&self.store, id)?;
        let hist = match self
            .handles
            .get(&id)
            .and_then(|h| h.lifecycle.local_history())
        {
            Some(local) => local,
            None => self
                .store
                .load_history_checked(id)?
                .ok_or_else(|| std::io::Error::other("session has no history to fork yet"))?,
        };
        let new_id = self.store.next_id()?;
        let write_fork = || -> std::io::Result<()> {
            for (row, record) in self.store.display_records(id, &hist) {
                if let Some(replay) = record? {
                    self.store.save_script_replay(new_id, row, &replay)?;
                }
            }
            let fast_mode = crate::session::read_fast_mode(&self.store, id);
            crate::session::write_fast_mode(&self.store, new_id, fast_mode)?;
            crate::orch::write(&self.store, new_id, crate::orch::read(&self.store, id))?;
            let (runs, tasks) = crate::session::history_counts(&hist);
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            self.store.commit_turn(
                &hist,
                SessionMeta {
                    id: new_id,
                    title: format!("{} · 副本", src.title),
                    preview: src.preview,
                    updated_at: now,
                    // Pins, archive and the custom-title flag stay with the source —
                    // a fork is a new conversation, not a duplicate of its placement.
                    // The fork inherits the source's meter — its first prompt
                    // re-samples the same history, so the number is a fair stand-in
                    // until that turn's real `Usage` lands.
                    usage: src.usage,
                    model: src.model,
                    provider: src.provider,
                    // The fork inherits the source's composer settings too — a copy
                    // should run under the same model/mode/level its source was using.
                    permission_mode: src.permission_mode,
                    agent_mode: src.agent_mode,
                    thinking_level: src.thinking_level,
                    // The fork copies history, not pending intent — parked prompts
                    // stay with the source session. Run/task counts describe that
                    // copied history.
                    queued_prompts: Vec::new(),
                    runs: Some(runs),
                    tasks: Some(tasks),
                    ..Default::default()
                },
            )?;
            self.open_session(new_id)?;
            Ok(())
        };
        if let Err(error) = write_fork() {
            let _ = self.remove_session(new_id);
            return Err(error);
        }
        Ok(new_id)
    }

    /// Whether `id` is an empty session nobody has used yet: listed, not
    /// pinned, no parked prompts, no persisted history, and no work in flight.
    /// Any doubt — a store error, a live turn, a prompt still on its way to
    /// the actor — keeps it.
    fn is_discardable(&self, id: i64) -> bool {
        if id == 0 {
            return false;
        }
        let Some(meta) = self.store.meta(id) else {
            return false;
        };
        if meta.pinned
            || meta.pinned_global
            || meta.renamed
            || meta.archived
            || meta.queue_claim.is_some()
            || !meta.queued_prompts.is_empty()
        {
            return false;
        }
        if self.store.has_history(id).ok() != Some(false) {
            return false;
        }
        // An explicit composer preference is durable even before the first
        // prompt; switching away must not silently delete that choice.
        if crate::session::read_fast_mode(&self.store, id) != FastTier::Off
            || crate::orch::read(&self.store, id) != crate::orch::Mode::Off
        {
            return false;
        }
        match self.handles.get(&id) {
            Some(h) => {
                !h.running
                    && h.approvals.pending().is_none()
                    && h.ask.pending_question().is_none()
                    && h.queue.lock().is_ok_and(|q| q.is_empty())
                    && h.lifecycle.idle(|| {
                        h.cmd_tx.capacity() == h.cmd_tx.max_capacity()
                            && h.steer_tx.capacity() == h.steer_tx.max_capacity()
                            && h.notices.capacity() == h.notices.max_capacity()
                    })
            }
            None => true,
        }
    }

    /// Drop an empty session being left behind, the same way `delete_session`
    /// does, but leave `active_id` to the caller.
    fn discard_if_empty(&mut self, id: i64) {
        if !self.is_discardable(id) {
            return;
        }
        match self.remove_session(id) {
            Err(error) => tracing::warn!(%error, session=id, "empty session retained"),
            Ok(warnings) => {
                for warning in warnings {
                    tracing::warn!(%warning, session=id, "empty session cleanup failed");
                }
            }
        }
    }

    pub fn reload_plugins(&self) -> Vec<serde_json::Value> {
        self.plugins
            .as_ref()
            .map(Self::reload_plugins_detached)
            .unwrap_or_default()
    }

    /// Take this snapshot under the manager lock and reload after releasing it.
    pub fn plugin_reload_parts(&self) -> Option<Arc<WorkspacePlugins>> {
        self.plugins.clone()
    }

    pub fn reload_plugins_detached(parts: &Arc<WorkspacePlugins>) -> Vec<serde_json::Value> {
        parts.refresh(None)
    }

    pub fn trust_plugin_detached(
        parts: &WorkspacePlugins,
        id: &str,
        source: &str,
    ) -> Result<Vec<serde_json::Value>, String> {
        let manifest = parts.selected(id, source)?;
        if !manifest
            .dir
            .starts_with(parts.paths.workspace_dir(&parts.root))
        {
            return Err("仅工作区插件需要授权".into());
        }
        let guard = PLUGIN_SETTINGS.lock().unwrap_or_else(|e| e.into_inner());
        let path = agent_plugin::trust_store_path(&parts.paths);
        let mut store = agent_plugin::TrustStore::load(&path);
        store.trust_content(id, &parts.root, &manifest);
        store.save(&path);
        drop(guard);
        Ok(parts.refresh(None))
    }

    pub fn set_plugin_enabled_detached(
        parts: &WorkspacePlugins,
        id: &str,
        source: &str,
        enabled: bool,
    ) -> Result<Vec<serde_json::Value>, String> {
        let manifest = parts.selected(id, source)?;
        let guard = PLUGIN_SETTINGS.lock().unwrap_or_else(|e| e.into_inner());
        let path = agent_plugin::disabled_store_path(&parts.paths);
        let mut store = agent_plugin::DisabledStore::load(&path);
        store.set_at(id, &manifest.dir, !enabled);
        store.save(&path);
        drop(guard);
        Ok(parts.refresh(None))
    }

    /// The `/` picker's plugin half — enabled plugins' declared slash
    /// commands, flattened for the composer (discovery order, manifest
    /// data — not the live connection, same contract as `status()`).
    pub fn plugin_commands(&self) -> Vec<serde_json::Value> {
        self.plugins
            .as_ref()
            .and_then(|p| p.snapshot())
            .map(|m| {
                m.commands()
                    .into_iter()
                    .map(|c| {
                        serde_json::json!({
                            "name": c.name,
                            "qualified": c.qualified(),
                            "pluginId": c.plugin_id,
                            "description": c.description,
                            "action": c.action,
                        })
                    })
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default()
    }

    pub fn trust_plugin(&self, id: &str, source: &str) -> Result<Vec<serde_json::Value>, String> {
        Self::trust_plugin_detached(self.plugins.as_deref().ok_or("请先打开工作区")?, id, source)
    }

    pub fn set_plugin_enabled(
        &self,
        id: &str,
        source: &str,
        enabled: bool,
    ) -> Result<Vec<serde_json::Value>, String> {
        Self::set_plugin_enabled_detached(
            self.plugins.as_deref().ok_or("请先打开工作区")?,
            id,
            source,
            enabled,
        )
    }

    pub fn remove_plugin(
        workspace_root: &std::path::Path,
        id: &str,
        source: &str,
        paths: &AppPaths,
    ) -> Result<(), String> {
        let (path, _) = crate::plugins::selected_manifest(workspace_root, paths, id, source)?;
        let dir = path.parent().ok_or("插件目录异常")?;
        std::fs::remove_dir_all(dir).map_err(|e| e.to_string())
    }

    /// Discovered MCP/plugin manifests for the settings UI — reads
    /// `manifest.json` files under `~/.config/husk/{plugins,mcp}/` and
    /// `<repo>/.husk/{plugins,mcp}/`. Listing only: this never spawns a server.
    pub fn plugin_overview(&self) -> Vec<serde_json::Value> {
        Self::plugin_overview_detached(&self.workspace_root, &self.paths, self.plugins.as_deref())
    }

    pub fn plugin_overview_detached(
        root: &std::path::Path,
        paths: &AppPaths,
        plugins: Option<&WorkspacePlugins>,
    ) -> Vec<serde_json::Value> {
        let mgr = plugins.and_then(WorkspacePlugins::snapshot);
        let live = mgr.as_ref().map(|m| m.status()).unwrap_or_default();
        let disabled = agent_plugin::DisabledStore::load(&agent_plugin::disabled_store_path(paths));
        let mut out = Vec::new();
        for mpath in agent_plugin::discover(root, paths) {
            let Ok(text) = std::fs::read_to_string(&mpath) else {
                continue;
            };
            let Ok(mut m) = serde_json::from_str::<agent_plugin::PluginManifest>(&text) else {
                continue;
            };
            // `dir` is serde-skipped — refill it the way `load_all` does, or
            // `repoLocal`/`dir` below are computed off an empty path.
            m.dir = mpath.parent().map(|p| p.to_path_buf()).unwrap_or_default();
            let id = m.id.clone();
            let st = live
                .iter()
                .find(|row| row["id"] == id && row["dir"].as_str() == m.dir.to_str());
            let field = |k: &str| st.map(|v| v[k].clone()).unwrap_or(serde_json::Value::Null);
            let trusted = mgr
                .as_ref()
                .is_some_and(|manager| manager.trust.is_trusted_content(&id, root, &m));
            let enabled = !disabled.disabled_at(&id, &m.dir);
            let repo_local = m.dir.starts_with(paths.workspace_dir(root));
            // Declared slash commands — name + action, so a tool/wasm plugin
            // card can show what it contributes instead of only its hooks.
            let commands: Vec<serde_json::Value> = m
                .capabilities
                .commands
                .iter()
                .map(|c| {
                    serde_json::json!({
                        "name": c.name,
                        "qualified": format!("{id}:{}", c.name),
                        "description": c.description,
                        "action": c.action,
                    })
                })
                .collect();
            // A plugin that never loaded has no live status — and a
            // TRUST-REFUSED one lands in `errors`, where `status()` emits
            // `hooks: []`. Treat both as "fall back to the manifest" so the
            // card still shows the hooks that WOULD run.
            let hooks = match field("hooks") {
                live if live.as_array().map(|a| !a.is_empty()).unwrap_or(false) => live,
                _ => serde_json::json!(m
                    .capabilities
                    .hooks
                    .iter()
                    .map(|h| serde_json::json!({
                        "event": h.event,
                        "command": h
                            .run
                            .as_ref()
                            .map(|r| {
                                std::iter::once(r.command.clone())
                                    .chain(r.args.iter().cloned())
                                    .collect::<Vec<_>>()
                                    .join(" ")
                            })
                            .unwrap_or_default(),
                    }))
                    .collect::<Vec<_>>()),
            };
            let tools = match field("tools") {
                live if field("connected") == true => live,
                _ => serde_json::json!(m
                    .capabilities
                    .tools
                    .iter()
                    .map(|t| serde_json::json!(t.name))
                    .collect::<Vec<_>>()),
            };
            out.push(serde_json::json!({
                "id": id,
                "name": m.name,
                "version": m.version,
                // `null` for a pure plugin — `kind` only exists when there is
                // an `entry` for it to describe.
                "kind": m.kind.map(|k| match k {
                    agent_plugin::PluginKind::Mcp => "mcp",
                    agent_plugin::PluginKind::Wasm => "wasm",
                }),
                "entry": m.entry,
                // Live tool names when connected; manifest `capabilities.tools`
                // names otherwise (an unloaded wasm/declarative plugin still
                // shows what it exports).
                "tools": tools,
                "commands": m.capabilities.commands.len(),
                // Full declared command list — `commands` stays a count for
                // existing readers; the card renders names from this.
                "commandList": commands,
                "sandboxed": m.sandboxed,
                "dir": m.dir.to_string_lossy(),
                "connected": field("connected"),
                "serverVersion": field("serverVersion"),
                "error": field("error"),
                // Lifecycle hooks the plugin declares — live list when it
                // connected, the manifest's own declaration otherwise.
                "hooks": hooks,
                "trusted": trusted,
                "repoLocal": repo_local,
                // Persisted toggle intent — NOT the live `enabled` (which is
                // also false for load failures and trust refusals).
                "enabled": enabled,
            }));
        }
        out
    }

    /// The two user-instruction files the settings "指令" pane edits — the
    /// host's user-wide `AGENTS.md` and `<workspace>/AGENTS.md` (project).
    /// Both append to every new session's system prompt.
    pub fn instructions(&self) -> serde_json::Value {
        let global = Some(self.paths.config_file("AGENTS.md"));
        let ws = self.workspace_root.join("AGENTS.md");
        let read = |p: &Option<std::path::PathBuf>| {
            p.as_ref()
                .and_then(|p| std::fs::read_to_string(p).ok())
                .unwrap_or_default()
        };
        serde_json::json!({
            "global": {
                "path": global.as_ref().map(|p| p.to_string_lossy().to_string()),
                "content": read(&global),
            },
            "workspace": {
                "path": ws.to_string_lossy().to_string(),
                "content": std::fs::read_to_string(&ws).unwrap_or_default(),
            },
        })
    }

    /// Write one instructions file (`global` | `workspace`) — creates the
    /// config dir on first save.
    pub fn set_instructions(&self, scope: &str, content: &str) -> Result<(), String> {
        let path = match scope {
            "global" => self.paths.config_file("AGENTS.md"),
            "workspace" => self.workspace_root.join("AGENTS.md"),
            _ => return Err(format!("unknown instructions scope `{scope}`")),
        };
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        std::fs::write(&path, content).map_err(|e| e.to_string())
    }

    /// Delivery counters for every live session (active workspace + parked
    /// workspaces) — the shell's status bar surfaces `dropped`/`coalesced`
    /// so a lagging consumer stops being invisible.
    pub fn ui_stats(&self) -> UiStatsSnapshot {
        self.parked
            .values()
            .flat_map(|sessions| sessions.values())
            .map(|h| h.ui.stats())
            .chain(self.handles.values().map(|h| h.ui.stats()))
            .fold(UiStatsSnapshot::default(), |mut acc, s| {
                acc.add(&s);
                acc
            })
    }

    /// The active session's handles (for UI commands).
    pub fn active(&self) -> Option<&SessionHandle> {
        self.handles.get(&self.active_id)
    }

    /// Live permission mode of the active session, falling back to the
    /// manager's workspace default when no session handle is live yet.
    pub fn active_permission_mode(&self) -> String {
        self.active()
            .and_then(|h| {
                h.permissions
                    .read()
                    .ok()
                    .map(|g| g.mode().as_str().to_string())
            })
            .unwrap_or_else(|| self.permission_mode.clone())
    }

    /// Steer a child using the active actor's live owner handle.
    pub fn steer_active_child(&self, child_id: u64, text: String) -> Result<(), String> {
        let handle = self.active().ok_or("no active session")?;
        agent_kernel::tools::delegate::steer_child(handle.child_owner, child_id, text)
    }

    /// The running subagents of one session, with the label, task and question
    /// a redrawn card needs. A webview that reloads mid-turn loses every event
    /// that drew the cards, and history keeps no row for a child still running,
    /// so the kernel's live registry is the only description left.
    ///
    /// Empty for a session with no live actor: a child cannot outlive the
    /// process, and a parked workspace's session of the same number must not be
    /// read through the active workspace's manager.
    pub fn active_children(
        &self,
        root: &str,
        id: i64,
    ) -> Vec<agent_kernel::tools::delegate::ActiveChild> {
        let Some(handle) = self.handle_at(root, id) else {
            return Vec::new();
        };
        agent_kernel::tools::delegate::active_child_infos(handle.child_owner)
    }

    /// Load a session's persisted history (for rebuilding a closed view).
    pub fn store_history(&self, id: i64) -> Option<Vec<agent_llm::types::ChatMessage>> {
        self.store.load_history(id)
    }

    /// The active workspace's session store, for reads that should not hold
    /// the manager's lock — [`SessionStore::tool_results`] walks a whole
    /// journal's index. `None` with no workspace open.
    pub fn active_store(&self) -> Option<Arc<SessionStore>> {
        self.workspace_active.then(|| self.store.clone())
    }

    /// Paged history — `(slice, total_len, turn_total, turn_offset)`.
    /// `before` is an exclusive end index into chat rows, excluding summaries;
    /// `None` takes the tail page. `turn_offset` is the ordinal (among
    /// non-hidden user messages) of the first turn that lands *inside*
    /// this slice, so the rail can name the unloaded turns below it
    /// exactly instead of estimating from an average turn length.
    /// The webview mounts history in pages instead of all at once: a
    /// 65k-node session made every frame pathological on WebKitGTK, so
    /// `open` returns only the newest page and scroll-up fetches older
    /// slices via `history_page`.
    pub fn store_history_page(
        &self,
        id: i64,
        before: Option<usize>,
        count: usize,
    ) -> std::io::Result<(Vec<agent_llm::types::ChatMessage>, usize, usize, usize)> {
        if !self.workspace_active {
            return Ok((Vec::new(), 0, 0, 0));
        }
        self.store.load_history_page(id, before, count)
    }

    /// Only the chat UI receives execution artifacts. Raw history, model
    /// requests, replay anchors and message counts stay unchanged.
    pub fn display_history_page(
        store: &SessionStore,
        id: i64,
        before: Option<usize>,
        count: usize,
    ) -> std::io::Result<(Vec<serde_json::Value>, usize, usize, usize)> {
        Self::display_snapshot(store, id, before, count)
            .map(|(rows, total, turns, offset, _)| (rows, total, turns, offset))
    }

    pub fn display_snapshot(
        store: &SessionStore,
        id: i64,
        before: Option<usize>,
        count: usize,
    ) -> std::io::Result<(Vec<serde_json::Value>, usize, usize, usize, String)> {
        let snapshot = store.display_snapshot(id, before, count)?;
        let rows = snapshot.history;
        let mut page = Vec::with_capacity(rows.len());
        for (row, record) in store.display_records(id, &rows) {
            let mut value = serde_json::to_value(row)?;
            match record {
                Ok(Some(replay)) => value["script_replay"] = serde_json::to_value(replay)?,
                Ok(None) => {}
                Err(error) => tracing::warn!(%error, id, "could not read tool display record"),
            }
            page.push(value);
        }
        Ok((
            page,
            snapshot.total,
            snapshot.turns,
            snapshot.turn_offset,
            snapshot.revision,
        ))
    }

    /// A session's persisted meta — usage meter, run/task counts and parked
    /// prompts seed a rebuilt view (before any new event). Reads the store
    /// fresh: `self.metas` only refreshes on structural ops and goes stale
    /// the moment an actor persists a turn. One per-id read, not a scan.
    pub fn store_meta(&self, id: i64) -> Option<SessionMeta> {
        if !self.workspace_active {
            return None;
        }
        self.store.meta(id)
    }

    /// Commit a queue command without waiting for the running turn.
    fn submit_queue(&self, cmd: crate::command::UiCommand) -> Result<(), String> {
        use crate::command::UiCommand;
        use crate::session::{commit_queue, QueueChange};
        let handle = self
            .active()
            .filter(|h| self.workspace_active && h.id > 0 && h.id == self.active_id)
            .ok_or("no active session")?;
        let (change, wake) = match cmd {
            UiCommand::Enqueue { text } => (
                QueueChange::Append(text),
                Some(handle.cmd_tx.try_reserve().map_err(|e| e.to_string())?),
            ),
            UiCommand::SetQueued { expected, items } => (
                QueueChange::Replace {
                    expected,
                    items,
                    revision: None,
                },
                None,
            ),
            UiCommand::SetQueuedAt {
                expected,
                items,
                revision,
            } => (
                QueueChange::Replace {
                    expected,
                    items,
                    revision: Some(revision),
                },
                None,
            ),
            _ => return Err("expected a queue command".into()),
        };
        commit_queue(
            &handle.queue,
            Some(&self.store),
            handle.id,
            &handle.ui,
            change,
        )?;
        if let Some(permit) = wake {
            permit.send(UiCommand::DrainQueue);
        }
        Ok(())
    }

    /// Sidebar rows — persisted metas overlaid with live running/preview.
    /// Tuple: (id, title, preview, active, running, pinned).
    pub fn sidebar_rows(&self) -> Vec<(i64, String, String, bool, bool, bool)> {
        if !self.workspace_active {
            return Vec::new();
        }
        self.metas
            .iter()
            .map(|m| {
                let live = self.handles.get(&m.id);
                let preview = live
                    .map(|h| h.preview.clone())
                    .unwrap_or_else(|| m.preview.clone());
                let running = live.map(|h| h.running).unwrap_or(false);
                (
                    m.id,
                    m.title.clone(),
                    preview,
                    m.id == self.active_id,
                    running,
                    m.pinned,
                )
            })
            .collect()
    }

    /// Pin/unpin a session within its workspace. `root` names the workspace
    /// (`None` = the active one) — see [`Self::edit_session_at`].
    pub fn pin_session(
        &mut self,
        root: Option<&str>,
        id: i64,
        pinned: bool,
    ) -> std::io::Result<bool> {
        self.edit_session_at(root, |s| s.set_pinned(id, pinned))
    }

    /// Global pin/unpin — the cross-project 会话 list's top tier.
    /// Office sessions are excluded from cross-project recents, so setting
    /// `pinned_global = true` on the office workspace is a no-op.
    pub fn pin_session_global(
        &mut self,
        root: Option<&str>,
        id: i64,
        pinned: bool,
    ) -> std::io::Result<bool> {
        let target_is_office = match root.filter(|r| !r.is_empty()) {
            Some(r) => crate::office::is_office_root(std::path::Path::new(r)),
            None => self.workspace_active && crate::office::is_office_root(&self.workspace_root),
        };
        let effective = pinned && !target_is_office;
        self.edit_session_at(root, |s| s.set_pinned_global(id, effective))
    }

    /// Archive/restore. Archiving drops both pins (see `set_archived`).
    pub fn archive_session(
        &mut self,
        root: Option<&str>,
        id: i64,
        archived: bool,
    ) -> std::io::Result<bool> {
        self.edit_session_at(root, |s| s.set_archived(id, archived))
    }

    /// A blank title lets subsequent turns update the name automatically.
    pub fn rename_session(
        &mut self,
        root: Option<&str>,
        id: i64,
        title: &str,
    ) -> std::io::Result<bool> {
        self.edit_session_at(root, |s| s.rename(id, title))
    }

    /// One meta edit on the store of `root`'s workspace.
    ///
    /// These edits only touch a session's index row, so unlike fork/delete
    /// (which own live actors) they work on any known workspace: the sidebar
    /// lists every project's sessions and each row gets the same menu. A
    /// parked actor of that workspace committing a turn later keeps the edit
    /// (`commit_turn` preserves user-owned fields).
    fn edit_session_at(
        &mut self,
        root: Option<&str>,
        f: impl FnOnce(&SessionStore) -> std::io::Result<bool>,
    ) -> std::io::Result<bool> {
        match self.session_target(root) {
            SessionTarget::Active => {
                let ok = f(&self.store)?;
                if ok {
                    self.metas = self.store.list();
                }
                Ok(ok)
            }
            SessionTarget::Other(store) => f(&store),
            SessionTarget::Missing => Ok(false),
        }
    }

    /// Which store a sidebar op on `root` addresses.
    fn session_target(&self, root: Option<&str>) -> SessionTarget {
        let canon = |p: &std::path::Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
        let active = self.workspace_active.then(|| canon(&self.workspace_root));
        match root.filter(|r| !r.is_empty()) {
            None => match active {
                Some(_) => SessionTarget::Active,
                None => SessionTarget::Missing,
            },
            Some(r) => {
                let target = canon(std::path::Path::new(r));
                if active.as_ref() == Some(&target) {
                    SessionTarget::Active
                } else {
                    SessionStore::open_existing(&target)
                        .map(SessionTarget::Other)
                        .unwrap_or(SessionTarget::Missing)
                }
            }
        }
    }

    /// Synchronize cached `self.metas` after a lock-free meta edit on the active store.
    pub fn refresh_active_metas(&mut self, store: &Arc<SessionStore>) {
        if self.workspace_active && Arc::ptr_eq(&self.store, store) {
            self.metas = self.store.list();
        }
    }

    pub fn session_store(&self, root: &str) -> Option<Arc<SessionStore>> {
        match self.session_target(Some(root)) {
            SessionTarget::Active => Some(self.store.clone()),
            SessionTarget::Other(store) => Some(Arc::new(store)),
            SessionTarget::Missing => None,
        }
    }

    pub fn export_session_markdown(
        store: &SessionStore,
        id: i64,
    ) -> std::io::Result<Option<(String, String)>> {
        let Some(history) = store.load_history_checked(id)? else {
            return Ok(None);
        };
        let title = store
            .meta_checked(id)?
            .map(|m| m.title)
            .filter(|t| !t.trim().is_empty())
            .unwrap_or_else(|| format!("会话 {id}"));
        Ok(Some((
            title.clone(),
            session_markdown(&title, id, &history),
        )))
    }

    /// mtime of the config file — the gate for a disk reload.
    fn config_stamp_of(
        path: Option<&std::path::Path>,
        config_dir: &std::path::Path,
    ) -> Option<std::time::SystemTime> {
        path.map(|p| p.to_path_buf())
            .or_else(|| Some(AppConfig::default_path(config_dir)))
            .and_then(|p| std::fs::metadata(p).ok())
            .and_then(|m| m.modified().ok())
    }

    fn config_stamp_now(config_dir: &std::path::Path) -> Option<std::time::SystemTime> {
        Self::config_stamp_of(None, config_dir)
    }

    /// Re-read `config.toml` when it changed on disk and hot-apply it to every
    /// live actor. Returns true when a reload happened.
    ///
    /// An actor keeps the provider instance and model parameters it was spawned
    /// with, so an edit made in the settings used to surface only on restart.
    pub fn reload_model_config(&mut self) -> bool {
        self.reload_model_config_from(None)
    }

    /// `path` overrides the config file — tests drive the whole load path
    /// against a temp file instead of the user's config.
    pub fn reload_model_config_from(&mut self, path: Option<&std::path::Path>) -> bool {
        let stamp = Self::config_stamp_of(path, &self.paths.config_dir);
        if stamp.is_none() || stamp == self.config_stamp {
            return false;
        }
        let Ok(cfg) = AppConfig::load(&self.paths.config_dir, path) else {
            return false;
        };
        self.config_stamp = stamp;
        let (notified, live) = self.apply_loaded_config(cfg);
        // A full command queue drops the reload; forget the stamp so the next
        // check retries instead of leaving that actor on the old parameters.
        if notified < live {
            self.config_stamp = None;
        }
        true
    }

    /// Rules for a freshly loaded config, split from the disk I/O so they are
    /// testable without touching the user's config: refresh the cached copy,
    /// re-resolve the active model when the edit removed it, and hand the pair
    /// to every live actor. Returns `(notified, live)`.
    pub fn apply_loaded_config(&mut self, cfg: AppConfig) -> (usize, usize) {
        self.provider_cfg = cfg;
        let normalize = |handle: &SessionHandle, store: Option<&SessionStore>| {
            let (provider, model) = handle.model.read().unwrap().clone();
            let mut tier = handle.fast_mode.write().unwrap();
            let effective =
                crate::session::effective_fast_mode(&self.provider_cfg, &provider, &model, *tier);
            if *tier != effective {
                *tier = effective;
                if let Some(store) = store {
                    let _ = crate::session::write_fast_mode(store, handle.id, effective);
                }
            }
        };
        for handle in self.handles.values().filter(|h| h.lifecycle.live()) {
            normalize(handle, Some(&self.store));
        }
        for (root, handles) in &self.parked {
            let store = SessionStore::open_existing(std::path::Path::new(root));
            for handle in handles.values().filter(|h| h.lifecycle.live()) {
                normalize(handle, store.as_ref());
            }
        }
        if !self.active_model_is_configured() {
            let (_, model, provider) = resolve_provider(&self.provider_cfg);
            self.provider_name = provider;
            self.model_name = model;
        }
        self.notify_live_actors()
    }

    /// Whether the active model is still in the loaded config. A model deleted
    /// in the settings would otherwise leave every turn pointed at a dead id.
    fn active_model_is_configured(&self) -> bool {
        let Some(pcfg) = self.provider_cfg.providers.get(&self.provider_name) else {
            return false;
        };
        pcfg.find_model(&self.model_name).is_some()
            // A provider that lists no models accepts any id.
            || (pcfg.models.is_empty() && pcfg.default_model.is_none())
            || pcfg.default_model.as_deref() == Some(self.model_name.as_str())
    }

    /// Push a reload into every live actor — the active session's and the parked
    /// workspaces' (they keep running, and keep their endpoints, while switched
    /// away). The command carries no pair: each actor re-reads the fresh config
    /// for ITS OWN provider/model — broadcasting the mirror once re-pointed
    /// every session at the active one's model. Returns `(notified, live)`.
    fn notify_live_actors(&self) -> (usize, usize) {
        let cmd = crate::command::UiCommand::ReloadModel;
        let mut notified = 0;
        let mut live = 0;
        for h in self
            .handles
            .values()
            .chain(self.parked.values().flat_map(|m| m.values()))
        {
            let Some(sent) = h
                .lifecycle
                .while_live(|| h.cmd_tx.try_send(cmd.clone()).is_ok())
            else {
                continue;
            };
            live += 1;
            if sent {
                notified += 1;
            }
        }
        (notified, live)
    }

    pub fn set_orch(
        &self,
        id: Option<i64>,
        root: Option<&str>,
        mode: crate::orch::Mode,
    ) -> Result<(), String> {
        if id.is_some_and(|id| id != self.active_id)
            || !matches!(self.session_target(root), SessionTarget::Active)
        {
            return Err("编排器目标会话或工作区已切换".into());
        }
        let handle = self.active().ok_or("no active session")?;
        if mode != crate::orch::Mode::Off {
            let config = self
                .provider_cfg
                .orch
                .as_ref()
                .ok_or(crate::orch::NEED_MODELS)?;
            config.validate(&self.provider_cfg)?;
        }
        crate::orch::write(&self.store, handle.id, mode).map_err(|e| e.to_string())?;
        *handle.orch.write().unwrap() = mode;
        Ok(())
    }

    /// Accept an active-session preference without blocking on a running turn.
    /// The ACK means persisted + queued; the actor swaps providers at a safe boundary.
    pub fn set_fast_mode(
        &mut self,
        id: Option<i64>,
        root: Option<&str>,
        tier: FastTier,
    ) -> Result<FastTier, String> {
        if id.is_some_and(|id| id != self.active_id)
            || !matches!(self.session_target(root), SessionTarget::Active)
        {
            return Err("fast mode target is no longer the active session/workspace".into());
        }
        self.reload_model_config();
        let handle = self.active().ok_or("no active session")?;
        let (provider, model) = handle.model.read().unwrap().clone();
        let tier = crate::session::effective_fast_mode(&self.provider_cfg, &provider, &model, tier);
        // Reserve first: failure must not leave a persisted preference with no wakeup.
        let permit = handle
            .cmd_tx
            .clone()
            .try_reserve_owned()
            .map_err(|e| e.to_string())?;
        crate::session::write_fast_mode(&self.store, self.active_id, tier)
            .map_err(|e| e.to_string())?;
        *handle.fast_mode.write().unwrap() = tier;
        permit.send(crate::command::UiCommand::SetFastMode);
        Ok(tier)
    }

    fn normalize_active_fast_mode(&self, provider: &str, model: &str) -> FastTier {
        let requested = self
            .active()
            .map(|h| *h.fast_mode.read().unwrap())
            .unwrap_or_else(|| crate::session::read_fast_mode(&self.store, self.active_id));
        let tier =
            crate::session::effective_fast_mode(&self.provider_cfg, provider, model, requested);
        if requested != tier {
            if let Some(handle) = self.active() {
                *handle.fast_mode.write().unwrap() = tier;
            }
            let _ = crate::session::write_fast_mode(&self.store, self.active_id, tier);
        }
        tier
    }

    /// Model info (active provider, active model, active thinking level, configured models list, config path).
    pub fn model_info(&mut self) -> SessionModelInfo {
        self.model_info_inner(false)
    }

    /// Model info resolved from the workspace default template — what a new
    /// (not-yet-created) draft session will spawn with, without mutating
    /// manager state or leaking the outgoing active session's choices.
    pub fn default_model_info(&mut self) -> SessionModelInfo {
        self.model_info_inner(true)
    }

    fn model_info_inner(&mut self, defaults_only: bool) -> SessionModelInfo {
        // Pick up an edit in `config.toml` (and pass it on to live actors) so no
        // change needs a restart.
        self.reload_model_config();

        let defaults = defaults_only.then(|| {
            let mut setup = assembly::Assembly::capture(self);
            setup.resolve_defaults();
            setup
        });
        let fallback_model_name = defaults
            .as_ref()
            .map(|d| d.model_name.as_str())
            .unwrap_or(self.model_name.as_str());

        let mut models = Vec::new();
        for (pname, pcfg) in &self.provider_cfg.providers {
            if !pcfg.models.is_empty() {
                for m in &pcfg.models {
                    // Resolve overrides exactly as session spawn/hot-swap does.
                    let d = pcfg.model_opts(m.id());
                    let reasoning = d.reasoning.unwrap_or(false) || d.thinking_level_map.is_some();
                    let thinking_level_map = d.thinking_level_map.clone();
                    let available_levels =
                        agent_llm::config::available_thinking_levels(thinking_level_map.as_ref());

                    models.push(ModelDetails {
                        provider: pname.clone(),
                        model: m.id().to_string(),
                        name: Some(m.name().to_string()),
                        reasoning,
                        supports_fast_mode: d.fast_mode.is_some(),
                        supports_ultra_fast_mode: d.ultra_fast_mode.is_some(),
                        thinking_level_map,
                        available_levels,
                        context_window: d.context_window,
                        max_tokens: d.max_tokens.map(|v| v.min(u32::MAX as u64) as u32),
                        cost: d.cost.clone(),
                    });
                }
            } else if let Some(dm) = &pcfg.default_model {
                let opts = pcfg.model_opts(dm);
                models.push(ModelDetails {
                    provider: pname.clone(),
                    model: dm.clone(),
                    name: Some(dm.clone()),
                    reasoning: false,
                    supports_fast_mode: opts.fast_mode.is_some(),
                    supports_ultra_fast_mode: opts.ultra_fast_mode.is_some(),
                    thinking_level_map: None,
                    available_levels: Vec::new(),
                    context_window: None,
                    max_tokens: None,
                    cost: None,
                });
            } else {
                let opts = pcfg.model_opts(fallback_model_name);
                models.push(ModelDetails {
                    provider: pname.clone(),
                    model: fallback_model_name.to_string(),
                    name: Some(fallback_model_name.to_string()),
                    reasoning: false,
                    supports_fast_mode: opts.fast_mode.is_some(),
                    supports_ultra_fast_mode: opts.ultra_fast_mode.is_some(),
                    thinking_level_map: None,
                    available_levels: Vec::new(),
                    context_window: None,
                    max_tokens: None,
                    cost: None,
                });
            }
        }

        // `active_*` must describe the ACTIVE SESSION — `SetModel` persists
        // the pick to the session's own meta row, not the manager's
        // workspace default, so reporting `self.model_name` here names the
        // model the session was SPAWNED with and every model_info refresh
        // snaps the pickers/chips back to it. Same rule as the live
        // permission/thinking/agent-mode reads below. The last confirmed
        // deployment stays authoritative while a switch waits behind a turn.
        let (active_provider, active_model) = if let Some(d) = defaults.as_ref() {
            (d.provider_name.clone(), d.model_name.clone())
        } else {
            let live_model = self
                .active()
                .and_then(|h| h.model.read().ok().map(|g| g.clone()))
                .filter(|(p, m)| !p.is_empty() && !m.is_empty());
            live_model.unwrap_or_else(|| {
                self.store
                    .list()
                    .into_iter()
                    .find(|m| m.id == self.active_id)
                    .map(|m| (m.provider, m.model))
                    .map(|(p, m)| {
                        (
                            p.unwrap_or_else(|| self.provider_name.clone()),
                            m.unwrap_or_else(|| self.model_name.clone()),
                        )
                    })
                    .unwrap_or_else(|| (self.provider_name.clone(), self.model_name.clone()))
            })
        };

        // Session metadata can retain a placeholder until a model is configured.
        let (active_provider, active_model) =
            effective_pair((active_provider, active_model), &self.provider_cfg);

        // Models selected by id stay visible even if the configured list omits them.
        if !models
            .iter()
            .any(|m| m.provider == active_provider && m.model == active_model)
        {
            let opts = self
                .provider_cfg
                .providers
                .get(&active_provider)
                .map(|p| p.model_opts(&active_model));
            models.insert(
                0,
                ModelDetails {
                    provider: active_provider.clone(),
                    model: active_model.clone(),
                    name: Some(active_model.clone()),
                    reasoning: false,
                    supports_fast_mode: opts.as_ref().is_some_and(|m| m.fast_mode.is_some()),
                    supports_ultra_fast_mode: opts
                        .as_ref()
                        .is_some_and(|m| m.ultra_fast_mode.is_some()),
                    thinking_level_map: None,
                    available_levels: Vec::new(),
                    context_window: None,
                    max_tokens: None,
                    cost: None,
                },
            );
        }

        // Report the ACTIVE session's live values — the composer mirrors the
        // session's actual gate/level, which may differ from the stored
        // defaults once the settings popup changes them (prefs only apply to
        // sessions spawned afterwards).
        let (live_mode, live_level, live_agent_mode) = if defaults_only {
            (None, None, None)
        } else {
            self.active()
                .map(|h| {
                    let m = h
                        .permissions
                        .read()
                        .ok()
                        .map(|g| g.mode().as_str().to_string());
                    let t = h.thinking_level.read().ok().and_then(|l| l.clone());
                    let a = h.agent_mode.read().ok().map(|m| m.clone());
                    (m, t, a)
                })
                .unwrap_or((None, None, None))
        };

        let requested_level = if let Some(d) = defaults.as_ref() {
            d.active_thinking_level.clone()
        } else {
            live_level.or_else(|| self.active_thinking_level.clone())
        };
        let active_map = models
            .iter()
            .find(|model| model.provider == active_provider && model.model == active_model)
            .and_then(|model| model.thinking_level_map.as_ref());
        let active_thinking_level =
            agent_llm::config::normalize_thinking_level(requested_level.as_deref(), active_map);

        let path = Some(
            AppConfig::default_path(&self.paths.config_dir)
                .to_string_lossy()
                .to_string(),
        );
        let active_fast_mode = if defaults_only {
            FastTier::Off
        } else {
            self.normalize_active_fast_mode(&active_provider, &active_model)
        };
        let configured = models.iter().any(|m| m.model != UNCONFIGURED_MODEL);
        SessionModelInfo {
            active_provider,
            active_model,
            active_thinking_level,
            active_fast_mode,
            orch_configured: crate::orch::configured(&self.provider_cfg),
            active_orch: if defaults_only {
                crate::orch::Mode::Off
            } else {
                self.active()
                    .map(|h| *h.orch.read().unwrap())
                    .unwrap_or_default()
            },
            permission_modes: crate::prefs::permission_modes(),
            active_permission_mode: if let Some(d) = defaults.as_ref() {
                Some(d.permission_mode.clone())
            } else {
                live_mode.or_else(|| Some(self.permission_mode.clone()))
            },
            // Same rule as the gate/level above. Reporting the manager-level
            // default here made plan mode look workspace-wide: a plan ran in
            // one session, and the "计划已就绪 / 批准并执行" strip then
            // appeared in every other session that happened to end on an
            // assistant block.
            active_agent_mode: if let Some(d) = defaults.as_ref() {
                Some(d.agent_mode.clone())
            } else {
                live_agent_mode.or_else(|| Some(self.agent_mode.clone()))
            },
            configured,
            config_path: path,
            models,
        }
    }

    /// The stored default preferences — what NEW sessions spawn with.
    /// The settings popup reads/writes these; already-running sessions keep
    /// whatever they were spawned (or later switched) with.
    pub fn default_prefs(&self) -> (String, Option<String>, String, f32) {
        // The STORED row, not `self.*`: `permission_mode`,
        // `active_thinking_level` and `agent_mode` on the manager mirror the
        // ACTIVE SESSION (`mirror_active_settings`). Returning those made the
        // 设置 page display whichever session was in front, and the next save
        // wrote that session's values back as the "default".
        let stored = crate::prefs::try_load_default_preferences().unwrap_or_default();
        (
            stored.permission_mode,
            stored.thinking_level,
            stored.agent_mode,
            stored.compact_at,
        )
    }

    /// The settings-pane waiting bounds — `(approval_secs, question_secs)`,
    /// `0` meaning "wait forever". Read from the STORED row for the same
    /// reason as `default_prefs`: the manager's own copies follow the live
    /// session once one is mirrored in.
    pub fn timeout_prefs(&self) -> (u64, u64) {
        let stored = crate::prefs::try_load_default_preferences().unwrap_or_default();
        (stored.approval_timeout_secs, stored.question_timeout_secs)
    }

    /// The「默认进入」preference — `last` (上次使用) | `build` (编程) |
    /// `office` (工作). Only the next launch obeys it: the current boot
    /// already picked its workspace.
    pub fn default_workspace_mode(&self) -> String {
        self.default_workspace_mode.clone()
    }

    /// Store the「默认进入」preference. Boot-only — no live session or
    /// workspace is touched; the value takes effect at the next launch.
    pub fn set_default_workspace_mode(&mut self, mode: String) -> std::io::Result<()> {
        crate::prefs::update_defaults(|p| p.default_workspace_mode = mode.clone())?;
        self.default_workspace_mode = mode;
        Ok(())
    }

    /// Update the stored default preferences. Permission mode, thinking
    /// level and agent mode are per-session composer choices, so live
    /// sessions are untouched by those; the compaction ratio has no
    /// per-session override, so it IS pushed into every live actor (see
    /// `broadcast_compact_at`).
    pub fn set_default_prefs(
        &mut self,
        permission_mode: Option<String>,
        thinking_level: Option<String>,
        agent_mode: Option<String>,
        compact_at: Option<f32>,
        approval_timeout_secs: Option<u64>,
        question_timeout_secs: Option<u64>,
        sandbox: Option<crate::sandbox_prefs::SandboxLimits>,
    ) -> std::io::Result<()> {
        // Write the DEFAULTS row only. `self.permission_mode` /
        // `active_thinking_level` / `agent_mode` mirror the ACTIVE SESSION, so
        // assigning them here re-pointed the live session's displayed settings
        // at the new default (its actual gate never changed) and left the
        // 设置 pane reading a value that followed the session. Only the fields
        // THIS call set may be written: the pane sends a single-field patch.
        if permission_mode.is_none()
            && thinking_level.is_none()
            && agent_mode.is_none()
            && compact_at.is_none()
            && approval_timeout_secs.is_none()
            && question_timeout_secs.is_none()
            && sandbox.is_none()
        {
            return Ok(());
        }
        crate::prefs::update_defaults(|prefs| {
            if let Some(lim) = &sandbox {
                prefs.sandbox_enabled = lim.enabled;
                prefs.sandbox_network = Some(lim.network_label().into());
                prefs.sandbox_max_memory_mb = lim.max_memory_mb;
                prefs.sandbox_max_processes = lim.max_processes;
                prefs.sandbox_allowed_domains =
                    (!lim.allowed_domains.is_empty()).then(|| lim.allowed_domains.clone());
                prefs.sandbox_denied_domains =
                    (!lim.denied_domains.is_empty()).then(|| lim.denied_domains.clone());
            }
            if let Some(m) = &permission_mode {
                prefs.permission_mode = m.clone();
            }
            if let Some(l) = &thinking_level {
                prefs.thinking_level = if l.is_empty() { None } else { Some(l.clone()) };
            }
            if let Some(m) = &agent_mode {
                prefs.agent_mode = m.clone();
            }
            if let Some(f) = compact_at {
                prefs.compact_at = f.clamp(0.5, 0.95);
            }
            if let Some(s) = approval_timeout_secs {
                prefs.approval_timeout_secs = s;
            }
            if let Some(s) = question_timeout_secs {
                prefs.question_timeout_secs = s;
            }
            // Only publish a policy that survived persistence.
        })?;
        if let Some(limits) = sandbox {
            crate::sandbox_prefs::set(limits);
        }
        if let Some(f) = compact_at {
            self.compact_at = f.clamp(0.5, 0.95);
            // The ratio is a workspace-wide rule with no per-session
            // override — a running session must not keep the threshold it
            // was spawned with.
            self.broadcast_compact_at(self.compact_at);
        }
        if let Some(s) = approval_timeout_secs {
            self.approval_timeout_secs = s;
        }
        if let Some(s) = question_timeout_secs {
            self.question_timeout_secs = s;
        }
        if approval_timeout_secs.is_some() || question_timeout_secs.is_some() {
            // Same reach as the compaction ratio: a live session keeps the
            // bounds it was born with unless the change is pushed into it.
            self.broadcast_timeouts();
        }

        // A workspace pin outranks the default at spawn, so drop the pinned
        // fields the user just re-defaulted HERE — "new sessions use X" has to
        // mean exactly that, the same treatment `set_default_model` gives the
        // model pair. Other workspaces keep theirs.
        if permission_mode.is_some() || thinking_level.is_some() || agent_mode.is_some() {
            self.store.update_prefs(|ws| {
                if permission_mode.is_some() {
                    ws.permission_mode = None;
                }
                if thinking_level.is_some() {
                    ws.thinking_level = None;
                }
                if agent_mode.is_some() {
                    ws.agent_mode = None;
                }
            })?;
        }
        Ok(())
    }

    /// Last memory preferences published by this manager.
    pub fn memory_prefs(&self) -> (bool, bool) {
        (self.memory_enabled, self.memory_distill)
    }

    /// Whether recall is scored by the sentence encoder — the settings echo.
    pub fn semantic_recall_pref(&self) -> bool {
        self.semantic_recall
    }

    /// Flip semantic recall. Takes effect on the next recall, in every
    /// session: the model sits behind one process-wide switch, so nothing has
    /// to be re-spawned. Enabling starts the background model load.
    pub fn set_semantic_recall(&mut self, on: bool) -> std::io::Result<()> {
        crate::prefs::update_defaults(|p| {
            p.semantic_recall = on;
            self.memory_enabled = p.memory_enabled;
        })?;
        self.semantic_recall = on;
        self.apply_semantic_switch();
        Ok(())
    }

    /// The encoder runs only when the build carries it, the user asked for it
    /// and memory itself is on — the two switches are one gate, not two.
    fn apply_semantic_switch(&self) {
        agent_context::memory::semantic::set_enabled(
            self.memory_enabled && self.semantic_recall,
            self.paths.data_dir.join("models"),
        );
    }

    /// The settings-pane default model (`active_provider`, `active_model`)
    /// — what workspaces with no saved pair spawn with. `None` on either
    /// side means "follow the config's own active_*".
    pub fn default_model(&self) -> (Option<String>, Option<String>) {
        (self.default_provider.clone(), self.default_model.clone())
    }

    /// Update + persist the default model pair. `None` clears the override;
    /// live sessions keep their live model (the default shapes NEW spawns
    /// only — same contract as every other Agent 偏好 row).
    pub fn set_default_model(
        &mut self,
        provider: Option<String>,
        model: Option<String>,
    ) -> std::io::Result<()> {
        let (provider, model) = match provider.zip(model) {
            Some((p, m)) => (Some(p), Some(m)),
            None => (None, None),
        };
        crate::prefs::update_defaults(|p| {
            p.active_provider = provider.clone();
            p.active_model = model.clone();
        })?;
        // A pair is only meaningful whole — callers clear both or set both.
        self.default_provider = provider;
        self.default_model = model;

        // A workspace pin (`prefs.provider`/`prefs.model`, written whenever a
        // model is picked in the composer) silently outranks the pair the
        // user just chose as the default — from their view "new sessions use
        // X" must mean exactly that. Drop THIS workspace's pin so the new
        // default reaches the next session here; other workspaces keep
        // theirs, and any model picked from the composer re-pins it.
        self.store.update_prefs(|prefs| {
            prefs.provider = None;
            prefs.model = None;
        })?;
        self.restore_workspace_default_settings();
        Ok(())
    }

    /// The global subagent default `(provider, model)` — `None` means
    /// children follow their parent session's model.
    pub fn subagent_model(&self) -> Option<(String, String)> {
        self.subagent_model.clone()
    }

    /// Update + persist the subagent default and push it into every live and
    /// parked actor, so the next `delegate` anywhere uses it. `None` clears it.
    pub fn set_subagent_model(&mut self, pair: Option<(String, String)>) -> std::io::Result<()> {
        let pair = pair.filter(|(p, m)| !p.is_empty() && !m.is_empty());
        crate::prefs::update_defaults(|p| {
            p.subagent_provider = pair.as_ref().map(|(v, _)| v.clone());
            p.subagent_model = pair.as_ref().map(|(_, v)| v.clone());
        })?;
        self.subagent_model = pair;
        self.broadcast_subagent_defaults();
        Ok(())
    }

    /// Global thinking level for delegated children. `None` (or empty) means
    /// each session decides: children follow the parent's own level, and a
    /// manifest `thinking:` still wins over both.
    pub fn set_subagent_thinking_level(&mut self, level: Option<String>) -> std::io::Result<()> {
        let level = level.filter(|l| !l.trim().is_empty());
        crate::prefs::update_defaults(|p| p.subagent_thinking_level = level.clone())?;
        self.subagent_thinking_level = level;
        self.broadcast_subagent_defaults();
        Ok(())
    }

    /// Push both subagent defaults into every live and parked actor — the same
    /// reason `broadcast_memory_prefs` exists: a settings change otherwise only
    /// reached the next spawn, and a session already running keeps delegating.
    fn broadcast_subagent_defaults(&self) {
        let (provider, model) = self.subagent_model.clone().unwrap_or_default();
        let level = self.subagent_thinking_level.clone().unwrap_or_default();
        for h in self.live_handles() {
            let _ = h
                .cmd_tx
                .try_send(crate::command::UiCommand::SetSubagentModel {
                    provider: provider.clone(),
                    model: model.clone(),
                });
            let _ = h
                .cmd_tx
                .try_send(crate::command::UiCommand::SetSubagentThinking {
                    level: level.clone(),
                });
        }
    }

    fn live_handles(&self) -> impl Iterator<Item = &SessionHandle> {
        self.handles
            .values()
            .chain(self.parked.values().flat_map(|m| m.values()))
            .filter(|h| h.lifecycle.live())
    }

    pub fn set_memory_prefs(
        &mut self,
        enabled: Option<bool>,
        distill: Option<bool>,
    ) -> std::io::Result<()> {
        self.set_memory_prefs_checked(enabled, distill)
    }

    /// Persist a narrow memory update before changing process defaults or
    /// notifying actors. A storage error must not silently change live state.
    /// Running turns are not interrupted; actors apply their queued command.
    pub fn set_memory_prefs_checked(
        &mut self,
        enabled: Option<bool>,
        distill: Option<bool>,
    ) -> std::io::Result<()> {
        let saved = crate::prefs::set_memory_preferences(enabled, distill)?;
        self.memory_enabled = saved.enabled;
        self.memory_distill = saved.distill;
        self.apply_semantic_switch();
        self.broadcast_memory_prefs();
        Ok(())
    }

    /// Push the current memory switches into every LIVE actor — same
    /// reason `broadcast_compact_at` exists: a settings change only
    /// reached the next spawn otherwise, and parked sessions keep writing
    /// episodes/facts under their birth wiring.
    pub fn broadcast_memory_prefs(&self) {
        let (enabled, distill) = self.memory_prefs();
        for handle in self.live_handles() {
            let _ = handle
                .cmd_tx
                .try_send(crate::command::UiCommand::SetMemory { enabled, distill });
        }
    }

    /// Push the compaction ratio into every LIVE actor — the value is
    /// otherwise only read at spawn, so a settings change left running
    /// sessions on the threshold they were born with. Parked workspaces are
    /// included: their actors keep draining turns in the background and must
    /// compact under the same rule.
    pub fn broadcast_compact_at(&mut self, fraction: f32) {
        let frac = fraction.clamp(0.5, 0.95);
        for handle in self.live_handles() {
            let _ = handle
                .cmd_tx
                .try_send(crate::command::UiCommand::SetCompactAt { fraction: frac });
        }
    }

    /// Push the waiting bounds into every LIVE actor — same reason as
    /// `broadcast_compact_at`: the value is otherwise only read at spawn, so a
    /// settings change would leave running sessions on the bounds they were
    /// born with.
    pub fn broadcast_timeouts(&self) {
        let (approval_secs, question_secs) =
            (self.approval_timeout_secs, self.question_timeout_secs);
        for handle in self.live_handles() {
            let _ = handle
                .cmd_tx
                .try_send(crate::command::UiCommand::SetTimeouts {
                    approval_secs,
                    question_secs,
                });
        }
    }

    /// Pin ONE workspace preference, leaving the others as stored.
    ///
    /// Writing every field from `self.*` turned a model pick into a pin on
    /// permission / mode / level too — and `self.*` mirrors the active
    /// session, so those pins were whatever session happened to be in front.
    /// It also re-pinned, on the next composer change, the fields
    /// `set_default_prefs` had just cleared so a new default could apply.
    fn pin_workspace_pref(&self, f: impl FnOnce(&mut agent_store::WorkspacePrefs)) {
        // Locked read-modify-write: the settings pane, the composer and a
        // grant can all land here, and a bare load+save drops one of them.
        let _ = self.store.update_prefs(f);
    }

    /// Update active model & provider in manager metadata and pin the pair
    /// for this workspace.
    pub fn set_model(&mut self, provider: String, model: String) {
        self.normalize_active_fast_mode(&provider, &model);
        self.provider_name = provider.clone();
        self.model_name = model.clone();
        self.pin_workspace_pref(|p| {
            p.provider = Some(provider);
            p.model = Some(model);
        });
    }

    /// Update active thinking level in manager metadata and pin it for this
    /// workspace (`""` clears the pin).
    pub fn set_thinking_level(&mut self, level: String) {
        self.active_thinking_level = if level.is_empty() { None } else { Some(level) };
        let level = self.active_thinking_level.clone();
        self.pin_workspace_pref(|p| p.thinking_level = level);
    }

    /// Update active permission mode in manager metadata and pin it for this
    /// workspace.
    pub fn set_permission_mode(&mut self, mode: String) {
        self.permission_mode = mode.clone();
        self.pin_workspace_pref(|p| p.permission_mode = Some(mode));
    }

    /// Update active agent mode in manager metadata and persist to
    /// workspace prefs — the session's live swap happens through the
    /// `SetAgentMode` command the caller also pumps in.
    pub fn set_agent_mode(&mut self, mode: String) {
        self.agent_mode = mode.clone();
        self.pin_workspace_pref(|p| p.agent_mode = Some(mode));
    }
}

/// A readable transcript: user/assistant turns as sections, tool calls and
/// results as fenced blocks. Hidden/system rows (the kernel prompt, injected
/// nudges, compaction bookkeeping) are not part of the conversation and are
/// left out; error notices stay, since they explain gaps in the transcript.
fn session_markdown(title: &str, id: i64, history: &[agent_llm::types::ChatMessage]) -> String {
    use agent_llm::types::{NoticeKind, Role};
    let mut out = format!("# {title}\n\n> 会话 ID: {id}\n");
    for m in history {
        let text = m.content.as_deref().unwrap_or("").trim();
        match m.role {
            Role::User => {
                if matches!(m.notice, Some(NoticeKind::Hidden)) || text.is_empty() {
                    continue;
                }
                out.push_str(&format!("\n## 用户\n\n{text}\n"));
            }
            Role::Assistant => {
                if !text.is_empty() {
                    out.push_str(&format!("\n## 助手\n\n{text}\n"));
                }
                for call in m.tool_calls.iter().flatten() {
                    out.push_str(&format!(
                        "\n**工具调用** `{}`\n\n```json\n{}\n```\n",
                        call.name,
                        call.arguments.trim()
                    ));
                }
            }
            Role::Tool => {
                let label = if m.is_error == Some(true) {
                    "工具结果（失败）"
                } else {
                    "工具结果"
                };
                out.push_str(&format!(
                    "\n<details><summary>{label}</summary>\n\n```\n{text}\n```\n\n</details>\n"
                ));
            }
            Role::System => {
                if matches!(m.notice, Some(NoticeKind::Error) | Some(NoticeKind::System))
                    && !text.is_empty()
                {
                    out.push_str(&format!("\n> {text}\n"));
                } else if m.notice == Some(NoticeKind::Host) {
                    // The status line, as the stream drew it; the log tail
                    // was for the model.
                    if let Some(line) = text.lines().next().filter(|l| !l.is_empty()) {
                        out.push_str(&format!("\n> {line}\n"));
                    }
                }
            }
        }
    }
    out
}

/// Resolve the active provider from `config.toml`.
/// Model resolution order for spawn/switch: a workspace's own saved
/// provider/model pair wins; then the settings-pane default pair (Agent
/// 偏好 `active_model`); then the caller's `resolve_provider` fallback,
/// which itself consults config.toml's `active_provider`/`active_model`
/// and finally the first buildable provider. Every layer validates the
/// provider still exists in `providers` — a deleted provider falls
/// through instead of stranding the session on a dead backend.
/// The per-workspace preference layer, minus the office pseudo-workspace.
////// Office is a mode, not a project: every office session shares one root, and
/// the composer setters (`set_model` & co.) pin model / mode / level there on
/// every change. A pin saved by one office session would then outrank the Agent 偏好
/// defaults for every *later* office session — a new office session silently
/// ignoring the default model. Office therefore has no workspace layer at all;
/// the global defaults govern. (Agent mode is separate: `resolve_agent_mode`
/// pins it to `office` for this root regardless.)
fn workspace_layer(
    root: &std::path::Path,
    prefs: &agent_store::WorkspacePrefs,
) -> agent_store::WorkspacePrefs {
    if crate::office::is_office_root(root) {
        agent_store::WorkspacePrefs::default()
    } else {
        prefs.clone()
    }
}

/// The line the model reads after a grant changed. A permission is worth
/// stating plainly: which roots, what access, and the one rule that keeps
/// "relative path" unambiguous.
pub(crate) fn links_notice(roots: &[agent_capabilities::LinkedRoot]) -> String {
    let mut text = String::from("工作区许可已更新（立即生效）：\n");
    if roots.is_empty() {
        text.push_str("  （当前没有关联工作区）\n");
    }
    for r in roots {
        let access = match r.access {
            agent_capabilities::RootAccess::ReadWrite => "读写",
            agent_capabilities::RootAccess::Read => "只读",
        };
        text.push_str(&format!("  - {}（{access}）\n", r.path.display()));
    }
    text.push_str("相对路径仍然相对主工作区，访问关联目录请用绝对路径。");
    text
}

fn resolve_model_pair(
    ws_provider: &Option<String>,
    ws_model: &Option<String>,
    defaults: Option<&crate::prefs::DefaultPreferences>,
    providers: &std::collections::HashMap<String, agent_llm::ProviderConfig>,
    fallback: (String, String),
) -> (String, String) {
    if let (Some(p), Some(m)) = (ws_provider, ws_model) {
        if providers.contains_key(p) {
            return (p.clone(), m.clone());
        }
    }
    if let Some(d) = defaults {
        if let (Some(p), Some(m)) = (&d.active_provider, &d.active_model) {
            if providers.contains_key(p) {
                return (p.clone(), m.clone());
            }
        }
    }
    fallback
}

/// The workspace's default agent mode. Office is pinned to the office
/// pseudo-workspace — it's switched from the sidebar as an app-level mode,
/// not picked per session in the composer, so a stored `office` value on a
/// regular project (workspace prefs / global defaults) falls back to
/// `build` instead of leaking document sessions into a code workspace.
fn resolve_agent_mode(
    root: &std::path::Path,
    prefs_mode: &Option<String>,
    defaults_mode: Option<&String>,
) -> String {
    if crate::office::is_office_root(root) {
        return "office".into();
    }
    match prefs_mode.as_ref().or(defaults_mode) {
        Some(m) if m != "office" => m.clone(),
        _ => "build".into(),
    }
}

/// Where to boot when the caller named no root — the「默认进入」choice.
/// `office` (工作) opens the office pseudo-workspace; `build` (编程) the most
/// recent real project, skipping office (a mode, not a project — booting
/// into it records it as the newest recent, so taking the head verbatim
/// would ignore the setting). With no real project left, the default
/// `last` mode shows the welcome screen even if office remains in recents.
fn boot_workspace(
    defaults: Option<&crate::prefs::DefaultPreferences>,
    recents: &[crate::prefs::RecentWorkspace],
) -> Option<std::path::PathBuf> {
    match defaults.map(|d| d.default_workspace_mode.as_str()) {
        // The office dir is created lazily by `spawn_at` — a boot landing
        // there needs nothing pre-existing.
        Some("office") => {
            crate::office::office_root().or_else(|| recents.first().map(|w| w.path.clone()))
        }
        Some("build") => recents
            .iter()
            .map(|w| w.path.clone())
            .find(|p| p.is_dir() && !crate::office::is_office_root(p)),
        _ => {
            let mut available = recents.iter().map(|w| &w.path).filter(|p| p.is_dir());
            let first = available.next()?;
            if crate::office::is_office_root(first)
                && !available.any(|p| !crate::office::is_office_root(p))
            {
                return None;
            }
            Some(first.clone())
        }
    }
}

/// The degrade chain for a session pinned to `primary`: `fallback_chain` in
/// config order, minus the primary itself (a loop), minus entries that are
/// missing or cannot be built. A broken backup is skipped rather than kept as
/// a placeholder, because the point of the chain is to find one that answers.
///
/// Every entry is built under the session's own `conversation`, so a hop to a
/// backup keeps the conversation's routing key instead of cold-starting it.
pub(crate) fn build_fallback_chain(
    cfg: &AppConfig,
    primary: &str,
    observer: Option<&Arc<agent_llm::UsageObserver>>,
    conversation: Option<&str>,
    fast_mode: FastTier,
) -> Vec<(String, Arc<dyn agent_llm::LlmProvider>)> {
    cfg.fallback_chain
        .iter()
        .filter(|name| name.as_str() != primary)
        .filter_map(|name| {
            let pcfg = cfg.providers.get(name)?;
            let p = ProviderFactory::build_with_fast_mode(
                pcfg,
                observer.cloned(),
                conversation,
                fast_mode,
            )
            .ok()?;
            Some((name.clone(), p))
        })
        .collect()
}

/// The provider instance a session runs on, for the provider it was pinned to.
///
/// A session never borrows another vendor's provider: when its own provider is
/// missing from the config or cannot be built, the returned provider fails
/// every turn with the reason. Silently routing that turn to whichever provider
/// `resolve_provider` finds sends the conversation to a backend the user did
/// not choose, under a model id that backend does not serve.
///
/// `conversation` is the session's routing identity; see
/// [`crate::session::conversation_key`].
pub(crate) fn choose_session_provider(
    cfg: &AppConfig,
    session_provider: &str,
    observer: Option<&Arc<agent_llm::UsageObserver>>,
    conversation: Option<&str>,
    fast_mode: FastTier,
) -> (Arc<dyn agent_llm::LlmProvider>, Option<String>) {
    let Some(pcfg) = cfg.providers.get(session_provider) else {
        let reason = format!("provider `{session_provider}` is not in the config");
        return (
            Arc::new(agent_llm::UnavailableProvider::new(reason.clone())),
            Some(reason),
        );
    };
    match ProviderFactory::build_with_fast_mode(pcfg, observer.cloned(), conversation, fast_mode) {
        Ok(p) => (p, None),
        Err(e) => {
            let reason = format!("provider `{session_provider}`: {e}");
            (
                Arc::new(agent_llm::UnavailableProvider::new(reason.clone())),
                Some(reason),
            )
        }
    }
}

/// Provider label used when configuration cannot construct a provider.
const UNCONFIGURED_PROVIDER: &str = "no provider configured";

/// Placeholder model id used when configuration declares no model.
pub(crate) const UNCONFIGURED_MODEL: &str = "default";

fn resolve_provider(cfg: &AppConfig) -> (Arc<dyn agent_llm::LlmProvider>, String, String) {
    if let Some(name) = &cfg.active_provider {
        if let Some(pcfg) = cfg.providers.get(name) {
            if let Ok(p) = ProviderFactory::build(pcfg) {
                return (p, resolve_model(cfg, pcfg), name.clone());
            }
        }
    }
    // No `active_provider`: pick by NAME, not by hash order — a config with two
    // providers otherwise opens on a different model from one launch to the next.
    let mut names: Vec<&String> = cfg.providers.keys().collect();
    names.sort();
    for name in names {
        let pcfg = &cfg.providers[name];
        if let Ok(p) = ProviderFactory::build(pcfg) {
            return (p, resolve_model(cfg, pcfg), name.clone());
        }
    }
    (
        Arc::new(agent_llm::provider::UnconfiguredProvider),
        UNCONFIGURED_MODEL.into(),
        UNCONFIGURED_PROVIDER.into(),
    )
}

/// Resolves placeholder session metadata against the current configuration.
fn effective_pair(stored: (String, String), cfg: &AppConfig) -> (String, String) {
    let (provider, model) = stored;
    let placeholder = provider == UNCONFIGURED_PROVIDER || model == UNCONFIGURED_MODEL;
    if !placeholder {
        return (provider, model);
    }
    let (_, resolved_model, resolved_provider) = resolve_provider(cfg);
    (resolved_provider, resolved_model)
}

/// Resolves a provider's model, using the placeholder only when none exists.
fn resolve_model(cfg: &AppConfig, pcfg: &agent_llm::config::ProviderConfig) -> String {
    cfg.active_model
        .clone()
        .or_else(|| pcfg.default_model.clone())
        .or_else(|| pcfg.models.first().map(|m| m.id().to_string()))
        .unwrap_or_else(|| UNCONFIGURED_MODEL.into())
}

/// Resolves a configured provider's model by name.
pub(crate) fn model_for(cfg: &AppConfig, provider: &str) -> Option<String> {
    cfg.providers
        .get(provider)
        .map(|pcfg| resolve_model(cfg, pcfg))
}

/// Remove regular files inside `<workspace>/.husk/attachments/` that are older
/// than `grace` and not referenced by any surviving session's history (images
/// Run [`prune_orphan_attachments`] on a background worker thread so
/// `switch_workspace` and `remove_session` never hold the `SessionManager`
/// mutex across full-workspace history scans. At most one prune runs per
/// workspace at a time.
fn spawn_orphan_attachment_prune(
    workspace_root: std::path::PathBuf,
    store: Arc<SessionStore>,
    grace: std::time::Duration,
) {
    use std::collections::HashSet;
    use std::sync::{LazyLock, Mutex};
    static IN_FLIGHT: LazyLock<Mutex<HashSet<std::path::PathBuf>>> =
        LazyLock::new(|| Mutex::new(HashSet::new()));
    let key = workspace_root
        .canonicalize()
        .unwrap_or_else(|_| workspace_root.clone());
    {
        let Ok(mut set) = IN_FLIGHT.lock() else {
            return;
        };
        if !set.insert(key.clone()) {
            return;
        }
    }
    let thread_key = key.clone();
    let spawned = std::thread::Builder::new()
        .name("husk-prune-attachments".into())
        .spawn(move || {
            let _ = prune_orphan_attachments(&workspace_root, &store, grace);
            if let Ok(mut set) = IN_FLIGHT.lock() {
                set.remove(&thread_key);
            }
        });
    if spawned.is_err() {
        if let Ok(mut set) = IN_FLIGHT.lock() {
            set.remove(&key);
        }
    }
}

/// or text markers) or parked `queued_prompts`. Refuses symlinked `.husk` /
/// `attachments` directories and skips dotfiles such as `.gitignore`.
pub(crate) fn prune_orphan_attachments(
    workspace_root: &std::path::Path,
    store: &SessionStore,
    grace: std::time::Duration,
) -> usize {
    let Ok(ws_canon) = workspace_root.canonicalize() else {
        return 0;
    };
    let husk_dir = ws_canon.join(".husk");
    let dir = husk_dir.join("attachments");
    for p in [&husk_dir, &dir] {
        if p.symlink_metadata()
            .map(|m| m.file_type().is_symlink())
            .unwrap_or(false)
        {
            return 0;
        }
    }
    let Ok(dir_canon) = dir.canonicalize() else {
        return 0;
    };
    if !dir_canon.starts_with(&ws_canon) || !dir_canon.is_dir() {
        return 0;
    }
    let Ok(entries) = std::fs::read_dir(&dir_canon) else {
        return 0;
    };
    let now = std::time::SystemTime::now();
    let mut candidates: Vec<(String, std::path::PathBuf)> = Vec::new();
    for entry in entries.flatten() {
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if !ft.is_file() || ft.is_symlink() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        if !grace.is_zero() {
            let recent = entry
                .metadata()
                .ok()
                .and_then(|m| m.modified().ok())
                .and_then(|mtime| now.duration_since(mtime).ok())
                .is_none_or(|age| age < grace);
            if recent {
                continue;
            }
        }
        candidates.push((name, entry.path()));
    }
    if candidates.is_empty() {
        return 0;
    }

    let mut referenced: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mark_in_text = |text: &str,
                        candidates: &[(String, std::path::PathBuf)],
                        referenced: &mut std::collections::HashSet<String>| {
        if !(text.contains(".husk/attachments")
            || text.contains("<attached-")
            || text.contains("[attached "))
        {
            return;
        }
        for (name, _) in candidates {
            if !referenced.contains(name) && text.contains(name.as_str()) {
                referenced.insert(name.clone());
            }
        }
    };

    for meta in store.list() {
        for prompt in &meta.queued_prompts {
            mark_in_text(prompt, &candidates, &mut referenced);
        }
        if referenced.len() == candidates.len() {
            break;
        }
        if let Some(history) = store.load_history(meta.id) {
            for msg in &history {
                for img in &msg.images {
                    if let Some(name) = img.path.file_name().and_then(|n| n.to_str()) {
                        referenced.insert(name.to_string());
                    }
                }
                if let Some(content) = &msg.content {
                    mark_in_text(content, &candidates, &mut referenced);
                }
            }
        }
        if referenced.len() == candidates.len() {
            break;
        }
    }

    let mut removed = 0;
    for (name, path) in candidates {
        if !referenced.contains(&name) && std::fs::remove_file(&path).is_ok() {
            removed += 1;
        }
    }
    removed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "macos")]
    #[test]
    fn startup_runtime_reaches_first_actor_and_running_control_is_rejected() {
        use crate::code_mode::{HostCodeModeConfig, HostExecutionAction};
        use agent_sandbox::{
            snapshot::{SnapshotBudget, SnapshotPreference},
            spawn::{ExecutionKind, IsolatedSpawn, MemoryEnforcement},
        };
        use std::os::unix::fs::PermissionsExt;
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().canonicalize().unwrap();
        let root = base.join("workspace");
        let storage_root = base.join("private");
        std::fs::create_dir(&root).unwrap();
        std::fs::create_dir(&storage_root).unwrap();
        std::fs::set_permissions(&storage_root, std::fs::Permissions::from_mode(0o700)).unwrap();
        let config = HostCodeModeConfig {
            worker: IsolatedSpawn {
                executable: std::env::current_exe().unwrap(),
                linux_launcher: None,
                linux_cgroup_parent: None,
                args: Vec::new(),
                root: None,
                kind: ExecutionKind::Worker,
                read_only: vec!["/usr/lib".into(), "/System/Library".into()],
                deny_read: Vec::new(),
                deny_write: Vec::new(),
                env: Vec::new(),
                max_memory_bytes: 256 * 1024 * 1024,
                max_processes: 1,
                memory_enforcement: MemoryEnforcement::MonitoredRss,
                tool_policy: None,
            },
            storage_root,
            snapshot_budget: SnapshotBudget {
                max_bytes: 1024 * 1024,
                max_entries: 128,
                max_depth: 16,
            },
            snapshot_preference: SnapshotPreference::PrivateCopy,
            limits: Default::default(),
            audit_limits: Default::default(),
            drain_timeout: std::time::Duration::from_secs(2),
        };
        let mut conflicting = config.clone();
        conflicting.storage_root = root.join("private");
        std::fs::create_dir(&conflicting.storage_root).unwrap();
        let mut unavailable_config = config.clone();
        unavailable_config.worker.executable = base.join("missing-worker");
        let (mut mgr, _) =
            SessionManager::spawn_at_with_runtime(Some(root.clone()), test_paths(), Some(config))
                .unwrap();
        let id = mgr.active_id;
        assert!(mgr.handles.get(&id).unwrap().code_mode.is_some());
        let root = root.to_str().unwrap();
        let reply = mgr
            .begin_execution_request(root, id, HostExecutionAction::Status)
            .unwrap();
        let status = reply.blocking_recv().unwrap().unwrap();
        assert_eq!(status["runtime_available"], true);
        assert!(mgr
            .begin_execution_request(root, id + 1, HostExecutionAction::Status)
            .is_err());
        assert!(mgr
            .begin_execution_request(base.to_str().unwrap(), id, HostExecutionAction::Status)
            .is_err());
        mgr.handles.get_mut(&id).unwrap().running = true;
        assert_eq!(
            mgr.begin_execution_request(root, id, HostExecutionAction::Status)
                .unwrap_err(),
            "execution control requires an idle session",
        );
        mgr.handles.get(&id).unwrap().shutdown.notify_one();
        let (unavailable, _) = SessionManager::spawn_at_with_runtime(
            Some(std::path::PathBuf::from(root)),
            test_paths(),
            Some(unavailable_config),
        )
        .unwrap();
        let id = unavailable.active_id;
        assert!(unavailable.handles.contains_key(&id));
        assert!(unavailable.handles.get(&id).unwrap().code_mode.is_none());
        let reply = unavailable
            .begin_execution_request(root, id, HostExecutionAction::Status)
            .unwrap();
        assert_eq!(
            reply.blocking_recv().unwrap().unwrap()["runtime_available"],
            false
        );
        unavailable.handles.get(&id).unwrap().shutdown.notify_one();

        let (blocked, mut events) = SessionManager::spawn_at_with_runtime(
            Some(root.into()),
            test_paths(),
            Some(conflicting),
        )
        .unwrap();
        let id = blocked.active_id;
        let status = blocked
            .begin_execution_request(root, id, HostExecutionAction::Status)
            .unwrap()
            .blocking_recv()
            .unwrap()
            .unwrap();
        assert_eq!(status["runtime_available"], false);
        assert_eq!(status["execution_strategy"], "react");
        assert_eq!(status["requested_strategy"], "code_mode");
        assert_eq!(status["fallback_reason"], "runtime_path_conflict");
        while let Ok(event) = events.try_recv() {
            if let UiEvent::Error(message) = event.event {
                assert!(!message.contains("Code Mode runtime unavailable"));
            }
        }
        blocked.handles.get(&id).unwrap().shutdown.notify_one();
    }

    #[test]
    fn slow_open_keeps_controls_available_and_does_not_undo_later_selection() {
        use crate::command::{SessionTarget, UiCommand};
        let dir = tempfile::tempdir().unwrap();
        let (mut mgr, _events) =
            SessionManager::spawn_at(Some(dir.path().into()), test_paths()).unwrap();
        let root = mgr.workspace_root.to_string_lossy().into_owned();
        let id = mgr.active_id;
        let store = mgr.store.clone();
        let cold = SessionManager::create_session(&store).unwrap();
        let ticket = mgr.begin_open();
        let mgr = Mutex::new(mgr);
        std::thread::scope(|scope| {
            let (entered, start) = std::sync::mpsc::channel();
            let (resume, wait) = std::sync::mpsc::channel();
            let state = &mgr;
            let db = &store;
            let pending = scope.spawn(move || {
                SessionManager::prepare_open(state, db, cold, id, ticket, false, || {
                    entered.send(()).unwrap();
                    wait.recv_timeout(std::time::Duration::from_secs(5))
                        .unwrap();
                })
            });
            start.recv().unwrap();
            let target = SessionTarget { root, id };
            SessionManager::submit(state, &target, UiCommand::Cancel).unwrap();
            assert!(mgr.lock().unwrap().active().unwrap().cancelled());
            assert!(SessionManager::submit(
                state,
                &target,
                UiCommand::ToolDecision {
                    request_id: 42,
                    approved: false,
                    action: None
                }
            )
            .unwrap_err()
            .contains("已失效"));
            let latest = mgr.lock().unwrap().begin_open();
            resume.send(()).unwrap();
            assert!(pending.join().unwrap().is_err());
            assert_eq!(mgr.lock().unwrap().active_id, id);
            SessionManager::finish_open(state, db, cold, id, latest, false).unwrap();
            assert_eq!(mgr.lock().unwrap().active_id, cold);
        });
    }

    #[test]
    fn idle_retirement_and_project_removal_detach_old_instances() {
        let a = tempfile::tempdir().unwrap();
        let b = tempfile::tempdir().unwrap();
        let (mut mgr, mut events) =
            SessionManager::spawn_at(Some(a.path().into()), test_paths()).unwrap();
        let root = mgr.workspace_root.to_string_lossy().into_owned();
        let id = mgr.active_id;
        let store = mgr.store.clone();
        store
            .snapshot(id, &[agent_llm::types::ChatMessage::user("retained")])
            .unwrap();
        let old = mgr.active().unwrap();
        let tx = old.cmd_tx.clone();
        old.ui
            .send(UiEvent::AssistantMessage("old reply".into()))
            .unwrap();
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap();
        let event = rt.block_on(async {
            tokio::time::timeout(std::time::Duration::from_secs(3), async {
                loop {
                    let e = events.recv().await.unwrap();
                    if matches!(&e.event, UiEvent::AssistantMessage(t) if t == "old reply") {
                        break e;
                    }
                }
            })
            .await
            .unwrap()
        });
        assert!(event.attached());
        let closed = |tx: &tokio::sync::mpsc::Sender<crate::command::UiCommand>| {
            rt.block_on(async {
                tokio::time::timeout(std::time::Duration::from_secs(3), tx.closed())
                    .await
                    .unwrap();
            });
        };
        mgr.new_session().unwrap();
        closed(&tx);
        assert!(mgr.handle_at(&root, id).is_none());
        mgr.open_session(id).unwrap();
        assert_ne!(mgr.active().unwrap().child_owner, event.owner);
        assert!(!event.attached());
        mgr.submit_queue(crate::command::UiCommand::SetQueued {
            expected: vec![],
            items: vec!["parked".into()],
        })
        .unwrap();
        let parked = mgr.active().unwrap().cmd_tx.clone();
        mgr.switch_workspace(b.path().into()).unwrap();
        assert!(mgr.handle_at(&root, id).is_some());
        let active = mgr.active().unwrap().cmd_tx.clone();
        assert!(!mgr.remove_workspace(&root));
        assert!(mgr.remove_workspace(b.path().to_str().unwrap()));
        closed(&parked);
        closed(&active);
        rt.block_on(async {
            tokio::time::timeout(std::time::Duration::from_secs(3), async {
                while mgr.closing.iter().any(|(_, l)| l.closing()) {
                    tokio::task::yield_now().await;
                }
            })
            .await
            .unwrap();
        });
        mgr.switch_workspace(a.path().into()).unwrap();
        assert_eq!(mgr.active_id, id);
        assert_eq!(*mgr.active().unwrap().queue.lock().unwrap(), ["parked"]);
        assert_eq!(
            store.load_history(id).unwrap()[0].content.as_deref(),
            Some("retained")
        );
    }

    #[test]
    fn queued_prompts_survive_switch_and_reopen_without_a_listener() {
        use crate::command::UiCommand;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_path_buf();
        let paths = AppPaths::new(root.join("config"), root.join("data"), ".husk");
        let (mut mgr, _rx) = SessionManager::spawn_at(Some(root), paths).unwrap();
        let id = mgr.active_id;
        let (ui, receiver) = UiSink::channel();
        drop(receiver);
        mgr.handle_mut(id).unwrap().ui = ui;
        let items = vec!["same".into(), "other".into(), "same".into()];
        mgr.submit_queue(UiCommand::SetQueued {
            expected: vec![],
            items: items.clone(),
        })
        .unwrap();
        assert!(mgr
            .submit_queue(UiCommand::SetQueued {
                expected: vec!["same".into(), "same".into(), "other".into()],
                items: vec![],
            })
            .is_err());
        assert_eq!(mgr.store_meta(id).unwrap().queued_prompts, items);
        mgr.new_session().unwrap();
        assert!(mgr.active().unwrap().queue.lock().unwrap().is_empty());
        mgr.handles.remove(&id).unwrap().shutdown.notify_one();
        mgr.open_session(id).unwrap();
        assert_eq!(*mgr.active().unwrap().queue.lock().unwrap(), items);
    }

    /// Throwaway app paths — a test must never write to the real user dirs.
    fn test_paths() -> AppPaths {
        let base = std::env::temp_dir().join(format!("husk-test-{}", std::process::id()));
        AppPaths::new(base.join("config"), base.join("data"), ".husk")
    }

    /// The same throwaway paths, carrying a real `config.toml` that declares a
    /// `devin` provider. Tests about model metadata must not depend on the
    /// developer's own `~/.config/husk/config.toml`.
    fn test_paths_with_config() -> AppPaths {
        let paths = test_paths();
        std::fs::create_dir_all(&paths.config_dir).unwrap();
        // Every test in this process shares `config_dir`, so a plain `write`
        // (truncate, then fill) lets a concurrent `AppConfig::load` read an
        // empty file and fall back to "no provider configured". Write aside
        // and rename: readers see the old or the new file, never a torn one.
        let tmp = paths
            .config_dir
            .join(format!("config.toml.{:?}.tmp", std::thread::current().id()));
        std::fs::write(
            &tmp,
            r#"active_provider = "devin"
active_model = "devin/swe-2"

[providers.devin]
type = "openai_responses"
base_url = "https://example.invalid/v1"
api_key = "sk-test"
default_model = "devin/swe-2"

[providers.devin.compat]
supports_reasoning_effort = true

[[providers.devin.models]]
id = "devin/swe-2"
name = "SWE-2"
reasoning = true
input = ["text", "image"]
context_window = 262144

[providers.devin.models.thinking_level_map]
off = "off"
medium = "medium"
high = "high"
max = "max"
"#,
        )
        .unwrap();
        std::fs::rename(&tmp, paths.config_dir.join("config.toml")).unwrap();
        paths
    }

    /// A config edit must reach the actors that are already running — an actor
    /// keeps the provider instance and model parameters it was spawned with, and
    /// a model that the edit removed must not stay the session's target.
    #[test]
    fn config_reload_reaches_live_actors_and_re_resolves_a_removed_model() {
        let dir = tempfile::tempdir().unwrap();
        let (mut mgr, _rx) =
            SessionManager::spawn_at(Some(dir.path().to_path_buf()), test_paths()).unwrap();

        // Stand-in for a live session actor — only its command queue matters.
        let (cmd_tx, mut cmd_rx) = tokio::sync::mpsc::channel(4);
        let (ui, _ui_rx) = agent_kernel::channels::UiSink::channel();
        mgr.handles.insert(
            i64::MAX,
            SessionHandle {
                code_mode: None,
                id: i64::MAX,
                cmd_tx,
                approvals: Default::default(),
                ask: Arc::new(agent_kernel::tools::registry::AskChannel::new(None)),
                permissions: Arc::new(std::sync::RwLock::new(
                    agent_kernel::permissions::PermissionGate::from_mode_str("default"),
                )),
                agent_mode: Arc::new(std::sync::RwLock::new("build".to_string())),
                thinking_level: Arc::new(std::sync::RwLock::new(None)),
                orch: Arc::default(),
                fast_mode: Arc::default(),
                model: Arc::default(),
                steer_tx: tokio::sync::mpsc::channel(1).0,
                queue: Arc::new(Mutex::new(std::collections::VecDeque::new())),
                cancel: Arc::new(std::sync::atomic::AtomicBool::new(false)),
                background_cancel: Arc::new(std::sync::atomic::AtomicBool::new(false)),
                child_owner: Default::default(),
                lifecycle: Arc::default(),
                shutdown: Arc::new(tokio::sync::Notify::new()),
                preview: String::new(),
                running: false,
                ui,
                bg_jobs: Default::default(),
                bg_restored: Default::default(),
                linked_roots: Default::default(),
                notices: tokio::sync::mpsc::channel(1).0,
            },
        );

        // The edit keeps one provider but renames its only model.
        let cfg: AppConfig = serde_json::from_value(serde_json::json!({
            "active_provider": "devin",
            "providers": {
                "devin": {
                    "kind": "openai_completions",
                    "base_url": "https://example.invalid",
                    "default_model": "devin/swe-3",
                }
            }
        }))
        .unwrap();

        let (notified, live) = mgr.apply_loaded_config(cfg);
        assert!(live >= 1, "the inserted handle is live");
        assert_eq!(notified, live, "every live actor is notified");
        assert_eq!(mgr.provider_name, "devin");
        assert_eq!(mgr.model_name, "devin/swe-3");

        let mut sent = Vec::new();
        while let Ok(cmd) = cmd_rx.try_recv() {
            if let crate::command::UiCommand::ReloadModel = cmd {
                sent.push(());
            }
        }
        // One ReloadModel on this actor's queue — no payload, each actor
        // re-reads the fresh config for its own provider/model.
        assert_eq!(sent.len(), 1);
    }

    /// One `config.toml` writer for the reload tests.
    fn write_config(path: &std::path::Path, provider: &str, model: &str) {
        std::fs::write(
            path,
            format!(
                "active_provider = \"{provider}\"\n\
                 [providers.{provider}]\n\
                 kind = \"openai_completions\"\n\
                 base_url = \"https://example.invalid\"\n\
                 default_model = \"{model}\"\n"
            ),
        )
        .unwrap();
    }

    /// The whole load path: a config file that changed on disk is read once and
    /// applied, and a model the edit removed re-resolves instead of leaving the
    /// session pointed at a dead id.
    #[test]
    fn reload_model_config_reads_the_file_once_and_re_resolves_a_removed_model() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        write_config(&path, "devin", "devin/swe-2");
        // Private config dir: the boot stamp is the mtime of `config_dir`'s
        // `config.toml`, and the shared one can be rewritten by a sibling test
        // within the same mtime tick — the "changed file loads" check then
        // sees an equal stamp and skips the load.
        let paths = AppPaths::new(dir.path().join("config"), dir.path().join("data"), ".husk");
        let (mut mgr, _rx) =
            SessionManager::spawn_at(Some(dir.path().to_path_buf()), paths).unwrap();

        assert!(
            mgr.reload_model_config_from(Some(&path)),
            "changed file loads"
        );
        assert_eq!(
            (mgr.provider_name.as_str(), mgr.model_name.as_str()),
            ("devin", "devin/swe-2")
        );
        assert!(
            !mgr.reload_model_config_from(Some(&path)),
            "unchanged file is not re-read"
        );

        write_config(&path, "other", "other/big");
        // Recreating the file can land on the same mtime — move it forward.
        let f = std::fs::File::options().write(true).open(&path).unwrap();
        f.set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(1))
            .unwrap();
        drop(f);

        assert!(
            mgr.reload_model_config_from(Some(&path)),
            "the rewrite is picked up"
        );
        assert_eq!(
            (mgr.provider_name.as_str(), mgr.model_name.as_str()),
            ("other", "other/big")
        );
    }

    /// A session pinned to a provider that cannot be built must NOT be answered
    /// by a different vendor: the turn fails with the real reason instead.
    #[test]
    fn unbuildable_session_provider_never_falls_back_to_another_vendor() {
        std::env::remove_var("CHOOSE_PROVIDER_MISSING_KEY");
        let mut providers = HashMap::new();
        providers.insert(
            "openai".to_string(),
            agent_llm::ProviderConfig {
                kind: agent_llm::ProviderKind::OpenaiCompat,
                base_url: "https://api.openai.com/v1".into(),
                api_key: "env:CHOOSE_PROVIDER_MISSING_KEY".into(),
                ..Default::default()
            },
        );
        providers.insert(
            "deepseek".to_string(),
            agent_llm::ProviderConfig {
                kind: agent_llm::ProviderKind::OpenaiCompat,
                base_url: "https://api.deepseek.com".into(),
                api_key: "plaintext-deepseek-key".into(),
                ..Default::default()
            },
        );
        let cfg = AppConfig {
            providers,
            ..Default::default()
        };

        let (provider, reason) = choose_session_provider(&cfg, "openai", None, None, FastTier::Off);
        assert_eq!(
            provider.id(),
            "unavailable",
            "must not borrow another vendor"
        );
        let reason = reason.expect("the failure reason must be carried");
        assert!(reason.contains("CHOOSE_PROVIDER_MISSING_KEY"), "{reason}");
    }

    /// A session naming a provider that the config no longer has is reported
    /// as unavailable too, rather than silently adopting a different one.
    #[test]
    fn deleted_session_provider_is_unavailable_not_reassigned() {
        let mut providers = HashMap::new();
        providers.insert(
            "deepseek".to_string(),
            agent_llm::ProviderConfig {
                kind: agent_llm::ProviderKind::OpenaiCompat,
                base_url: "https://api.deepseek.com".into(),
                api_key: "plaintext-deepseek-key".into(),
                ..Default::default()
            },
        );
        let cfg = AppConfig {
            providers,
            ..Default::default()
        };
        let (provider, reason) = choose_session_provider(&cfg, "gone", None, None, FastTier::Off);
        assert_eq!(provider.id(), "unavailable");
        assert!(reason.expect("reason").contains("gone"));
    }

    /// The chain keeps config order, never includes the primary itself (that
    /// would loop), and skips entries that are missing or cannot be built.
    #[test]
    fn fallback_chain_keeps_order_and_skips_primary_and_broken_entries() {
        std::env::remove_var("CHAIN_MISSING_KEY");
        let ok = |key: &str| agent_llm::ProviderConfig {
            kind: agent_llm::ProviderKind::OpenaiCompat,
            base_url: "https://x".into(),
            api_key: key.into(),
            ..Default::default()
        };
        let mut providers = HashMap::new();
        providers.insert("primary".to_string(), ok("plain-primary-key"));
        providers.insert("second".to_string(), ok("plain-second-key"));
        providers.insert("third".to_string(), ok("plain-third-key"));
        providers.insert("broken".to_string(), ok("env:CHAIN_MISSING_KEY"));
        let cfg = AppConfig {
            providers,
            fallback_chain: vec![
                "primary".into(),
                "broken".into(),
                "ghost".into(),
                "third".into(),
                "second".into(),
            ],
            ..Default::default()
        };

        let chain = build_fallback_chain(&cfg, "primary", None, None, FastTier::Off);
        let names: Vec<&str> = chain.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names, vec!["third", "second"]);
    }

    #[test]
    fn model_info_reports_unconfigured_for_an_empty_config() {
        let dir = tempfile::tempdir().unwrap();
        let paths = AppPaths::new(dir.path().join("config"), dir.path().join("data"), ".husk");
        let (mut mgr, _rx) =
            SessionManager::spawn_at(Some(dir.path().to_path_buf()), paths).unwrap();

        let info = mgr.model_info();
        assert!(!info.configured);
        assert_eq!(info.active_model, UNCONFIGURED_MODEL);
        assert_eq!(info.active_provider, UNCONFIGURED_PROVIDER);
        mgr.store.delete_workspace().unwrap();
    }

    #[test]
    fn orphan_attachments_are_pruned_while_referenced_and_recent_files_survive() {
        let ws = tempfile::tempdir().unwrap();
        let paths =
            agent_paths::AppPaths::new(ws.path().join("cfg"), ws.path().join("data"), ".husk");
        let (mgr, _rx) = SessionManager::spawn_at(Some(ws.path().to_path_buf()), paths).unwrap();
        let dir = ws.path().join(".husk/attachments");
        std::fs::create_dir_all(&dir).unwrap();
        let kept_img = dir.join("kept-1111.png");
        let kept_queued = dir.join("queued-2222.txt");
        let orphan = dir.join("orphan-3333.png");
        std::fs::write(&kept_img, b"png").unwrap();
        std::fs::write(&kept_queued, b"txt").unwrap();
        std::fs::write(&orphan, b"old").unwrap();

        // Session 1 references `kept_img` in history and `kept_queued` in queued prompts.
        let mut msg = agent_llm::types::ChatMessage::user("see image");
        msg.images
            .push(agent_llm::types::ImageRef::for_path(kept_img.clone()).unwrap());
        mgr.store.snapshot(mgr.active_id, &[msg]).unwrap();
        let mut meta = mgr.store.meta(mgr.active_id).unwrap();
        meta.queued_prompts.push(format!(
            "<attached-file path=\"{}\">",
            kept_queued.display()
        ));
        mgr.store.upsert_meta(meta).unwrap();

        // With a 1-hour grace window, brand-new orphan files stay untouched (unsent draft safety).
        assert_eq!(
            prune_orphan_attachments(ws.path(), &mgr.store, std::time::Duration::from_secs(3600)),
            0
        );
        assert!(orphan.exists());

        // With zero grace, only the unreferenced orphan is removed; referenced files survive.
        assert_eq!(
            prune_orphan_attachments(ws.path(), &mgr.store, std::time::Duration::ZERO),
            1
        );
        assert!(!orphan.exists());
        assert!(kept_img.exists());
        assert!(kept_queued.exists());
    }

    #[test]
    fn orch_is_session_scoped_and_rejects_stale_targets() {
        use crate::orch::{self, Mode};
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let (mut mgr, _rx) =
            SessionManager::spawn_at(Some(root.clone()), test_paths_with_config()).unwrap();
        let id = mgr.active_id;
        assert_eq!(mgr.model_info().active_orch, Mode::Off);
        assert!(mgr.set_orch(Some(id + 1), root.to_str(), Mode::On).is_err());
        assert!(mgr.set_orch(Some(id), root.to_str(), Mode::On).is_err());
        let mut selected = agent_llm::ModelConfig::default();
        selected.id = "explicit".into();
        let original = mgr.model_info().active_model;
        mgr.provider_cfg
            .providers
            .get_mut("devin")
            .unwrap()
            .models
            .push(selected.into());
        mgr.provider_cfg.orch = Some(orch::tests::policy("devin", "explicit"));
        assert!(mgr.model_info().orch_configured);
        mgr.set_orch(Some(id), root.to_str(), Mode::On).unwrap();
        assert_eq!(orch::read(&mgr.store, id), Mode::On);
        assert_eq!(mgr.model_info().active_orch, Mode::On);
        assert_eq!(mgr.model_info().active_model, original);
        mgr.new_session().unwrap();
        assert_eq!(mgr.model_info().active_orch, Mode::Off);
    }

    #[test]
    fn test_model_info_with_devin_swe2() {
        // `spawn()`/boot resolution reads the global `default_preferences`
        // row, which is machine-local developer state — a dev box saved with
        // thinking=max made the bare assertions read ambient settings instead
        // of the test's own. Pin the winning layer *before* boot: per-workspace
        // prefs outrank global defaults, and the session actor's slots are
        // seeded from them at spawn (`mirror_active_settings` then reports
        // those slots, so writing prefs post-spawn would be too late).
        let dir = tempfile::tempdir().unwrap();
        let canon = dir.path().canonicalize().unwrap();
        let store = agent_store::SessionStore::open(&canon).unwrap();
        store
            .save_prefs(&agent_store::WorkspacePrefs {
                provider: Some("devin".into()),
                model: Some("devin/swe-2".into()),
                thinking_level: Some("medium".into()),
                permission_mode: Some("default".into()),
                ..Default::default()
            })
            .unwrap();

        let (mut mgr, _rx) =
            SessionManager::spawn_at(Some(canon.clone()), test_paths_with_config()).unwrap();

        let info = mgr.model_info();
        assert!(info.configured);
        assert_eq!(info.active_provider, "devin");
        assert_eq!(info.active_model, "devin/swe-2");
        assert_eq!(info.active_thinking_level.as_deref(), Some("medium"));
        assert_eq!(info.active_permission_mode.as_deref(), Some("default"));
        let swe2 = info
            .models
            .iter()
            .find(|m| m.model == "devin/swe-2")
            .expect("swe-2 model found");
        assert!(swe2.reasoning);
        assert_eq!(swe2.available_levels, vec!["off", "medium", "high", "max"]);

        // The store wrote rows under the temp workspace's key — drop them so
        // the shared db isn't left with a dead workspace.
        store.delete_workspace().unwrap();
    }

    #[test]
    fn model_info_clamps_restored_and_stale_thinking_levels() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("workspace");
        std::fs::create_dir_all(&root).unwrap();
        let root = root.canonicalize().unwrap();
        let paths = AppPaths::new(dir.path().join("config"), dir.path().join("data"), ".husk");
        std::fs::create_dir_all(&paths.config_dir).unwrap();
        std::fs::write(
            paths.config_dir.join("config.toml"),
            r#"
active_provider = "test"
active_model = "a"
[providers.test]
type = "openai_compat"
base_url = "https://example.invalid/v1"
api_key = "test"
[[providers.test.models]]
id = "a"
reasoning = true
[providers.test.models.thinking_level_map]
low = "low"
high = "high"
xhigh = "xhigh"
[providers.test.model_overrides.a.thinking_level_map]
xhigh = ""
max = "max"
"#,
        )
        .unwrap();
        let store = agent_store::SessionStore::open(&root).unwrap();
        store
            .save_prefs(&agent_store::WorkspacePrefs {
                provider: Some("test".into()),
                model: Some("a".into()),
                thinking_level: Some("xhigh".into()),
                ..Default::default()
            })
            .unwrap();
        let (mut mgr, _rx) = SessionManager::spawn_at(Some(root), paths).unwrap();
        let info = mgr.model_info();
        let active = info
            .models
            .iter()
            .find(|model| model.provider == "test" && model.model == "a")
            .unwrap();
        assert_eq!(active.available_levels, ["off", "low", "high", "max"]);
        assert_eq!(info.active_thinking_level.as_deref(), Some("low"));
        assert_eq!(
            mgr.active()
                .unwrap()
                .thinking_level
                .read()
                .unwrap()
                .as_deref(),
            Some("low")
        );
        // Model-info can run between a config reload and its actor command.
        *mgr.active().unwrap().thinking_level.write().unwrap() = Some("xhigh".into());
        assert_eq!(
            mgr.model_info().active_thinking_level.as_deref(),
            Some("low")
        );
        store.delete_workspace().unwrap();
    }

    #[test]
    fn test_workspace_prefs_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().to_path_buf();
        {
            let (mut mgr, _rx) =
                SessionManager::spawn_at(Some(path.clone()), test_paths_with_config()).unwrap();
            mgr.set_model("devin".into(), "devin/swe-2".into());
            mgr.set_thinking_level("high".into());
            mgr.set_permission_mode("acceptEdits".into());
        }
        let (mut mgr2, _rx) = SessionManager::spawn_at(Some(path), test_paths()).unwrap();
        assert_eq!(mgr2.provider_name, "devin");
        assert_eq!(mgr2.model_name, "devin/swe-2");
        assert_eq!(mgr2.active_thinking_level.as_deref(), Some("high"));
        assert_eq!(mgr2.permission_mode, "acceptEdits");
        let info = mgr2.model_info();
        assert_eq!(info.active_permission_mode.as_deref(), Some("acceptEdits"));
        assert_eq!(info.active_thinking_level.as_deref(), Some("high"));
    }

    /// A stand-in actor for `model_info` tests.
    fn fake_handle(
        id: i64,
        mode: String,
    ) -> (
        SessionHandle,
        tokio::sync::mpsc::Receiver<crate::command::UiCommand>,
    ) {
        let (cmd_tx, cmd_rx) = tokio::sync::mpsc::channel(4);
        let (ui, _ui_rx) = agent_kernel::channels::UiSink::channel();
        (
            SessionHandle {
                code_mode: None,
                id,
                cmd_tx,
                approvals: Default::default(),
                ask: Arc::new(agent_kernel::tools::registry::AskChannel::new(None)),
                permissions: Arc::new(std::sync::RwLock::new(
                    agent_kernel::permissions::PermissionGate::from_mode_str("default"),
                )),
                agent_mode: Arc::new(std::sync::RwLock::new(mode)),
                thinking_level: Arc::new(std::sync::RwLock::new(None)),
                orch: Arc::default(),
                fast_mode: Arc::default(),
                model: Arc::default(),
                steer_tx: tokio::sync::mpsc::channel(1).0,
                queue: Arc::new(Mutex::new(std::collections::VecDeque::new())),
                cancel: Arc::new(std::sync::atomic::AtomicBool::new(false)),
                background_cancel: Arc::new(std::sync::atomic::AtomicBool::new(false)),
                child_owner: Default::default(),
                lifecycle: Arc::default(),
                shutdown: Arc::new(tokio::sync::Notify::new()),
                preview: String::new(),
                linked_roots: Default::default(),
                notices: tokio::sync::mpsc::channel(1).0,
                running: false,
                ui,
                bg_jobs: Default::default(),
                bg_restored: Default::default(),
            },
            cmd_rx,
        )
    }

    /// `model_info` answers for the ACTIVE session, not for the workspace. The
    /// composer's plan hand-off keys off `active_agent_mode`, and reporting the
    /// manager's workspace-wide default lit the "计划已就绪 / 批准并执行" strip
    /// up in every session that happened to end on an assistant block.
    #[test]
    fn model_info_reports_the_active_sessions_agent_mode() {
        let dir = tempfile::tempdir().unwrap();
        let (mut mgr, _rx) =
            SessionManager::spawn_at(Some(dir.path().to_path_buf()), test_paths()).unwrap();
        mgr.workspace_active = true;

        // Receivers stay alive: a dropped one closes the queue the config
        // reload pushes `ReloadModel` into.
        let mut _live = Vec::new();
        for (id, mode) in [(1, "plan".to_string()), (2, "build".to_string())] {
            let (handle, rx) = fake_handle(id, mode);
            mgr.handles.insert(id, handle);
            _live.push(rx);
        }

        // A stored default for NEW sessions — must not leak into the report.
        mgr.agent_mode = "plan".into();

        mgr.active_id = 2;
        assert_eq!(mgr.model_info().active_agent_mode.as_deref(), Some("build"));
        mgr.active_id = 1;
        assert_eq!(mgr.model_info().active_agent_mode.as_deref(), Some("plan"));
    }

    /// Draft sessions fetch `default_model_info` before any backend session is
    /// created — it must report the workspace default template, never the
    /// outgoing active session's per-session model/mode/orch overrides.
    #[test]
    fn default_model_info_ignores_active_session_overrides() {
        let dir = tempfile::tempdir().unwrap();
        let (mut mgr, _rx) =
            SessionManager::spawn_at(Some(dir.path().to_path_buf()), test_paths()).unwrap();
        mgr.workspace_active = true;
        let pcfg: agent_llm::ProviderConfig = serde_json::from_value(serde_json::json!({
            "kind": "openai_completions",
            "base_url": "https://example.invalid",
            "models": ["default-model"]
        }))
        .unwrap();
        mgr.provider_cfg
            .providers
            .insert("default-provider".into(), pcfg);
        mgr.store
            .update_prefs(|p| {
                p.provider = Some("default-provider".into());
                p.model = Some("default-model".into());
                p.agent_mode = Some("build".into());
            })
            .unwrap();

        let (handle, _rx) = fake_handle(1, "plan".into());
        *handle.model.write().unwrap() = ("custom-provider".into(), "custom-model".into());
        *handle.orch.write().unwrap() = crate::orch::Mode::On;
        mgr.handles.insert(1, handle);
        mgr.active_id = 1;
        mgr.mirror_active_settings();

        let live = mgr.model_info();
        assert_eq!(live.active_provider, "custom-provider");
        assert_eq!(live.active_model, "custom-model");
        assert_eq!(live.active_agent_mode.as_deref(), Some("plan"));
        assert_eq!(live.active_orch, crate::orch::Mode::On);

        let defaults = mgr.default_model_info();
        assert_eq!(defaults.active_provider, "default-provider");
        assert_eq!(defaults.active_model, "default-model");
        assert_eq!(defaults.active_agent_mode.as_deref(), Some("build"));
        assert_eq!(defaults.active_orch, crate::orch::Mode::Off);
        assert_eq!(defaults.active_fast_mode, FastTier::Off);

        // Reading defaults must not disturb the live active session or its mirror.
        assert_eq!(mgr.active_id, 1);
        assert_eq!(mgr.model_info().active_model, "custom-model");
    }

    /// The core regression: switching sessions must re-point the manager's
    /// displayed settings at THAT session's own persisted choice — the
    /// "window B shows window A's model" bug. Two sessions with different
    /// stored models; activating each mirrors its own meta.
    #[test]
    fn switching_sessions_mirrors_each_sessions_own_model() {
        use agent_store::SessionMeta;
        let dir = tempfile::tempdir().unwrap();
        let (mut mgr, _rx) =
            SessionManager::spawn_at(Some(dir.path().to_path_buf()), test_paths()).unwrap();
        mgr.workspace_active = true;

        // Two sessions, each persisted a different model/provider. Handles are
        // fake — `open_session` sees them as already-live and skips respawn.
        for (id, provider, model) in [(1i64, "openai", "gpt-5"), (2i64, "deepseek", "ds-v3")] {
            let meta = SessionMeta {
                id,
                title: format!("s{id}"),
                preview: String::new(),
                updated_at: 0,
                pinned: false,
                usage: None,
                model: Some(model.into()),
                provider: Some(provider.into()),
                permission_mode: Some("default".into()),
                agent_mode: Some("build".into()),
                thinking_level: None,
                queued_prompts: Vec::new(),
                ..Default::default()
            };
            mgr.store.upsert_meta(meta).unwrap();
            let (cmd_tx, _rx) = tokio::sync::mpsc::channel(4);
            let (ui, _ui_rx) = agent_kernel::channels::UiSink::channel();
            mgr.handles.insert(
                id,
                SessionHandle {
                    code_mode: None,
                    id,
                    cmd_tx,
                    approvals: Default::default(),
                    ask: Arc::new(agent_kernel::tools::registry::AskChannel::new(None)),
                    permissions: Arc::new(std::sync::RwLock::new(
                        agent_kernel::permissions::PermissionGate::from_mode_str("default"),
                    )),
                    agent_mode: Arc::new(std::sync::RwLock::new("build".to_string())),
                    thinking_level: Arc::new(std::sync::RwLock::new(None)),
                    orch: Arc::default(),
                    fast_mode: Arc::default(),
                    model: Arc::default(),
                    steer_tx: tokio::sync::mpsc::channel(1).0,
                    queue: Arc::new(Mutex::new(std::collections::VecDeque::new())),
                    cancel: Arc::new(std::sync::atomic::AtomicBool::new(false)),
                    background_cancel: Arc::new(std::sync::atomic::AtomicBool::new(false)),
                    child_owner: Default::default(),
                    lifecycle: Arc::default(),
                    shutdown: Arc::new(tokio::sync::Notify::new()),
                    preview: String::new(),
                    linked_roots: Default::default(),
                    notices: tokio::sync::mpsc::channel(1).0,
                    running: false,
                    ui,
                    bg_jobs: Default::default(),
                    bg_restored: Default::default(),
                },
            );
        }
        mgr.metas = mgr.store.list();

        // Activate session 1 — its model becomes the displayed one.
        mgr.open_session(1).unwrap();
        assert_eq!(mgr.provider_name, "openai");
        assert_eq!(mgr.model_name, "gpt-5");

        // Switch to session 2 — the display must follow IT, not stay on 1's.
        mgr.open_session(2).unwrap();
        assert_eq!(mgr.provider_name, "deepseek");
        assert_eq!(mgr.model_name, "ds-v3");
        let info = mgr.model_info();
        assert_eq!(info.active_provider, "deepseek");
        assert_eq!(info.active_model, "ds-v3");

        // A composer pick lands in the live slot before the actor has drained
        // `SetModel` (it waits behind a running turn), so the meta row still
        // names the old model. `model_info` must already report the pick —
        // reading the meta first is what snapped the picker back for a whole turn.
        *mgr.handles[&2].model.write().unwrap() = ("openai".into(), "gpt-5".into());
        let info = mgr.model_info();
        assert_eq!(info.active_provider, "openai");
        assert_eq!(info.active_model, "gpt-5");
    }

    #[test]
    fn session_failures_keep_the_source_until_the_tombstone_commits() {
        let dir = tempfile::tempdir().unwrap();
        let (mut mgr, _rx) =
            SessionManager::spawn_at(Some(dir.path().to_path_buf()), test_paths()).unwrap();
        let id = mgr.active_id;
        let db = dir.path().join("storage");
        mgr.store = Arc::new(SessionStore::open_at(dir.path(), &db).unwrap());
        let folder = db.join(mgr.store.dir_name().unwrap());
        mgr.store
            .commit_turn(
                &[agent_llm::types::ChatMessage::user("source")],
                SessionMeta {
                    id,
                    ..Default::default()
                },
            )
            .unwrap();
        mgr.store.set_last_active(id).unwrap();
        for invalid in [0, -1, 100] {
            assert!(mgr.open_session(invalid).is_err());
            assert!(mgr.fork_session(invalid).is_err());
            assert!(mgr.delete_session(invalid).is_err());
        }
        // A lock directory blocks writes without contributing a journal id.
        std::fs::create_dir(folder.join("2.lock")).unwrap();
        std::fs::create_dir(folder.join("3.lock")).unwrap();
        assert!(mgr.new_session().is_err());
        assert!(mgr.fork_session(id).is_err());
        assert_eq!(mgr.active_id, id);
        assert_eq!(mgr.store.last_active(), Some(id));
        assert_eq!(mgr.handles.len(), 1);
        std::fs::create_dir(folder.join(format!("{id}.links.json"))).unwrap();
        let warnings = mgr.delete_session(id).unwrap();
        assert_eq!(warnings.len(), 1);
        assert!(mgr.store.is_deleted_checked(id).unwrap());
        assert_eq!(mgr.active_id, 0);
        assert!(!mgr.handles.contains_key(&id));
        assert!(mgr.open_session(id).is_err());
        assert!(mgr.fork_session(id).is_err());
        assert!(mgr.delete_session(id).is_err());
    }

    #[test]
    fn unresolved_code_mode_view_rejects_deletion_without_stopping_actor() {
        let dir = tempfile::tempdir().unwrap();
        let (mut mgr, _rx) =
            SessionManager::spawn_at(Some(dir.path().to_path_buf()), test_paths()).unwrap();
        let id = mgr.active_id;
        mgr.store
            .compare_exchange_execution_view(
                id,
                0,
                &agent_store::ExecutionViewControl {
                    view_id: "pending".into(),
                    revision: 1,
                    phase: agent_store::ExecutionViewPhase::AwaitingDecision,
                    needs_user_decision: true,
                    manifest: None,
                    in_flight_execution: None,
                    recovery_refs: Vec::new(),
                },
                agent_store::ExecutionViewAuthority::Execution,
            )
            .unwrap();
        assert!(mgr
            .delete_session(id)
            .unwrap_err()
            .to_string()
            .contains("Code Mode"));
        assert_eq!(mgr.active_id, id);
        assert!(mgr.handles.contains_key(&id));
        assert!(!mgr.store.is_deleted_checked(id).unwrap());
        let owner = mgr.active().unwrap().child_owner;
        mgr.store.set_pinned(id, true).unwrap();
        mgr.new_session().unwrap();
        mgr.open_session(id).unwrap();
        assert_eq!(mgr.active().unwrap().child_owner, owner);
    }

    #[test]
    fn switching_workspaces_never_discards_the_outgoing_id_in_the_new_store() {
        let a = tempfile::tempdir().unwrap();
        let b = tempfile::tempdir().unwrap();
        let (mut mgr, _rx) =
            SessionManager::spawn_at(Some(a.path().to_path_buf()), test_paths()).unwrap();
        let store = SessionStore::open(&b.path().canonicalize().unwrap()).unwrap();
        for id in [1, 2] {
            store
                .upsert_meta(SessionMeta {
                    id,
                    ..Default::default()
                })
                .unwrap();
        }
        store.set_last_active(2).unwrap();
        mgr.switch_workspace(b.path().into()).unwrap();
        assert_eq!(mgr.active_id, 2);
        assert!(store.meta(1).is_some());
    }

    #[test]
    fn leaving_empty_sessions_preserves_both_pin_scopes() {
        let dir = tempfile::tempdir().unwrap();
        let (mut mgr, _rx) =
            SessionManager::spawn_at(Some(dir.path().to_path_buf()), test_paths()).unwrap();
        let global = mgr.active_id;
        assert!(mgr.store.set_pinned_global(global, true).unwrap());
        mgr.new_session().unwrap();
        let local = mgr.active_id;
        assert_ne!(global, local);
        assert!(mgr.store.set_pinned(local, true).unwrap());
        mgr.open_session(global).unwrap();
        mgr.open_session(local).unwrap();
        assert!(mgr.store.meta(global).unwrap().pinned_global);
        assert!(mgr.store.meta(local).unwrap().pinned);
    }

    /// An empty new session is only a placeholder: leaving it for another
    /// session drops it from the store, so the sidebar never keeps it.
    #[test]
    fn leaving_an_empty_new_session_discards_it() {
        let dir = tempfile::tempdir().unwrap();
        let (mut mgr, _rx) =
            SessionManager::spawn_at(Some(dir.path().to_path_buf()), test_paths()).unwrap();
        let kept = mgr.store.next_id().unwrap();
        mgr.store
            .upsert_meta(agent_store::SessionMeta {
                id: kept,
                title: "used".into(),
                ..Default::default()
            })
            .unwrap();
        mgr.store
            .snapshot(kept, &[agent_llm::types::ChatMessage::user("hello")])
            .unwrap();

        mgr.new_session().unwrap();
        let empty = mgr.active_id;
        assert!(mgr.store.list().iter().any(|m| m.id == empty));

        mgr.open_session(kept).unwrap();
        assert_eq!(mgr.active_id, kept);
        assert!(!mgr.store.list().iter().any(|m| m.id == empty));
        assert!(mgr.store.list().iter().any(|m| m.id == kept));
    }

    /// Pressing 新建会话 again while already in an empty session keeps that
    /// one — no second empty session stacks up behind it.
    #[test]
    fn new_session_twice_keeps_one_empty_session() {
        let dir = tempfile::tempdir().unwrap();
        let (mut mgr, _rx) =
            SessionManager::spawn_at(Some(dir.path().to_path_buf()), test_paths()).unwrap();

        mgr.new_session().unwrap();
        let first = mgr.active_id;
        mgr.new_session().unwrap();
        assert_eq!(mgr.active_id, first);
        assert_eq!(mgr.store.list().len(), 1);
    }

    /// A session with persisted history is never discarded when it is left.
    #[test]
    fn leaving_a_session_with_history_keeps_it() {
        let dir = tempfile::tempdir().unwrap();
        let (mut mgr, _rx) =
            SessionManager::spawn_at(Some(dir.path().to_path_buf()), test_paths()).unwrap();

        mgr.new_session().unwrap();
        let used = mgr.active_id;
        mgr.store
            .snapshot(used, &[agent_llm::types::ChatMessage::user("hello")])
            .unwrap();

        mgr.new_session().unwrap();
        assert_ne!(mgr.active_id, used);
        mgr.open_session(used).unwrap();
        assert!(mgr.store.list().iter().any(|m| m.id == used));
    }

    #[test]
    fn a_stale_default_pair_is_reported_as_the_configured_model() {
        let mut cfg = AppConfig::default();
        cfg.providers.insert(
            "OpenAI".into(),
            serde_json::from_value(serde_json::json!({
                "kind": "openai_responses",
                "base_url": "https://example.invalid",
                "models": [{"id": "gpt-6.1-sol", "name": "GPT 6.1 Sol"}],
            }))
            .unwrap(),
        );

        assert_eq!(
            effective_pair(("OpenAI".into(), UNCONFIGURED_MODEL.into()), &cfg),
            ("OpenAI".to_string(), "gpt-6.1-sol".to_string()),
            "a stale `default` must resolve to the model the config lists"
        );
        // A real pick is left exactly as it was.
        assert_eq!(
            effective_pair(("OpenAI".into(), "gpt-other".into()), &cfg),
            ("OpenAI".to_string(), "gpt-other".to_string())
        );
        // With nothing configured there is nothing to repair to.
        assert_eq!(
            effective_pair(("default".into(), "default".into()), &AppConfig::default()),
            (
                UNCONFIGURED_PROVIDER.to_string(),
                UNCONFIGURED_MODEL.to_string()
            )
        );
    }

    #[test]
    fn a_provider_with_models_never_resolves_to_the_invented_id() {
        let listed = |json: serde_json::Value| {
            serde_json::from_value::<agent_llm::config::ProviderConfig>(json).unwrap()
        };
        let pcfg = listed(serde_json::json!({
            "kind": "openai_responses",
            "base_url": "https://example.invalid",
            "models": [{"id": "gpt-6.1-sol", "name": "GPT 6.1 Sol"}],
        }));

        // No pick, no provider default: the first listed model wins.
        let cfg = AppConfig::default();
        assert_eq!(resolve_model(&cfg, &pcfg), "gpt-6.1-sol");

        // The provider's own default beats the list.
        let with_default = listed(serde_json::json!({
            "kind": "openai_responses",
            "base_url": "https://example.invalid",
            "default_model": "chosen",
            "models": [{"id": "gpt-6.1-sol", "name": "GPT 6.1 Sol"}],
        }));
        assert_eq!(resolve_model(&cfg, &with_default), "chosen");

        // The config's active model wins over both.
        let picked = AppConfig {
            active_model: Some("gpt-x".into()),
            ..Default::default()
        };
        assert_eq!(resolve_model(&picked, &pcfg), "gpt-x");

        // Only a provider naming nothing at all falls back, and that pair is
        // what the UI reports as unconfigured.
        let bare = listed(serde_json::json!({
            "kind": "openai_responses",
            "base_url": "https://example.invalid",
        }));
        assert_eq!(
            resolve_model(&AppConfig::default(), &bare),
            UNCONFIGURED_MODEL
        );
    }

    /// A session that never picked its own settings falls back to the
    /// workspace default on activation — per-session fields are `None` until
    /// the session itself chooses.
    #[test]
    fn a_session_without_settings_falls_back_to_the_workspace_default() {
        use agent_store::SessionMeta;
        let dir = tempfile::tempdir().unwrap();
        let (mut mgr, _rx) =
            SessionManager::spawn_at(Some(dir.path().to_path_buf()), test_paths_with_config())
                .unwrap();
        mgr.workspace_active = true;
        // The workspace default the fresh session should inherit — seeded in
        // the store, where the resolver reads it. Not on the manager's mirror:
        // `open_session` re-resolves the default before using it as a
        // fallback, so a hand-set mirror never acts as one.
        mgr.store
            .save_prefs(&agent_store::WorkspacePrefs {
                provider: Some("devin".into()),
                model: Some("devin/swe-2".into()),
                ..Default::default()
            })
            .unwrap();
        // A stale mirror left by the previously active session must NOT be the
        // fallback — that is the "changed the model in one session and another
        // session changed too" leak.
        mgr.provider_name = "stale-p".into();
        mgr.model_name = "stale-m".into();

        // Session meta with NO per-session choices — every field falls back.
        let meta = SessionMeta {
            id: 7,
            title: "untouched".into(),
            preview: String::new(),
            updated_at: 0,
            pinned: false,
            usage: None,
            model: None,
            provider: None,
            permission_mode: None,
            agent_mode: None,
            thinking_level: None,
            queued_prompts: Vec::new(),
            ..Default::default()
        };
        mgr.store.upsert_meta(meta).unwrap();
        mgr.metas = mgr.store.list();
        let (cmd_tx, _rx) = tokio::sync::mpsc::channel(4);
        let (ui, _ui_rx) = agent_kernel::channels::UiSink::channel();
        mgr.handles.insert(
            7,
            SessionHandle {
                code_mode: None,
                id: 7,
                cmd_tx,
                approvals: Default::default(),
                ask: Arc::new(agent_kernel::tools::registry::AskChannel::new(None)),
                permissions: Arc::new(std::sync::RwLock::new(
                    agent_kernel::permissions::PermissionGate::from_mode_str("auto"),
                )),
                agent_mode: Arc::new(std::sync::RwLock::new("plan".to_string())),
                thinking_level: Arc::new(std::sync::RwLock::new(None)),
                orch: Arc::default(),
                fast_mode: Arc::default(),
                model: Arc::default(),
                steer_tx: tokio::sync::mpsc::channel(1).0,
                queue: Arc::new(Mutex::new(std::collections::VecDeque::new())),
                cancel: Arc::new(std::sync::atomic::AtomicBool::new(false)),
                background_cancel: Arc::new(std::sync::atomic::AtomicBool::new(false)),
                child_owner: Default::default(),
                lifecycle: Arc::default(),
                shutdown: Arc::new(tokio::sync::Notify::new()),
                preview: String::new(),
                running: false,
                ui,
                bg_jobs: Default::default(),
                bg_restored: Default::default(),
                linked_roots: Default::default(),
                notices: tokio::sync::mpsc::channel(1).0,
            },
        );

        mgr.open_session(7).unwrap();
        // Model/provider fall back to the workspace default (meta unset), not
        // to the stale mirror; the live handle's mode/level slots still
        // override where they exist.
        assert_eq!(mgr.provider_name, "devin");
        assert_eq!(mgr.model_name, "devin/swe-2");
        assert_eq!(mgr.permission_mode, "auto");
        assert_eq!(mgr.agent_mode, "plan");
    }

    /// Model selection layers: workspace pair > Agent 偏好 default >
    /// config fallback, with a deleted provider falling through.
    #[test]
    fn resolve_model_pair_layers_workspace_then_settings_then_config() {
        let providers: std::collections::HashMap<String, agent_llm::ProviderConfig> =
            serde_json::from_value(serde_json::json!({
                "a": {"kind": "openai_completions", "base_url": "https://x"},
                "b": {"kind": "openai_completions", "base_url": "https://y"},
            }))
            .unwrap();
        let defaults: crate::prefs::DefaultPreferences =
            serde_json::from_value(serde_json::json!({
                "active_provider": "b",
                "active_model": "b-model",
            }))
            .unwrap();
        let fb = || ("cfg-p".to_string(), "cfg-m".to_string());

        // Workspace pair wins over everything.
        let got = resolve_model_pair(
            &Some("a".into()),
            &Some("a-model".into()),
            Some(&defaults),
            &providers,
            fb(),
        );
        assert_eq!(got, ("a".to_string(), "a-model".to_string()));

        // No workspace pair → the settings-pane default.
        let got = resolve_model_pair(&None, &None, Some(&defaults), &providers, fb());
        assert_eq!(got, ("b".to_string(), "b-model".to_string()));

        // A default pair pointing at a deleted provider falls to config.
        let stale: crate::prefs::DefaultPreferences = serde_json::from_value(serde_json::json!({
            "active_provider": "gone",
            "active_model": "m",
        }))
        .unwrap();
        let got = resolve_model_pair(&None, &None, Some(&stale), &providers, fb());
        assert_eq!(got, ("cfg-p".to_string(), "cfg-m".to_string()));

        // No stored default at all → config.
        let got = resolve_model_pair(&None, &None, None, &providers, fb());
        assert_eq!(got, ("cfg-p".to_string(), "cfg-m".to_string()));
    }

    /// Office mode is workspace-scoped: the office pseudo-workspace is
    /// pinned to `office` regardless of stored prefs, and a stored `office`
    /// value on a regular project degrades to `build` — the mode switch
    /// lives in the sidebar, not the per-session picker.
    #[test]
    fn office_workspace_pins_agent_mode_to_office() {
        let office = crate::office::office_root().unwrap();
        assert_eq!(resolve_agent_mode(&office, &None, None), "office");

        let dir = tempfile::tempdir().unwrap();
        assert_eq!(
            resolve_agent_mode(dir.path(), &Some("office".to_string()), None),
            "build"
        );
        assert_eq!(
            resolve_agent_mode(dir.path(), &Some("plan".to_string()), None),
            "plan"
        );
    }

    /// Office carries no workspace preference layer. Every office session
    /// shares one root, so a model pinned there by an earlier office session
    /// used to outrank the Agent 偏好 default — the next new office session
    /// silently kept the stale model instead of the configured default.
    #[test]
    fn office_workspace_ignores_a_pinned_model() {
        let pinned = agent_store::WorkspacePrefs {
            provider: Some("a".into()),
            model: Some("a-model".into()),
            thinking_level: Some("max".into()),
            permission_mode: Some("bypassPermissions".into()),
            agent_mode: Some("plan".into()),
            ..Default::default()
        };

        // A real project keeps its pin.
        let dir = tempfile::tempdir().unwrap();
        let kept = workspace_layer(dir.path(), &pinned);
        assert_eq!(kept.provider.as_deref(), Some("a"));
        assert_eq!(kept.model.as_deref(), Some("a-model"));
        assert_eq!(kept.thinking_level.as_deref(), Some("max"));

        // Office drops it entirely, so the Agent 偏好 defaults layer wins.
        let office = crate::office::office_root().unwrap();
        let dropped = workspace_layer(&office, &pinned);
        assert_eq!(dropped.provider, None);
        assert_eq!(dropped.model, None);
        assert_eq!(dropped.thinking_level, None);
        assert_eq!(dropped.permission_mode, None);
        assert_eq!(dropped.agent_mode, None);
    }

    /// Saving a default must not touch the session in front, and saving an
    /// unrelated row must not overwrite the saved defaults with the active
    /// session's mirror — the "I set 自动 and it keeps wandering off" bug.
    #[test]
    fn default_prefs_are_independent_of_the_active_session() {
        let dir = tempfile::tempdir().unwrap();
        let (mut mgr, _rx) =
            SessionManager::spawn_at(Some(dir.path().to_path_buf()), test_paths()).unwrap();
        let saved = crate::prefs::try_load_default_preferences();
        // A workspace pin the new default has to displace.
        mgr.store
            .save_prefs(&agent_store::WorkspacePrefs {
                permission_mode: Some("bypassPermissions".into()),
                model: Some("kept".into()),
                ..Default::default()
            })
            .unwrap();
        // The active session's mirror.
        mgr.permission_mode = "bypassPermissions".into();
        mgr.agent_mode = "plan".into();

        mgr.set_default_prefs(
            Some("acceptEdits".into()),
            None,
            None,
            None,
            None,
            None,
            None,
        )
        .unwrap();
        // The live display is the session's, not the new default.
        assert_eq!(mgr.permission_mode, "bypassPermissions");
        assert_eq!(mgr.agent_mode, "plan");
        let stored = crate::prefs::try_load_default_preferences().unwrap();
        assert_eq!(stored.permission_mode, "acceptEdits");
        // The re-defaulted field's pin is dropped; untouched pins stay.
        let ws = mgr.store.load_prefs();
        assert_eq!(ws.permission_mode, None);
        assert_eq!(ws.model.as_deref(), Some("kept"));

        // An unrelated save keeps the stored default, not the mirror.
        mgr.set_memory_prefs(None, None).unwrap();
        let stored = crate::prefs::try_load_default_preferences().unwrap();
        assert_eq!(stored.permission_mode, "acceptEdits");
        assert_ne!(stored.agent_mode, "plan");
        assert_eq!(mgr.default_prefs().0, "acceptEdits");

        if let Some(p) = saved {
            let _ = crate::prefs::save_default_preferences(&p);
        }
        mgr.store.delete_workspace().unwrap();
    }

    /// A composer change pins only the field it changed — picking a model
    /// must not freeze the mirrored permission / mode / level into the
    /// workspace, which would re-pin what `set_default_prefs` just cleared.
    #[test]
    fn composer_setters_pin_only_their_own_field() {
        let dir = tempfile::tempdir().unwrap();
        let (mut mgr, _rx) =
            SessionManager::spawn_at(Some(dir.path().to_path_buf()), test_paths()).unwrap();
        mgr.store
            .save_prefs(&agent_store::WorkspacePrefs::default())
            .unwrap();
        mgr.permission_mode = "bypassPermissions".into();
        mgr.active_thinking_level = Some("max".into());

        mgr.set_model("p".into(), "m".into());
        let ws = mgr.store.load_prefs();
        assert_eq!(ws.provider.as_deref(), Some("p"));
        assert_eq!(ws.model.as_deref(), Some("m"));
        assert_eq!(ws.permission_mode, None);
        assert_eq!(ws.thinking_level, None);
        assert_eq!(ws.agent_mode, None);

        mgr.set_thinking_level("high".into());
        let ws = mgr.store.load_prefs();
        assert_eq!(ws.thinking_level.as_deref(), Some("high"));
        assert_eq!(ws.model.as_deref(), Some("m"));
        assert_eq!(ws.permission_mode, None);
        mgr.store.delete_workspace().unwrap();
    }

    #[test]
    fn compaction_fork_retains_the_transcript_and_its_request_boundary() {
        use agent_llm::types::ChatMessage;
        let dir = tempfile::tempdir().unwrap();
        let (mut mgr, _rx) =
            SessionManager::spawn_at(Some(dir.path().to_path_buf()), test_paths()).unwrap();
        mgr.new_session().unwrap();
        let source = mgr.active_id;
        let history = vec![
            ChatMessage::system("fixed"),
            ChatMessage::user("original task"),
            ChatMessage::assistant("earlier result"),
            ChatMessage::compacted_memory("earlier summary"),
            ChatMessage::user("latest task"),
            ChatMessage::compaction(900, 100, 2, true),
        ];
        mgr.store.snapshot(source, &history).unwrap();
        let fork = mgr.fork_session(source).unwrap();
        assert_ne!(fork, source);
        let copy = mgr.store.load_history(fork).unwrap();
        assert_eq!(copy, history);
        assert_eq!(
            agent_kernel::compaction::model_history(&copy),
            [history[0].clone(), history[3].clone(), history[4].clone()]
        );
    }

    /// The export keeps the conversation and drops what the model saw but
    /// the user never did (the system prompt, hidden nudges).
    #[test]
    fn markdown_export_renders_turns_and_skips_hidden_rows() {
        use agent_llm::types::{ChatMessage, NoticeKind, Role};
        let mut hidden = ChatMessage::user("nudge");
        hidden.notice = Some(NoticeKind::Hidden);
        let mut tool = ChatMessage::assistant("");
        tool.tool_calls = Some(vec![agent_llm::types::ToolCall {
            id: "c1".into(),
            name: "bash".into(),
            arguments: "{\"cmd\":\"ls\"}".into(),
        }]);
        let mut result = ChatMessage::assistant("a.txt");
        result.role = Role::Tool;
        let md = session_markdown(
            "标题",
            3,
            &[
                ChatMessage::system("SYSTEM PROMPT"),
                ChatMessage::user("你好"),
                ChatMessage::compacted_memory("private summary"),
                ChatMessage::compaction(900, 100, 3, true),
                hidden,
                tool,
                result,
                ChatMessage::assistant("完成"),
            ],
        );
        assert!(md.starts_with("# 标题\n\n> 会话 ID: 3"));
        assert!(md.contains("## 用户\n\n你好"));
        assert!(md.contains("`bash`") && md.contains("{\"cmd\":\"ls\"}"));
        assert!(md.contains("a.txt"));
        assert!(md.contains("## 助手\n\n完成"));
        assert!(!md.contains("SYSTEM PROMPT") && !md.contains("nudge"));
        assert!(!md.contains("private summary") && !md.contains("before_tokens"));
    }

    /// The「默认进入」preference picks the boot workspace: 工作 opens the
    /// office pseudo-workspace, 编程 the most recent real project (office
    /// skipped — boot records it as the newest recent, so taking the head
    /// verbatim would ignore the setting), 上次使用 the MRU head as-is.
    #[test]
    fn default_workspace_mode_picks_the_boot_root() {
        let recent = |path: &std::path::Path| crate::prefs::RecentWorkspace {
            path: path.to_path_buf(),
            name: "p".into(),
            last_opened: 0,
        };
        let office = crate::office::office_root().unwrap();
        // The real app creates this lazily on the first office switch; the
        // canonicalising boot path needs it to exist to keep the entry.
        std::fs::create_dir_all(&office).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().join("proj");
        std::fs::create_dir(&project).unwrap();
        // MRU head is the office workspace — what a previous 工作 boot leaves.
        let recents = vec![recent(&office), recent(&project)];

        let prefs = |mode: &str| -> crate::prefs::DefaultPreferences {
            serde_json::from_value(serde_json::json!({ "default_workspace_mode": mode })).unwrap()
        };

        // 工作 boots into office — recents don't matter.
        assert_eq!(
            boot_workspace(Some(&prefs("office")), &[]),
            Some(office.clone())
        );
        // 编程 skips the office head for the real project below it.
        assert_eq!(
            boot_workspace(Some(&prefs("build")), &recents),
            Some(project.clone())
        );
        // 上次使用 (default) resumes whatever was open — office included.
        assert_eq!(
            boot_workspace(Some(&prefs("last")), &recents),
            Some(office.clone())
        );
        // An untouched install stores nothing: same as 上次使用.
        assert_eq!(boot_workspace(None, &recents), Some(office));
        // Removing the last project can leave the built-in office entry behind.
        assert_eq!(boot_workspace(None, &recents[..1]), None);
        assert_eq!(boot_workspace(Some(&prefs("last")), &recents[..1]), None);
        std::fs::remove_dir(&project).unwrap();
        assert_eq!(boot_workspace(None, &recents), None);
        // Nothing to open → empty state.
        assert_eq!(boot_workspace(None, &[]), None);
        assert_eq!(boot_workspace(Some(&prefs("build")), &[]), None);
    }

    /// `build` reads the rows from the store and overlays the live actor state
    /// the snapshot carried out of the manager.
    #[test]
    fn the_projects_snapshot_builds_rows_with_the_live_overlay() {
        let dir = tempfile::tempdir().unwrap();
        let store =
            Arc::new(SessionStore::open_at(dir.path(), &dir.path().join("conversations")).unwrap());
        let mut meta = SessionMeta {
            id: 1,
            title: "t".into(),
            ..Default::default()
        };
        meta.updated_at = 1;
        store.upsert_meta(meta).unwrap();
        let snapshot = ProjectsSnapshot {
            projects: vec![SnapshotProject {
                root: "r".into(),
                name: "r".into(),
                last_opened: 0,
                current: true,
                office: false,
                store: StoreRef::Open(store),
                live: HashMap::from([(1, ("live".to_string(), true))]),
                active_id: 1,
            }],
        };
        let tree = snapshot.build();
        let row = &tree[0].sessions[0];
        assert_eq!(row.preview, "live");
        assert!(row.running && row.active);
    }

    #[test]
    fn the_sidebar_source_preserves_office_and_parked_overlays_without_listing() {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(SessionStore::open_at(dir.path(), &dir.path().join("rows")).unwrap());
        let meta = SessionMeta {
            id: 1,
            title: "persisted".into(),
            ..Default::default()
        };
        store.upsert_meta(meta.clone()).unwrap();
        let snapshot = ProjectsSnapshot {
            projects: vec![SnapshotProject {
                root: "office".into(),
                name: "办公".into(),
                last_opened: 0,
                current: false,
                office: true,
                store: StoreRef::Open(store),
                live: HashMap::from([(1, ("parked preview".into(), true))]),
                active_id: 0,
            }],
        };
        let sources = snapshot.sidebar_sources();
        assert!(sources[0].project.office);
        assert!(sources[0].project.sessions.is_empty());
        let row = sources[0].row(meta);
        assert_eq!(row.preview, "parked preview");
        assert!(row.running && !row.active);
    }

    #[test]
    fn sidebar_projection_limits_unicode_text_but_preserves_store_and_full_build() {
        for text in [
            "long English title ".repeat(100),
            "中文会话".repeat(300),
            "🙂🦀".repeat(700),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let store =
                Arc::new(SessionStore::open_at(dir.path(), &dir.path().join("rows")).unwrap());
            store
                .upsert_meta(SessionMeta {
                    id: 1,
                    title: text.clone(),
                    preview: text.clone(),
                    ..Default::default()
                })
                .unwrap();
            let snapshot = |live: bool| ProjectsSnapshot {
                projects: vec![SnapshotProject {
                    root: "r".into(),
                    name: "r".into(),
                    last_opened: 0,
                    current: true,
                    office: false,
                    store: StoreRef::Open(store.clone()),
                    active_id: 1,
                    live: if live {
                        HashMap::from([(1, (text.clone(), true))])
                    } else {
                        HashMap::new()
                    },
                }],
            };
            let expected: String = text.chars().take(512).collect();
            for live in [false, true] {
                let sources = snapshot(live).sidebar_sources();
                let projected = sources[0].row(store.meta(1).unwrap());
                assert_eq!(projected.title, expected);
                assert_eq!(projected.preview, expected);
                assert!(sources[0]
                    .live
                    .values()
                    .all(|(preview, _)| preview.chars().count() <= 512));
                let full = snapshot(live).build();
                assert_eq!(full[0].sessions[0].title, text);
                assert_eq!(full[0].sessions[0].preview, text);
            }
            assert_eq!(store.meta(1).unwrap().title, text);
            assert_eq!(store.list()[0].preview, text);
        }
    }

    /// A record from a previous run cannot claim a job is still going: the
    /// process that ran it is gone, so the sidebar shows it as interrupted.
    #[test]
    fn a_saved_running_job_reads_as_interrupted() {
        let saved = serde_json::json!([
            {"id": "bg-1", "command": "sleep 30", "state": {"kind": "running"}},
            {"id": "bg-2", "command": "echo hi", "state": {"kind": "paused"}},
            {"id": "bg-3", "command": "true",
             "state": {"kind": "done", "label": "exited(0)", "code": 0, "reason": "exited"}},
        ]);
        let shown = crate::session::restored_bg_jobs(saved);
        assert_eq!(shown[0]["state"]["kind"], "done");
        assert_eq!(shown[0]["state"]["label"], "应用已退出");
        assert_eq!(shown[0]["state"]["reason"], "error");
        assert_eq!(shown[1]["state"]["kind"], "done");
        // An ending that happened before the restart is left alone.
        assert_eq!(shown[2]["state"]["label"], "exited(0)");
        assert_eq!(shown[2]["state"]["reason"], "exited");
        // Nothing behind these entries has a process: the pane must not offer
        // controls or a log tail it cannot honour.
        for job in &shown {
            assert_eq!(job["restored"], true, "{job}");
        }
    }

    /// A restored id cannot collide with the new process's `bg-1`, and an entry
    /// restored once keeps its id through every later restart — or the pane's
    /// remove would hit the wrong row.
    #[test]
    fn restored_ids_are_unique_and_stable() {
        let saved = serde_json::json!([
            {"id": "bg-1", "command": "a", "started_at_ms": 7, "state": {"kind": "running"}},
        ]);
        let once = crate::session::restored_bg_jobs(saved);
        assert_eq!(once[0]["id"], "bg-1@7");
        let twice = crate::session::restored_bg_jobs(serde_json::Value::Array(once.clone()));
        assert_eq!(twice, once);
    }

    /// The record keeps the most recent entries only.
    #[test]
    fn a_restored_record_is_capped_to_the_newest() {
        let saved: Vec<serde_json::Value> = (0..80)
            .map(|i| serde_json::json!({"id": format!("bg-{i}"), "started_at_ms": i}))
            .collect();
        let kept = crate::session::restored_bg_jobs(serde_json::Value::Array(saved));
        assert_eq!(kept.len(), 50);
        assert_eq!(kept.last().unwrap()["id"], "bg-79@79");
    }

    #[test]
    fn renamed_and_archived_empty_sessions_are_not_discardable() {
        let dir = tempfile::tempdir().unwrap();
        let (mut mgr, _rx) =
            SessionManager::spawn_at(Some(dir.path().to_path_buf()), test_paths()).unwrap();
        let renamed_id = mgr.active_id;
        assert!(mgr.is_discardable(renamed_id));
        mgr.store.rename(renamed_id, "我的新会话").unwrap();
        assert!(
            !mgr.is_discardable(renamed_id),
            "renamed empty session must not be discarded or block +New"
        );
        mgr.new_session().unwrap();
        let archived_id = mgr.active_id;
        assert_ne!(archived_id, renamed_id);
        mgr.store.set_archived(archived_id, true).unwrap();
        assert!(
            !mgr.is_discardable(archived_id),
            "archived empty session must not be discarded or block +New"
        );
        mgr.new_session().unwrap();
        assert_ne!(mgr.active_id, archived_id);
        assert!(mgr.store.meta(renamed_id).is_some());
        assert!(mgr.store.meta(archived_id).is_some());
    }

    #[test]
    fn switch_workspace_skips_archived_last_active_session() {
        let dir = tempfile::tempdir().unwrap();
        let (mut mgr, _rx) =
            SessionManager::spawn_at(Some(dir.path().to_path_buf()), test_paths()).unwrap();
        let kept = mgr.active_id;
        mgr.store
            .snapshot(kept, &[agent_llm::types::ChatMessage::user("keep")])
            .unwrap();
        mgr.new_session().unwrap();
        let archived = mgr.active_id;
        mgr.store
            .snapshot(archived, &[agent_llm::types::ChatMessage::user("old")])
            .unwrap();
        mgr.store.set_archived(archived, true).unwrap();
        mgr.store.set_last_active(archived).unwrap();

        mgr.switch_workspace(dir.path().to_path_buf()).unwrap();
        assert_eq!(mgr.active_id, kept);
    }

    #[test]
    fn leave_office_parks_live_sessions_and_clears_selection() {
        let dir = tempfile::tempdir().unwrap();
        let (mut mgr, _rx) =
            SessionManager::spawn_at(Some(dir.path().to_path_buf()), test_paths()).unwrap();
        assert!(mgr.leave_office().is_err());
        // Keep the test store isolated while exercising the office identity.
        let office = crate::office::office_root().unwrap();
        mgr.workspace_root = office.clone();
        let id = mgr.active_id;
        mgr.store
            .snapshot(id, &[agent_llm::types::ChatMessage::user("keep")])
            .unwrap();
        mgr.leave_office().unwrap();
        assert!(!mgr.workspace_active);
        assert!(mgr.workspace_root.as_os_str().is_empty());
        assert_eq!(mgr.active_id, 0);
        assert!(mgr.active_store().is_none());
        assert!(mgr.parked[office.to_string_lossy().as_ref()].contains_key(&id));
    }

    #[test]
    fn remove_workspace_discards_an_empty_active_session() {
        let dir = tempfile::tempdir().unwrap();
        let (mut mgr, _rx) =
            SessionManager::spawn_at(Some(dir.path().to_path_buf()), test_paths()).unwrap();
        let empty = mgr.active_id;
        assert!(mgr.is_discardable(empty));
        let root = mgr.workspace_root.to_string_lossy().into_owned();
        let store = mgr.store.clone();
        assert!(mgr.remove_workspace(&root));
        assert!(store.meta(empty).is_none());
    }

    #[test]
    fn delete_session_skips_archived_sessions_when_switching_away() {
        let dir = tempfile::tempdir().unwrap();
        let (mut mgr, _rx) =
            SessionManager::spawn_at(Some(dir.path().to_path_buf()), test_paths()).unwrap();
        let first = mgr.active_id;
        mgr.store
            .snapshot(first, &[agent_llm::types::ChatMessage::user("first")])
            .unwrap();
        mgr.new_session().unwrap();
        let archived = mgr.active_id;
        mgr.store
            .snapshot(archived, &[agent_llm::types::ChatMessage::user("archived")])
            .unwrap();
        mgr.store.set_archived(archived, true).unwrap();
        mgr.new_session().unwrap();
        let deleting = mgr.active_id;
        mgr.store
            .snapshot(deleting, &[agent_llm::types::ChatMessage::user("deleting")])
            .unwrap();

        mgr.delete_session(deleting).unwrap();
        assert_eq!(mgr.active_id, first);
    }
}

#[cfg(test)]
#[path = "session_manager_fast_mode_tests.rs"]
mod fast_mode_tests;

#[cfg(all(test, unix))]
mod plugin_tests;
