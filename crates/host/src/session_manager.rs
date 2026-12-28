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
use crate::session::{Lifecycle, ResumeHistory, SessionActor, SessionConfig};
use agent_ipc::UiEvent;
use agent_kernel::channels::{UiSink, UiStatsSnapshot};
use agent_paths::AppPaths;
use husk_llm::{AppConfig, FastTier, ProviderFactory};
use husk_store::{SessionMeta, SessionStore};
use serde::{Deserialize, Serialize};

mod assembly;
mod dispatch;
mod history;
mod models;
mod plugins;
mod preferences;
mod selection;
mod views;
mod workspaces;

pub use dispatch::Controlled;
pub(crate) use views::connectors::{Binding, Connectors};
pub use views::{Frozen, SessionView, WorkspaceCore};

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
    pub cost: Option<husk_llm::ModelCost>,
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
    /// The built-in office pseudo-workspace (`~/.husk/data/office`)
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
    compact_at: Arc<std::sync::RwLock<f32>>,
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
        let permit = handle
            .cmd_tx
            .try_reserve()
            .map_err(|e| format!("execution control could not be queued: {e}"))?;
        if matches!(
            request.action,
            crate::code_mode::HostExecutionAction::Status
        ) {
            handle.lifecycle.queue_status();
        }
        permit.send(crate::command::UiCommand::Internal(
            crate::command::Internal::HostExecution(request),
        ));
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
        crate::links::hub_for(std::path::Path::new(root))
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
    pub fn sidebar_seed_for(&self, selected: i64) -> SidebarSeed {
        let mut seed = self.sidebar_seed();
        seed.active_id = selected;
        seed
    }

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
            names.insert(husk_store::workspace_key(&w.path), w.name.clone());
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
                .and_then(|r| names.get(&husk_store::workspace_key(r)).cloned())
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
    pub fn store_history(&self, id: i64) -> Option<Vec<husk_llm::types::ChatMessage>> {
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
    ) -> std::io::Result<(Vec<husk_llm::types::ChatMessage>, usize, usize, usize)> {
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
        Self::display_view(store, id, before, count, None)
    }

    pub fn display_view(
        store: &SessionStore,
        id: i64,
        before: Option<usize>,
        count: usize,
        local: Option<&[husk_llm::ChatMessage]>,
    ) -> std::io::Result<(Vec<serde_json::Value>, usize, usize, usize, String)> {
        let snapshot = match local {
            Some(history) => SessionStore::display_local(history, before, count)?,
            None => store.display_snapshot(id, before, count)?,
        };
        Self::render_snapshot(store, id, snapshot)
    }

    fn render_snapshot(
        store: &SessionStore,
        id: i64,
        snapshot: husk_store::HistoryPageSnapshot,
    ) -> std::io::Result<(Vec<serde_json::Value>, usize, usize, usize, String)> {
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
        let skipped_turns = history::trim_display(&rows, &mut page)?;
        Ok((
            page,
            snapshot.total,
            snapshot.turns,
            snapshot.turn_offset + skipped_turns,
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
    #[cfg(test)]
    fn submit_queue(&self, cmd: crate::command::UiCommand) -> Result<(), String> {
        let handle = self
            .active()
            .filter(|h| self.workspace_active && h.id > 0 && h.id == self.active_id)
            .ok_or("no active session")?;
        self.prepare_queue_edit(handle, cmd)?()
    }

    /// Reserve the actor while the journal is being updated. An edit must
    /// not pin the workspace lock needed by cancel, approvals and revocation.
    fn prepare_queue_edit(
        &self,
        handle: &SessionHandle,
        cmd: crate::command::UiCommand,
    ) -> Result<impl FnOnce() -> Result<(), String> + 'static, String> {
        use crate::command::UiCommand;
        use crate::session::{commit_queue, QueueChange};
        let change = match cmd {
            UiCommand::Enqueue { text } => QueueChange::Append(text),
            UiCommand::SetQueued { expected, items } => QueueChange::Replace {
                expected,
                items,
                revision: None,
            },
            UiCommand::SetQueuedAt {
                expected,
                items,
                revision,
            } => QueueChange::Replace {
                expected,
                items,
                revision: Some(revision),
            },
            _ => return Err("expected a queue command".into()),
        };
        let permit = handle
            .cmd_tx
            .clone()
            .try_reserve_owned()
            .map_err(|e| e.to_string())?;
        let store = self.store.clone();
        let (queue, id, ui) = (handle.queue.clone(), handle.id, handle.ui.clone());
        Ok(move || {
            let wake = matches!(change, QueueChange::Append(_));
            commit_queue(&queue, Some(&store), id, &ui, change, None)?;
            if wake {
                permit.send(UiCommand::Internal(crate::command::Internal::DrainQueue));
            }
            Ok(())
        })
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
}

/// A readable transcript: user/assistant turns as sections, tool calls and
/// results as fenced blocks. Hidden/system rows (the kernel prompt, injected
/// nudges, compaction bookkeeping) are not part of the conversation and are
/// left out; error notices stay, since they explain gaps in the transcript.
fn session_markdown(title: &str, id: i64, history: &[husk_llm::types::ChatMessage]) -> String {
    use husk_llm::types::{NoticeKind, Role};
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
    prefs: &husk_store::WorkspacePrefs,
) -> husk_store::WorkspacePrefs {
    if crate::office::is_office_root(root) {
        husk_store::WorkspacePrefs::default()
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
    providers: &std::collections::HashMap<String, husk_llm::ProviderConfig>,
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
    observer: Option<&Arc<husk_llm::UsageObserver>>,
    conversation: Option<&str>,
    fast_mode: FastTier,
) -> Vec<(String, Arc<dyn husk_llm::LlmProvider>)> {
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
    observer: Option<&Arc<husk_llm::UsageObserver>>,
    conversation: Option<&str>,
    fast_mode: FastTier,
) -> (Arc<dyn husk_llm::LlmProvider>, Option<String>) {
    let Some(pcfg) = cfg.providers.get(session_provider) else {
        let reason = format!("provider `{session_provider}` is not in the config");
        return (
            Arc::new(husk_llm::UnavailableProvider::new(reason.clone())),
            Some(reason),
        );
    };
    match ProviderFactory::build_with_fast_mode(pcfg, observer.cloned(), conversation, fast_mode) {
        Ok(p) => (p, None),
        Err(e) => {
            let reason = format!("provider `{session_provider}`: {e}");
            (
                Arc::new(husk_llm::UnavailableProvider::new(reason.clone())),
                Some(reason),
            )
        }
    }
}

/// Provider label used when configuration cannot construct a provider.
const UNCONFIGURED_PROVIDER: &str = "no provider configured";

/// Placeholder model id used when configuration declares no model.
pub(crate) const UNCONFIGURED_MODEL: &str = "default";

fn resolve_provider(cfg: &AppConfig) -> (Arc<dyn husk_llm::LlmProvider>, String, String) {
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
        Arc::new(husk_llm::provider::UnconfiguredProvider),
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
fn resolve_model(cfg: &AppConfig, pcfg: &husk_llm::config::ProviderConfig) -> String {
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

/// Reclaim only content-addressed files staged by this layout, after a grace
/// period. Pre-existing project files can belong to another history store.
pub(crate) fn prune_orphan_attachments(
    workspace_root: &std::path::Path,
    store: &SessionStore,
    grace: std::time::Duration,
) -> usize {
    let Ok(ws_canon) = workspace_root.canonicalize() else {
        return 0;
    };
    let husk_dir = ws_canon.join(crate::profile::workspace_dir_name());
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
    if dir_canon != dir || !dir_canon.is_dir() {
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
        if name.starts_with('.') || husk_private_fs::profile::staged_hash(&name).is_none() {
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
        if !text.contains("-husk") {
            return;
        }
        for (name, _) in candidates {
            if !referenced.contains(name) && text.contains(name.as_str()) {
                referenced.insert(name.clone());
            }
        }
    };

    let names: std::collections::HashSet<_> =
        candidates.iter().map(|(name, _)| name.as_str()).collect();
    for meta in store.list() {
        for prompt in &meta.queued_prompts {
            mark_in_text(prompt, &candidates, &mut referenced);
        }
        if referenced.len() == candidates.len() {
            break;
        }
        let Ok(history) = store.load_history_checked(meta.id) else {
            return 0;
        };
        if let Some(history) = history {
            for msg in &history {
                for img in &msg.images {
                    if let Some(name) = img.path.file_name().and_then(|n| n.to_str()) {
                        if names.contains(name) {
                            referenced.insert(name.to_string());
                        }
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
        if referenced.contains(&name) {
            continue;
        }
        use std::io::Read as _;
        let Ok(file) = husk_private_fs::read_file(&path) else {
            continue;
        };
        let mut data = Vec::new();
        if file
            .take(20 * 1024 * 1024 + 1)
            .read_to_end(&mut data)
            .is_ok()
            && data.len() <= 20 * 1024 * 1024
            && husk_private_fs::profile::staged_hash(&name)
                == Some(xxhash_rust::xxh3::xxh3_64(&data))
            && std::fs::remove_file(&path).is_ok()
        {
            removed += 1;
        }
    }
    removed
}

#[cfg(test)]
mod tests;

#[cfg(test)]
#[path = "session_manager_fast_mode_tests.rs"]
mod fast_mode_tests;

#[cfg(all(test, unix))]
mod plugin_tests;
