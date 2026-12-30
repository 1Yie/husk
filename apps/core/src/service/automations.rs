//! Profile-level storage and single-owner scheduler for unattended automated
//! tasks. Task definitions live in `<data_dir>/automations/tasks.json` and the
//! append-only ledger lives in `runs.jsonl`, so workspace retirement never
//! loses schedule state and restarts never replay interrupted work.

use super::{shell, Service};
use husk_host::{
    automations::{
        evaluate_due, next_run_after, scheduled_run_id, system_timezone, validate_task,
        AutomationRun, AutomationTask, DueDecision, MisfirePolicy, RunStatus, RunTrigger,
        ScheduleKind, DEFAULT_MAX_FAILURES, DEFAULT_PERMISSION_MODE, DEFAULT_TIMEOUT_SECS,
    },
    command::UiCommand,
};
use husk_ipc::managed;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::{HashMap, HashSet},
    fs::{self, OpenOptions},
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const TASKS_FILE: &str = "tasks.json";
const RUNS_FILE: &str = "runs.jsonl";
const MAX_STORED_RUNS: usize = 300;
const RUNS_COMPACT_THRESHOLD: usize = 600;
const STORE_VERSION: u32 = 1;

#[derive(Serialize, Deserialize)]
struct TasksFile {
    version: u32,
    tasks: Vec<AutomationTask>,
}

struct ActiveRun {
    id: String,
    stop: tokio::sync::watch::Sender<bool>,
}

struct State {
    tasks: Vec<AutomationTask>,
    /// Newest-last in memory; `runs()` reverses for display.
    runs: Vec<AutomationRun>,
    run_ids: HashSet<String>,
    /// Tasks currently executing inside this Core generation.
    running: HashMap<String, ActiveRun>,
    load_error: Option<String>,
    /// Total raw lines appended to `runs.jsonl` since last compaction.
    run_lines: usize,
}

pub(super) struct Manager {
    dir: PathBuf,
    enabled: bool,
    state: Mutex<State>,
}

fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

fn new_id(prefix: &str) -> Result<String, String> {
    let mut raw = [0u8; 8];
    getrandom::fill(&mut raw).map_err(|_| "无法生成任务编号".to_owned())?;
    let hex = raw.iter().map(|b| format!("{b:02x}")).collect::<String>();
    Ok(format!("{prefix}_{hex}"))
}

fn atomic_write_json(path: &Path, value: &impl Serialize) -> Result<(), String> {
    let parent = path.parent().ok_or_else(|| "无效的存储路径".to_owned())?;
    fs::create_dir_all(parent).map_err(|e| format!("创建自动化目录失败：{e}"))?;
    let mut tmp =
        tempfile::NamedTempFile::new_in(parent).map_err(|e| format!("创建临时文件失败：{e}"))?;
    serde_json::to_writer_pretty(tmp.as_file_mut(), value)
        .map_err(|e| format!("序列化任务失败：{e}"))?;
    tmp.as_file()
        .sync_all()
        .map_err(|e| format!("同步任务文件失败：{e}"))?;
    tmp.persist(path)
        .map_err(|e| format!("保存任务文件失败：{}", e.error))?;
    Ok(())
}

fn append_run(dir: &Path, run: &AutomationRun) -> Result<(), String> {
    fs::create_dir_all(dir).map_err(|e| format!("创建自动化目录失败：{e}"))?;
    let path = dir.join(RUNS_FILE);
    let mut line = serde_json::to_vec(run).map_err(|e| format!("序列化运行记录失败：{e}"))?;
    line.push(b'\n');
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .map_err(|e| format!("打开运行账本失败：{e}"))?;
    file.write_all(&line)
        .map_err(|e| format!("写入运行账本失败：{e}"))?;
    file.sync_all()
        .map_err(|e| format!("同步运行账本失败：{e}"))?;
    Ok(())
}

fn compact_runs(dir: &Path, runs: &[AutomationRun]) -> Result<(), String> {
    fs::create_dir_all(dir).map_err(|e| format!("创建自动化目录失败：{e}"))?;
    let path = dir.join(RUNS_FILE);
    let mut tmp =
        tempfile::NamedTempFile::new_in(dir).map_err(|e| format!("创建账本临时文件失败：{e}"))?;
    for run in runs {
        let mut line = serde_json::to_vec(run).map_err(|e| format!("序列化运行记录失败：{e}"))?;
        line.push(b'\n');
        tmp.as_file_mut()
            .write_all(&line)
            .map_err(|e| format!("写入账本临时文件失败：{e}"))?;
    }
    tmp.as_file()
        .sync_all()
        .map_err(|e| format!("同步账本临时文件失败：{e}"))?;
    tmp.persist(&path)
        .map_err(|e| format!("替换运行账本失败：{}", e.error))?;
    Ok(())
}

fn load_state(dir: &Path) -> State {
    let mut load_error = None;
    let tasks = match fs::read_to_string(dir.join(TASKS_FILE)) {
        Ok(raw) => match serde_json::from_str::<TasksFile>(&raw) {
            Ok(file) if file.version == STORE_VERSION => file.tasks,
            Ok(file) => {
                load_error = Some(format!("不支持的任务存储版本：{}", file.version));
                Vec::new()
            }
            Err(e) => {
                load_error = Some(format!("任务文件损坏，已禁止写入以免覆盖：{e}"));
                Vec::new()
            }
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(e) => {
            load_error = Some(format!("读取任务文件失败：{e}"));
            Vec::new()
        }
    };

    let mut latest_by_id: HashMap<String, AutomationRun> = HashMap::new();
    let mut order = Vec::new();
    let mut run_lines = 0usize;
    if let Ok(file) = fs::File::open(dir.join(RUNS_FILE)) {
        for line in BufReader::new(file).lines().map_while(Result::ok) {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            run_lines += 1;
            if let Ok(run) = serde_json::from_str::<AutomationRun>(trimmed) {
                if !latest_by_id.contains_key(&run.run_id) {
                    order.push(run.run_id.clone());
                }
                latest_by_id.insert(run.run_id.clone(), run);
            }
        }
    }

    // Never replay unfinished runs from an earlier Core generation.
    let now = now_secs();
    let mut recovered = Vec::new();
    for id in order {
        if let Some(mut run) = latest_by_id.remove(&id) {
            if !run.status.is_terminal() {
                run.status = RunStatus::Interrupted;
                run.finished_at = Some(now);
                run.error = Some("核心重启，执行已中断（未自动重发）".into());
                let _ = append_run(dir, &run);
                run_lines += 1;
            }
            recovered.push(run);
        }
    }
    if recovered.len() > MAX_STORED_RUNS {
        let drop_count = recovered.len() - MAX_STORED_RUNS;
        recovered.drain(0..drop_count);
    }
    let run_ids = recovered.iter().map(|r| r.run_id.clone()).collect();
    if run_lines > RUNS_COMPACT_THRESHOLD {
        if compact_runs(dir, &recovered).is_ok() {
            run_lines = recovered.len();
        }
    }
    State {
        tasks,
        runs: recovered,
        run_ids,
        running: HashMap::new(),
        load_error,
        run_lines,
    }
}

#[derive(Deserialize)]
pub(super) struct SaveInput {
    #[serde(default)]
    pub id: Option<String>,
    pub name: String,
    pub prompt: String,
    pub workspace: String,
    pub schedule: ScheduleKind,
    #[serde(default)]
    pub timezone: Option<String>,
    #[serde(default = "default_true")]
    pub enabled: bool,
    pub expected_enabled: Option<bool>,
    #[serde(default)]
    pub permission_mode: Option<String>,
    #[serde(default)]
    pub misfire: Option<MisfirePolicy>,
    #[serde(default)]
    pub timeout_secs: Option<u64>,
    #[serde(default)]
    pub max_failures: Option<u32>,
}

fn default_true() -> bool {
    true
}

impl Manager {
    pub(super) fn new(data_dir: &Path, enabled: bool) -> Arc<Self> {
        let dir = data_dir.join("automations");
        let state = if enabled {
            load_state(&dir)
        } else {
            State {
                tasks: Vec::new(),
                runs: Vec::new(),
                run_ids: HashSet::new(),
                running: HashMap::new(),
                load_error: None,
                run_lines: 0,
            }
        };
        Arc::new(Self {
            dir,
            enabled,
            state: Mutex::new(state),
        })
    }

    /// Keep the default Core daemon alive while any enabled task waits for a
    /// future trigger or a run is in flight.
    pub(super) fn keep_alive(&self) -> bool {
        if !self.enabled {
            return false;
        }
        let Ok(state) = self.state.lock() else {
            return false;
        };
        !state.running.is_empty()
            || state
                .tasks
                .iter()
                .any(|t| t.enabled && t.next_run_at.is_some())
    }

    pub(super) fn list(&self) -> Result<Value, String> {
        let state = self.state.lock().map_err(|e| e.to_string())?;
        let mut tasks = state.tasks.clone();
        tasks.sort_by(|a, b| {
            b.enabled
                .cmp(&a.enabled)
                .then_with(|| a.next_run_at.cmp(&b.next_run_at))
                .then_with(|| b.updated_at.cmp(&a.updated_at))
        });
        let running_ids: Vec<String> = state.running.keys().cloned().collect();
        let active: HashMap<_, _> = state
            .running
            .iter()
            .map(|(task, run)| {
                (
                    task,
                    json!({"run_id": run.id, "stopping": *run.stop.borrow()}),
                )
            })
            .collect();
        Ok(json!({
            "supported": self.enabled,
            "tasks": tasks,
            "running_ids": running_ids,
            "active_runs": active,
            "runs_count": state.runs.len(),
            "server_time": now_secs(),
            "system_timezone": system_timezone(),
            "load_error": state.load_error,
        }))
    }

    pub(super) fn runs(&self, task_id: Option<&str>, limit: usize) -> Result<Value, String> {
        let state = self.state.lock().map_err(|e| e.to_string())?;
        let cap = limit.clamp(1, MAX_STORED_RUNS);
        let items: Vec<AutomationRun> = state
            .runs
            .iter()
            .rev()
            .filter(|r| task_id.is_none_or(|id| r.task_id == id))
            .take(cap)
            .cloned()
            .collect();
        Ok(json!({ "runs": items }))
    }

    pub(super) fn save(&self, input: SaveInput) -> Result<AutomationTask, String> {
        if !self.enabled {
            return Err("当前运行环境不支持自动任务".into());
        }
        let workspace = managed::workspace(Path::new(input.workspace.trim()))
            .map_err(|e| format!("工作区不可用：{e}"))?;
        let now = now_secs();
        let mut state = self.state.lock().map_err(|e| e.to_string())?;
        if let Some(err) = &state.load_error {
            return Err(err.clone());
        }
        let existing_idx = input
            .id
            .as_deref()
            .and_then(|id| state.tasks.iter().position(|t| t.id == id));
        if input.id.is_some() && existing_idx.is_none() {
            return Err("未找到要编辑的任务".into());
        }
        let mut schedule = input.schedule;
        if let ScheduleKind::Every { anchor_at, .. } = &mut schedule {
            if anchor_at.is_none() {
                *anchor_at = Some(now);
            }
        }
        let previous = existing_idx.map(|i| &state.tasks[i]);
        if let (Some(old), Some(expected)) = (previous, input.expected_enabled) {
            if old.enabled != expected {
                return Err("任务启用状态已变更，请重新打开编辑窗口".into());
            }
        }
        let mut task = AutomationTask {
            id: match previous {
                Some(p) => p.id.clone(),
                None => new_id("auto")?,
            },
            name: input.name,
            prompt: input.prompt,
            workspace,
            schedule,
            timezone: input.timezone.unwrap_or_else(system_timezone),
            enabled: input.enabled,
            permission_mode: input
                .permission_mode
                .unwrap_or_else(|| DEFAULT_PERMISSION_MODE.to_owned()),
            misfire: input.misfire.unwrap_or(MisfirePolicy::Skip),
            timeout_secs: input.timeout_secs.unwrap_or(DEFAULT_TIMEOUT_SECS),
            max_failures: input.max_failures.unwrap_or(DEFAULT_MAX_FAILURES),
            consecutive_failures: previous.map_or(0, |p| p.consecutive_failures),
            created_at: previous.map_or(now, |p| p.created_at),
            updated_at: now,
            next_run_at: None,
            last_run_at: previous.and_then(|p| p.last_run_at),
            last_status: previous.and_then(|p| p.last_status),
            last_session_id: previous.and_then(|p| p.last_session_id),
        };
        validate_task(&mut task)?;
        if task.enabled {
            task.next_run_at = next_run_after(&task.schedule, &task.timezone, now)?;
            if matches!(task.schedule, ScheduleKind::At { .. }) && task.next_run_at.is_none() {
                return Err("单次任务的执行时间必须晚于当前时间".into());
            }
            if previous.is_some_and(|p| !p.enabled) {
                task.consecutive_failures = 0;
            }
        }
        let mut next_tasks = state.tasks.clone();
        if let Some(idx) = existing_idx {
            next_tasks[idx] = task.clone();
        } else {
            next_tasks.push(task.clone());
        }
        self.persist_tasks(&next_tasks)?;
        state.tasks = next_tasks;
        Ok(task)
    }

    pub(super) fn toggle(&self, id: &str, enabled: bool) -> Result<AutomationTask, String> {
        if !self.enabled {
            return Err("当前运行环境不支持自动任务".into());
        }
        let now = now_secs();
        let mut state = self.state.lock().map_err(|e| e.to_string())?;
        if let Some(err) = &state.load_error {
            return Err(err.clone());
        }
        let idx = state
            .tasks
            .iter()
            .position(|t| t.id == id)
            .ok_or_else(|| "未找到该任务".to_owned())?;
        let mut next_tasks = state.tasks.clone();
        let task = &mut next_tasks[idx];
        task.enabled = enabled;
        task.updated_at = now;
        if enabled {
            task.consecutive_failures = 0;
            task.next_run_at = next_run_after(&task.schedule, &task.timezone, now)?;
            if matches!(task.schedule, ScheduleKind::At { .. }) && task.next_run_at.is_none() {
                return Err("单次任务的执行时间已过期，请先修改时间".into());
            }
        } else {
            task.next_run_at = None;
        }
        let out = task.clone();
        self.persist_tasks(&next_tasks)?;
        state.tasks = next_tasks;
        Ok(out)
    }

    pub(super) fn stop(&self, task: &str, run: &str) -> Result<(), String> {
        let state = self.state.lock().map_err(|e| e.to_string())?;
        let active = state
            .running
            .get(task)
            .filter(|r| r.id == run)
            .ok_or("本次运行已结束，请刷新列表")?;
        active.stop.send_replace(true);
        Ok(())
    }

    pub(super) fn delete(&self, id: &str) -> Result<(), String> {
        if !self.enabled {
            return Err("当前运行环境不支持自动任务".into());
        }
        let mut state = self.state.lock().map_err(|e| e.to_string())?;
        if let Some(err) = &state.load_error {
            return Err(err.clone());
        }
        if state.running.contains_key(id) {
            return Err("任务正在执行中，请等待完成或先停止会话".into());
        }
        let before = state.tasks.len();
        let mut next_tasks = state.tasks.clone();
        next_tasks.retain(|t| t.id != id);
        if next_tasks.len() == before {
            return Err("未找到该任务".into());
        }
        self.persist_tasks(&next_tasks)?;
        state.tasks = next_tasks;
        Ok(())
    }

    pub(super) fn start_manual_run(
        self: &Arc<Self>,
        core: &Arc<Service>,
        id: &str,
    ) -> Result<AutomationRun, String> {
        if !self.enabled {
            return Err("当前运行环境不支持自动任务".into());
        }
        let job = core
            .gate
            .enter()
            .ok_or_else(|| "正在退出或准备更新，请稍后再试".to_owned())?;
        let now = now_secs();
        let (task, run) = {
            let mut state = self.state.lock().map_err(|e| e.to_string())?;
            if let Some(err) = &state.load_error {
                return Err(err.clone());
            }
            if state.running.contains_key(id) {
                return Err("该任务正在运行中".into());
            }
            let task = state
                .tasks
                .iter()
                .find(|t| t.id == id)
                .cloned()
                .ok_or_else(|| "未找到该任务".to_owned())?;
            let run = AutomationRun {
                run_id: new_id("run")?,
                task_id: task.id.clone(),
                task_name: task.name.clone(),
                workspace: task.workspace.clone(),
                scheduled_for: now,
                trigger: RunTrigger::Manual,
                status: RunStatus::Planned,
                session_id: None,
                started_at: Some(now),
                finished_at: None,
                error: None,
            };
            self.record_run(&mut state, run.clone())?;
            state.running.insert(
                task.id.clone(),
                ActiveRun {
                    id: run.run_id.clone(),
                    stop: tokio::sync::watch::Sender::new(false),
                },
            );
            (task, run)
        };
        Self::emit_change(core, &run, false, false);
        Self::spawn_runner(self.clone(), core.clone(), job, task, run.clone());
        Ok(run)
    }

    /// Invoked periodically by Core's main serve loop. Never dispatches during
    /// upgrade drain or shutdown.
    pub(super) fn tick(self: &Arc<Self>, core: &Arc<Service>) {
        if !self.enabled || core.gate.status().0 || core.upgrade.stopping() {
            return;
        }
        let now = now_secs();
        let mut to_spawn: Vec<(AutomationTask, AutomationRun)> = Vec::new();
        let mut changed_events: Vec<(AutomationRun, bool, bool)> = Vec::new();
        {
            let Ok(mut state) = self.state.lock() else {
                return;
            };
            if state.load_error.is_some() {
                return;
            }
            let mut dirty_tasks = false;
            let mut next_tasks = state.tasks.clone();
            for task in &mut next_tasks {
                let decision = match evaluate_due(task, now) {
                    Ok(d) => d,
                    Err(err) => {
                        tracing::warn!(task=%task.id, %err, "automation schedule evaluation failed");
                        task.enabled = false;
                        task.next_run_at = None;
                        dirty_tasks = true;
                        continue;
                    }
                };
                match decision {
                    DueDecision::NotDue => {}
                    DueDecision::Skip {
                        scheduled_for,
                        next_after,
                    } => {
                        task.next_run_at = next_after;
                        if next_after.is_none() {
                            task.enabled = false;
                        }
                        task.updated_at = now;
                        dirty_tasks = true;
                        let run_id = scheduled_run_id(&task.id, scheduled_for);
                        if !state.run_ids.contains(&run_id) {
                            let run = AutomationRun {
                                run_id,
                                task_id: task.id.clone(),
                                task_name: task.name.clone(),
                                workspace: task.workspace.clone(),
                                scheduled_for,
                                trigger: RunTrigger::Schedule,
                                status: RunStatus::Skipped,
                                session_id: None,
                                started_at: Some(now),
                                finished_at: Some(now),
                                error: Some("错过触发窗口，已按策略跳过".into()),
                            };
                            let _ = self.record_run(&mut state, run.clone());
                            changed_events.push((run, false, false));
                        }
                    }
                    DueDecision::Run {
                        scheduled_for,
                        next_after,
                    } => {
                        let run_id = scheduled_run_id(&task.id, scheduled_for);
                        task.next_run_at = next_after;
                        if next_after.is_none() {
                            task.enabled = false;
                        }
                        task.updated_at = now;
                        dirty_tasks = true;
                        if state.run_ids.contains(&run_id) || state.running.contains_key(&task.id) {
                            let skip_id = if state.run_ids.contains(&run_id) {
                                continue;
                            } else {
                                format!("{run_id}:overlap")
                            };
                            let run = AutomationRun {
                                run_id: skip_id,
                                task_id: task.id.clone(),
                                task_name: task.name.clone(),
                                workspace: task.workspace.clone(),
                                scheduled_for,
                                trigger: RunTrigger::Schedule,
                                status: RunStatus::Skipped,
                                session_id: None,
                                started_at: Some(now),
                                finished_at: Some(now),
                                error: Some("上一轮仍在执行，已跳过本次触发".into()),
                            };
                            let _ = self.record_run(&mut state, run.clone());
                            changed_events.push((run, false, false));
                            continue;
                        }
                        let run = AutomationRun {
                            run_id,
                            task_id: task.id.clone(),
                            task_name: task.name.clone(),
                            workspace: task.workspace.clone(),
                            scheduled_for,
                            trigger: RunTrigger::Schedule,
                            status: RunStatus::Planned,
                            session_id: None,
                            started_at: Some(now),
                            finished_at: None,
                            error: None,
                        };
                        if let Err(err) = self.record_run(&mut state, run.clone()) {
                            tracing::warn!(task=%task.id, %err, "failed to record planned automation run");
                            continue;
                        }
                        state.running.insert(
                            task.id.clone(),
                            ActiveRun {
                                id: run.run_id.clone(),
                                stop: tokio::sync::watch::Sender::new(false),
                            },
                        );
                        to_spawn.push((task.clone(), run));
                    }
                }
            }
            if dirty_tasks {
                if let Err(err) = self.persist_tasks(&next_tasks) {
                    tracing::warn!(%err, "failed to persist updated automation schedule");
                } else {
                    state.tasks = next_tasks;
                }
            }
        }
        for (run, notify, paused) in changed_events {
            Self::emit_change(core, &run, notify, paused);
        }
        for (task, run) in to_spawn {
            let Some(job) = core.gate.enter() else {
                self.finish_run(
                    core,
                    &run,
                    RunStatus::Cancelled,
                    None,
                    Some("核心正在退出，未启动本次任务".into()),
                );
                continue;
            };
            Self::emit_change(core, &run, false, false);
            Self::spawn_runner(self.clone(), core.clone(), job, task, run);
        }
    }

    fn persist_tasks(&self, tasks: &[AutomationTask]) -> Result<(), String> {
        let file = TasksFile {
            version: STORE_VERSION,
            tasks: tasks.to_vec(),
        };
        atomic_write_json(&self.dir.join(TASKS_FILE), &file)
    }

    fn record_run(&self, state: &mut State, run: AutomationRun) -> Result<(), String> {
        append_run(&self.dir, &run)?;
        state.run_lines += 1;
        state.run_ids.insert(run.run_id.clone());
        if let Some(existing) = state.runs.iter_mut().find(|r| r.run_id == run.run_id) {
            *existing = run;
        } else {
            state.runs.push(run);
            if state.runs.len() > MAX_STORED_RUNS {
                let drop_count = state.runs.len() - MAX_STORED_RUNS;
                state.runs.drain(0..drop_count);
            }
        }
        if state.run_lines > RUNS_COMPACT_THRESHOLD {
            if compact_runs(&self.dir, &state.runs).is_ok() {
                state.run_lines = state.runs.len();
            }
        }
        Ok(())
    }

    fn update_run_status(
        &self,
        run: &mut AutomationRun,
        status: RunStatus,
        session_id: Option<i64>,
        error: Option<String>,
    ) {
        run.status = status;
        if session_id.is_some() {
            run.session_id = session_id;
        }
        run.error = error;
        if status.is_terminal() {
            run.finished_at = Some(now_secs());
        }
        if let Ok(mut state) = self.state.lock() {
            let _ = self.record_run(&mut state, run.clone());
        }
    }

    fn finish_run(
        &self,
        core: &Arc<Service>,
        run: &AutomationRun,
        status: RunStatus,
        session_id: Option<i64>,
        error: Option<String>,
    ) {
        let mut final_run = run.clone();
        final_run.status = status;
        if session_id.is_some() {
            final_run.session_id = session_id;
        }
        final_run.error = error;
        final_run.finished_at = Some(now_secs());
        let mut auto_paused = false;
        if let Ok(mut state) = self.state.lock() {
            let stopped = state
                .running
                .remove(&run.task_id)
                .is_some_and(|r| *r.stop.borrow());
            let _ = self.record_run(&mut state, final_run.clone());
            if state.load_error.is_none() {
                let mut next_tasks = state.tasks.clone();
                if let Some(task) = next_tasks.iter_mut().find(|t| t.id == run.task_id) {
                    task.last_run_at = final_run.finished_at;
                    task.last_status = Some(status);
                    if final_run.session_id.is_some() {
                        task.last_session_id = final_run.session_id;
                    }
                    match status {
                        RunStatus::Succeeded => {
                            task.consecutive_failures = 0;
                        }
                        RunStatus::Cancelled if stopped => {}
                        RunStatus::Failed | RunStatus::Cancelled => {
                            task.consecutive_failures = task.consecutive_failures.saturating_add(1);
                            if task.enabled && task.consecutive_failures >= task.max_failures {
                                task.enabled = false;
                                task.next_run_at = None;
                                auto_paused = true;
                            }
                        }
                        _ => {}
                    }
                    task.updated_at = now_secs();
                    if self.persist_tasks(&next_tasks).is_ok() {
                        state.tasks = next_tasks;
                    }
                }
            }
        }
        let notify = matches!(
            status,
            RunStatus::Succeeded
                | RunStatus::Failed
                | RunStatus::Cancelled
                | RunStatus::Interrupted
        );
        Self::emit_change(core, &final_run, notify, auto_paused);
    }

    fn emit_change(core: &Service, run: &AutomationRun, notify: bool, auto_paused: bool) {
        core.windows.events.send(Arc::new(json!({
            "control": "automations",
            "task_id": run.task_id,
            "task_name": run.task_name,
            "run_id": run.run_id,
            "status": run.status,
            "root": run.workspace,
            "session": run.session_id,
            "error": run.error,
            "notify": notify,
            "auto_paused": auto_paused,
        })));
    }

    fn spawn_runner(
        self: Arc<Self>,
        core: Arc<Service>,
        job: husk_host::admission::Job,
        task: AutomationTask,
        mut run: AutomationRun,
    ) {
        let mut stop = self.state.lock().unwrap().running[&task.id]
            .stop
            .subscribe();
        let handle = tokio::runtime::Handle::current();
        let fallback = (self.clone(), core.clone(), run.clone());
        if let Err(err) = std::thread::Builder::new()
            .name(format!("automation-{}", task.id))
            .spawn(move || {
                let _runtime = handle.enter();
                let _job = job;
                if *stop.borrow() {
                    self.finish_run(&core,&run,RunStatus::Cancelled,None,None);
                    return;
                }
                let root = match managed::workspace(&task.workspace) {
                    Ok(p) => p,
                    Err(e) => {
                        self.finish_run(
                            &core,
                            &run,
                            RunStatus::Failed,
                            None,
                            Some(format!("工作区不可用：{e}")),
                        );
                        return;
                    }
                };
                let project = match core.project(&root) {
                    Ok(p) => p,
                    Err(e) => {
                        self.finish_run(
                            &core,
                            &run,
                            RunStatus::Failed,
                            None,
                            Some(format!("打开工作区失败：{e}")),
                        );
                        return;
                    }
                };
                if let Some(id)=project.host.missing_automation_plugin(&task.prompt) {
                    self.finish_run(&core,&run,RunStatus::Failed,None,Some(format!("插件 {id} 未连接或未获工作区授权")));
                    return;
                }
                // Allocate an isolated session with NO window owner and NO device capability.
                let mut view = match project.host.attach(None) {
                    Ok(v) => v,
                    Err(e) => {
                        self.finish_run(
                            &core,
                            &run,
                            RunStatus::Failed,
                            None,
                            Some(format!("创建会话失败：{e}")),
                        );
                        return;
                    }
                };
                let session_id = view.id();
                let title = format!("[自动任务] {}", task.name);
                let _ = view.edit("rename", &title);
                if let Err(e) = view.configure("permission", &task.permission_mode, None) {
                    self.finish_run(
                        &core,
                        &run,
                        RunStatus::Failed,
                        Some(session_id),
                        Some(format!("应用权限策略失败：{e}")),
                    );
                    return;
                }
                let _ = view.wait_for_settings();
                self.update_run_status(&mut run, RunStatus::Running, Some(session_id), None);
                shell::bump_sidebar_revision();
                core.windows
                    .events
                    .send(Arc::new(json!({ "control": "workspace", "root": root })));
                Self::emit_change(&core, &run, false, false);

                if *stop.borrow() {
                    self.finish_run(&core,&run,RunStatus::Cancelled,Some(session_id),None);
                    return;
                }
                // Durable idempotent submission under client="automation".
                if let Err(e) = view.request(
                    "prompt",
                    task.prompt.clone(),
                    "automation",
                    &run.run_id,
                    &core.generation,
                ) {
                    self.finish_run(
                        &core,
                        &run,
                        RunStatus::Failed,
                        Some(session_id),
                        Some(format!("提交任务失败：{e}")),
                    );
                    return;
                }

                let deadline = tokio::time::Instant::now() + Duration::from_secs(task.timeout_secs);
                let (status, error) = handle.block_on(async {
                    let run_id = run.run_id.clone();
                    let terminal = || {
                        let receipt = project.host.receipt(session_id, "automation", &run_id, &core.generation).ok()?;
                        match receipt["state"].as_str()? {
                            "completed" => Some(RunStatus::Succeeded),
                            "failed" => Some(RunStatus::Failed),
                            "cancelled" => Some(RunStatus::Cancelled),
                            "interrupted" => Some(RunStatus::Interrupted),
                            _ => None,
                        }
                    };
                    let mut stopping = false;
                    let mut saw_active = false;
                    let mut last_error: Option<String> = None;
                    let mut notified_waiting = false;
                    loop {
                        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
                        if remaining.is_zero() {
                            let _ = view.submit(UiCommand::Cancel);
                            return (
                                RunStatus::Cancelled,
                                Some(format!("执行超过 {} 秒，已自动停止", task.timeout_secs)),
                            );
                        }
                        tokio::select! {
                            _ = stop.changed(), if !stopping => {
                                if let Some(status) = terminal() {
                                    return (status, last_error);
                                }
                                if let Err(err) = view.submit(UiCommand::Cancel) {
                                    return (RunStatus::Interrupted, Some(format!("停止会话失败：{err}")));
                                }
                                stopping = true;
                            }
                            _ = tokio::time::sleep(Duration::from_millis(150)), if stopping => {
                                if let Some(status) = terminal() {
                                    return (status, last_error);
                                }
                            }
                            _ = core.upgrade.closed() => {
                                return (
                                    RunStatus::Interrupted,
                                    Some("核心停止，执行已中断（未自动重发）".into()),
                                );
                            }
                            _ = tokio::time::sleep(remaining) => {
                                let _ = view.submit(UiCommand::Cancel);
                                return (
                                    RunStatus::Cancelled,
                                    Some(format!("执行超过 {} 秒，已自动停止", task.timeout_secs)),
                                );
                            }
                            msg = view.next_event() => {
                                let Ok(env) = msg else {
                                    return (
                                        RunStatus::Interrupted,
                                        Some("会话事件流已关闭".into()),
                                    );
                                };
                                // Wait for this request's terminal receipt before allowing a new run.
                                if stopping { continue; }
                                let ev = &env["event"];
                                if let Some(err) = ev.get("Error").and_then(Value::as_str) {
                                    last_error = Some(err.to_owned());
                                }
                                if ev.get("ApprovalRequested").is_some()
                                    || ev.get("QuestionRequested").is_some()
                                {
                                    if !notified_waiting {
                                        notified_waiting = true;
                                        self.update_run_status(
                                            &mut run,
                                            RunStatus::WaitingApproval,
                                            Some(session_id),
                                            Some("等待人工审批或回答".into()),
                                        );
                                        Self::emit_change(&core, &run, true, false);
                                    }
                                    continue;
                                }
                                if let Some(state_val) = ev.get("StateChanged") {
                                    if let Some(s) = state_val.as_str() {
                                        match s {
                                            "ScanningWorkspace" | "Reasoning" | "StreamingToken"
                                            | "Compacting" => saw_active = true,
                                            "Finished" => return (RunStatus::Succeeded, None),
                                            "Idle" if saw_active => {
                                                return if let Some(err) = last_error {
                                                    (RunStatus::Failed, Some(err))
                                                } else {
                                                    (RunStatus::Succeeded, None)
                                                };
                                            }
                                            _ => {}
                                        }
                                    } else if let Some(obj) = state_val.as_object() {
                                        if let Some(msg) = obj.get("Failed").and_then(Value::as_str) {
                                            return (RunStatus::Failed, Some(msg.to_owned()));
                                        }
                                        if obj.contains_key("ExecutingTool")
                                            || obj.contains_key("Branching")
                                        {
                                            saw_active = true;
                                        }
                                        if (obj.contains_key("AwaitingToolConfirmation")
                                            || obj.contains_key("AwaitingPluginConsent")
                                            || obj.contains_key("AwaitingConsent"))
                                            && !notified_waiting
                                        {
                                            notified_waiting = true;
                                            self.update_run_status(
                                                &mut run,
                                                RunStatus::WaitingApproval,
                                                Some(session_id),
                                                Some("等待人工确认".into()),
                                            );
                                            Self::emit_change(&core, &run, true, false);
                                        }
                                    }
                                }
                            }
                        }
                    }
                });
                drop(view);
                self.finish_run(&core, &run, status, Some(session_id), error);
            }) {
            let (manager, service, planned) = fallback;
            manager.finish_run(&service, &planned, RunStatus::Failed, None, Some(format!("无法启动自动任务：{err}")));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn persists_tasks_and_marks_unfinished_runs_interrupted_on_restart() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = tmp.path().join("project");
        fs::create_dir(&ws).unwrap();
        let data = tmp.path().join("data");
        let mgr = Manager::new(&data, true);
        let saved = mgr
            .save(SaveInput {
                id: None,
                name: "每日巡检".into(),
                prompt: "检查依赖".into(),
                workspace: ws.to_string_lossy().into_owned(),
                schedule: ScheduleKind::Every {
                    interval_secs: 3600,
                    anchor_at: Some(now_secs()),
                },
                timezone: Some("UTC".into()),
                enabled: true,
                expected_enabled: None,
                permission_mode: Some("dontAsk".into()),
                misfire: Some(MisfirePolicy::Skip),
                timeout_secs: Some(120),
                max_failures: Some(2),
            })
            .unwrap();
        assert!(mgr.keep_alive());
        let pending = AutomationRun {
            run_id: "run_crash".into(),
            task_id: saved.id.clone(),
            task_name: saved.name.clone(),
            workspace: saved.workspace.clone(),
            scheduled_for: now_secs(),
            trigger: RunTrigger::Schedule,
            status: RunStatus::Running,
            session_id: Some(7),
            started_at: Some(now_secs()),
            finished_at: None,
            error: None,
        };
        append_run(&data.join("automations"), &pending).unwrap();

        let reloaded = Manager::new(&data, true);
        let list = reloaded.list().unwrap();
        assert_eq!(list["tasks"].as_array().unwrap().len(), 1);
        let runs = reloaded.runs(Some(&saved.id), 10).unwrap();
        let row = &runs["runs"][0];
        assert_eq!(row["status"], "interrupted");
        assert!(row["error"].as_str().unwrap().contains("未自动重发"));

        reloaded.toggle(&saved.id, false).unwrap();
        assert!(!reloaded.keep_alive());
        reloaded.delete(&saved.id).unwrap();
        assert_eq!(
            reloaded.list().unwrap()["tasks"].as_array().unwrap().len(),
            0
        );
    }

    #[test]
    fn stop_targets_only_the_requested_run() {
        let tmp = tempfile::tempdir().unwrap();
        let mgr = Manager::new(tmp.path(), true);
        let (stop, rx) = tokio::sync::watch::channel(false);
        mgr.state.lock().unwrap().running.insert(
            "task".into(),
            ActiveRun {
                id: "new".into(),
                stop,
            },
        );
        assert!(mgr.stop("task", "old").is_err());
        assert!(!*rx.borrow());
        mgr.stop("task", "new").unwrap();
        assert!(*rx.borrow());
        assert_eq!(mgr.list().unwrap()["active_runs"]["task"]["stopping"], true);
    }

    #[test]
    fn refuses_to_overwrite_corrupt_tasks_file() {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path().join("data");
        let dir = data.join("automations");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(TASKS_FILE), "{not valid json").unwrap();
        let mgr = Manager::new(&data, true);
        assert!(mgr.list().unwrap()["load_error"].is_string());
        assert!(mgr.toggle("missing", false).is_err());
    }
}
