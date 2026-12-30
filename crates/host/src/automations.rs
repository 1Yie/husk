//! Pure schedule definitions, validation, and timezone-aware next-run
//! calculation for unattended automated tasks. Storage and the single-owner
//! scheduler loop live in `husk-core`.

use jiff::{
    civil::{Date, DateTime},
    tz::TimeZone,
    Timestamp,
};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

pub const DEFAULT_TIMEOUT_SECS: u64 = 600;
pub const MIN_TIMEOUT_SECS: u64 = 30;
pub const MAX_TIMEOUT_SECS: u64 = 3600;
pub const DEFAULT_MAX_FAILURES: u32 = 3;
pub const MIN_INTERVAL_SECS: u64 = 60;
pub const MAX_INTERVAL_SECS: u64 = 31_536_000;
pub const MAX_PROMPT_BYTES: usize = 32 * 1024;
pub const MAX_NAME_CHARS: usize = 80;
/// An `at` task slightly delayed by sleep or restart still runs inside this
/// window when `misfire == Skip`; past it, the task is marked skipped and off.
pub const AT_GRACE_SECS: i64 = 300;
pub const DEFAULT_PERMISSION_MODE: &str = "dontAsk";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ScheduleKind {
    At {
        /// RFC 3339 timestamp with explicit offset (e.g. `2026-12-31T09:00:00+08:00`).
        run_at: String,
    },
    Every {
        interval_secs: u64,
        /// Optional anchor timestamp (Unix seconds UTC) so edits do not drift.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        anchor_at: Option<i64>,
    },
    Cron {
        /// Standard 5-field expression: `minute hour dom month dow`.
        expr: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MisfirePolicy {
    #[default]
    Skip,
    RunLatest,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunTrigger {
    Schedule,
    Manual,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunStatus {
    Planned,
    Running,
    Succeeded,
    Failed,
    WaitingApproval,
    Cancelled,
    Interrupted,
    Skipped,
}

impl RunStatus {
    pub fn is_terminal(self) -> bool {
        matches!(
            self,
            Self::Succeeded | Self::Failed | Self::Cancelled | Self::Interrupted | Self::Skipped
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AutomationTask {
    pub id: String,
    pub name: String,
    pub prompt: String,
    pub workspace: PathBuf,
    pub schedule: ScheduleKind,
    pub timezone: String,
    pub enabled: bool,
    #[serde(default = "default_permission_mode")]
    pub permission_mode: String,
    #[serde(default)]
    pub misfire: MisfirePolicy,
    #[serde(default = "default_timeout_secs")]
    pub timeout_secs: u64,
    #[serde(default = "default_max_failures")]
    pub max_failures: u32,
    #[serde(default)]
    pub consecutive_failures: u32,
    pub created_at: i64,
    pub updated_at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_run_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_run_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_status: Option<RunStatus>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_session_id: Option<i64>,
}

fn default_permission_mode() -> String {
    DEFAULT_PERMISSION_MODE.to_owned()
}
fn default_timeout_secs() -> u64 {
    DEFAULT_TIMEOUT_SECS
}
fn default_max_failures() -> u32 {
    DEFAULT_MAX_FAILURES
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AutomationRun {
    pub run_id: String,
    pub task_id: String,
    pub task_name: String,
    pub workspace: PathBuf,
    pub scheduled_for: i64,
    pub trigger: RunTrigger,
    pub status: RunStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Allowed permission modes for unattended automated runs.
pub fn is_allowed_permission_mode(mode: &str) -> bool {
    matches!(mode, "dontAsk" | "acceptEdits" | "auto")
}

pub fn system_timezone() -> String {
    let tz = TimeZone::system();
    tz.iana_name().unwrap_or("UTC").to_owned()
}

pub fn validate_timezone(name: &str) -> Result<TimeZone, String> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err("时区不能为空".into());
    }
    TimeZone::get(trimmed).map_err(|_| format!("无效时区：{trimmed}"))
}

pub fn validate_task(task: &mut AutomationTask) -> Result<(), String> {
    task.name = task.name.trim().to_owned();
    if task.name.is_empty() || task.name.chars().count() > MAX_NAME_CHARS {
        return Err(format!("任务名称长度须在 1 到 {MAX_NAME_CHARS} 个字符之间"));
    }
    if task.prompt.trim().is_empty() {
        return Err("任务指令不能为空".into());
    }
    if task.prompt.len() > MAX_PROMPT_BYTES {
        return Err("任务指令过长（上限 32 KiB）".into());
    }
    if !task.workspace.is_absolute() {
        return Err("工作区路径必须是绝对路径".into());
    }
    if !is_allowed_permission_mode(&task.permission_mode) {
        return Err(format!("不支持的自动任务权限模式：{}", task.permission_mode));
    }
    let tz = validate_timezone(&task.timezone)?;
    task.timezone = tz.iana_name().unwrap_or(task.timezone.trim()).to_owned();
    task.timeout_secs = task
        .timeout_secs
        .clamp(MIN_TIMEOUT_SECS, MAX_TIMEOUT_SECS);
    task.max_failures = task.max_failures.clamp(1, 20);
    match &mut task.schedule {
        ScheduleKind::At { run_at } => {
            let trimmed = run_at.trim();
            let ts: Timestamp = trimmed
                .parse()
                .map_err(|_| format!("执行时间格式无效（需要 RFC 3339）：{trimmed}"))?;
            *run_at = ts.to_string();
        }
        ScheduleKind::Every { interval_secs, .. } => {
            if !(MIN_INTERVAL_SECS..=MAX_INTERVAL_SECS).contains(interval_secs) {
                return Err(format!(
                    "执行间隔须在 {MIN_INTERVAL_SECS} 秒到 {MAX_INTERVAL_SECS} 秒之间"
                ));
            }
        }
        ScheduleKind::Cron { expr } => {
            let normalized = expr.split_whitespace().collect::<Vec<_>>().join(" ");
            CronExpr::parse(&normalized)?;
            *expr = normalized;
        }
    }
    Ok(())
}

/// Compute the first scheduled fire time strictly after `after_ts` (Unix seconds UTC).
pub fn next_run_after(
    schedule: &ScheduleKind,
    timezone: &str,
    after_ts: i64,
) -> Result<Option<i64>, String> {
    match schedule {
        ScheduleKind::At { run_at } => {
            let ts: Timestamp = run_at
                .parse()
                .map_err(|_| format!("执行时间格式无效：{run_at}"))?;
            let sec = ts.as_second();
            Ok((sec > after_ts).then_some(sec))
        }
        ScheduleKind::Every {
            interval_secs,
            anchor_at,
        } => {
            let step = i64::try_from(*interval_secs)
                .map_err(|_| "执行间隔超出范围".to_owned())?;
            if step <= 0 {
                return Err("执行间隔必须大于 0".into());
            }
            let anchor = anchor_at.unwrap_or(after_ts);
            if after_ts < anchor {
                return Ok(Some(anchor));
            }
            let elapsed = after_ts.saturating_sub(anchor);
            let ticks = elapsed / step + 1;
            let next = anchor.saturating_add(ticks.saturating_mul(step));
            Ok(Some(next))
        }
        ScheduleKind::Cron { expr } => {
            let tz = validate_timezone(timezone)?;
            let parsed = CronExpr::parse(expr)?;
            parsed.next_after(&tz, after_ts)
        }
    }
}

/// Decide what a task whose `next_run_at <= now_ts` should do after wake/restart.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DueDecision {
    NotDue,
    /// Fire once for `scheduled_for`; `next_after` becomes the subsequent run.
    Run {
        scheduled_for: i64,
        next_after: Option<i64>,
    },
    /// Miss was skipped; advance `next_run_at` to `next_after` (and disable if `At`).
    Skip {
        scheduled_for: i64,
        next_after: Option<i64>,
    },
}

pub fn evaluate_due(task: &AutomationTask, now_ts: i64) -> Result<DueDecision, String> {
    if !task.enabled {
        return Ok(DueDecision::NotDue);
    }
    let Some(due) = task.next_run_at else {
        return Ok(DueDecision::NotDue);
    };
    if due > now_ts {
        return Ok(DueDecision::NotDue);
    }
    match &task.schedule {
        ScheduleKind::At { .. } => {
            let missed = now_ts - due > AT_GRACE_SECS;
            if missed && task.misfire == MisfirePolicy::Skip {
                Ok(DueDecision::Skip {
                    scheduled_for: due,
                    next_after: None,
                })
            } else {
                Ok(DueDecision::Run {
                    scheduled_for: due,
                    next_after: None,
                })
            }
        }
        ScheduleKind::Every { interval_secs, .. } => {
            let next_after = next_run_after(&task.schedule, &task.timezone, now_ts)?;
            // Normal on-time firing window is up to half an interval or 5 minutes.
            let grace = (*interval_secs / 2).clamp(60, AT_GRACE_SECS as u64) as i64;
            if now_ts - due > grace && task.misfire == MisfirePolicy::Skip {
                Ok(DueDecision::Skip {
                    scheduled_for: due,
                    next_after,
                })
            } else {
                Ok(DueDecision::Run {
                    scheduled_for: due,
                    next_after,
                })
            }
        }
        ScheduleKind::Cron { .. } => {
            let next_after = next_run_after(&task.schedule, &task.timezone, now_ts)?;
            if now_ts - due > AT_GRACE_SECS && task.misfire == MisfirePolicy::Skip {
                Ok(DueDecision::Skip {
                    scheduled_for: due,
                    next_after,
                })
            } else {
                Ok(DueDecision::Run {
                    scheduled_for: due,
                    next_after,
                })
            }
        }
    }
}

/// Deterministic idempotency key for a scheduled trigger.
pub fn scheduled_run_id(task_id: &str, scheduled_for: i64) -> String {
    format!("{task_id}:{scheduled_for}")
}

#[derive(Debug, Clone)]
struct FieldSet {
    values: Vec<bool>,
    wildcard: bool,
    min: u32,
}

impl FieldSet {
    fn parse(raw: &str, min: u32, max: u32, wrap_seven: bool) -> Result<Self, String> {
        let len = (max - min + 1) as usize;
        let mut values = vec![false; len];
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err("Cron 字段不能为空".into());
        }
        let wildcard = trimmed == "*";
        for part in trimmed.split(',') {
            let part = part.trim();
            if part.is_empty() {
                return Err(format!("Cron 字段格式无效：{raw}"));
            }
            let (range_part, step) = match part.split_once('/') {
                Some((r, s)) => {
                    let step: u32 = s
                        .parse()
                        .map_err(|_| format!("Cron 步长无效：{part}"))?;
                    if step == 0 || step > max.max(1) {
                        return Err(format!("Cron 步长超出范围：{part}"));
                    }
                    (r, step)
                }
                None => (part, 1),
            };
            let (start, end) = if range_part == "*" {
                (min, max)
            } else if let Some((a, b)) = range_part.split_once('-') {
                let start = parse_num(a, min, max, wrap_seven)?;
                let end = parse_num(b, min, max, wrap_seven)?;
                if start > end {
                    return Err(format!("Cron 范围起止倒置：{part}"));
                }
                (start, end)
            } else {
                let v = parse_num(range_part, min, max, wrap_seven)?;
                // Per Vixie cron, `a/step` means `a..=max` stepped by `step`.
                let end = if part.contains('/') { max } else { v };
                (v, end)
            };
            let mut cur = start;
            while cur <= end {
                let norm = if wrap_seven && cur == 7 { 0 } else { cur };
                values[(norm - min) as usize] = true;
                match cur.checked_add(step) {
                    Some(next) => cur = next,
                    None => break,
                }
            }
        }
        if !values.iter().any(|&v| v) {
            return Err(format!("Cron 字段未匹配任何值：{raw}"));
        }
        Ok(Self {
            values,
            wildcard,
            min,
        })
    }

    fn contains(&self, v: u32) -> bool {
        let Some(idx) = v.checked_sub(self.min) else {
            return false;
        };
        self.values.get(idx as usize).copied().unwrap_or(false)
    }

    fn next_ge(&self, v: u32) -> Option<u32> {
        let start = v.saturating_sub(self.min) as usize;
        for (i, &on) in self.values.iter().enumerate().skip(start) {
            if on {
                return Some(self.min + i as u32);
            }
        }
        None
    }
}

fn parse_num(raw: &str, min: u32, max: u32, wrap_seven: bool) -> Result<u32, String> {
    let v: u32 = raw
        .trim()
        .parse()
        .map_err(|_| format!("Cron 数值无效：{raw}"))?;
    let upper = if wrap_seven { max.max(7) } else { max };
    if v < min || v > upper {
        return Err(format!("Cron 数值超出范围 ({min}-{upper})：{raw}"));
    }
    if wrap_seven && v == 7 {
        Ok(0)
    } else {
        Ok(v)
    }
}

#[derive(Debug, Clone)]
pub struct CronExpr {
    minute: FieldSet,
    hour: FieldSet,
    dom: FieldSet,
    month: FieldSet,
    dow: FieldSet,
}

impl CronExpr {
    pub fn parse(expr: &str) -> Result<Self, String> {
        let parts: Vec<&str> = expr.split_whitespace().collect();
        if parts.len() != 5 {
            return Err("Cron 表达式必须包含 5 个字段（分 时 日 月 周）".into());
        }
        let minute = FieldSet::parse(parts[0], 0, 59, false)?;
        let hour = FieldSet::parse(parts[1], 0, 23, false)?;
        let dom = FieldSet::parse(parts[2], 1, 31, false)?;
        let month = FieldSet::parse(parts[3], 1, 12, false)?;
        let dow = FieldSet::parse(parts[4], 0, 6, true)?;
        Ok(Self {
            minute,
            hour,
            dom,
            month,
            dow,
        })
    }

    fn matches_day(&self, date: Date) -> bool {
        let dom_ok = self.dom.contains(date.day() as u32);
        let dow_num = date.weekday().to_sunday_zero_offset() as u32;
        let dow_ok = self.dow.contains(dow_num);
        if !self.dom.wildcard && !self.dow.wildcard {
            dom_ok || dow_ok
        } else {
            dom_ok && dow_ok
        }
    }

    /// Search forward up to 8 years so even rare dates like Feb 29 on a
    /// specific weekday terminate cleanly in microseconds.
    pub fn next_after(&self, tz: &TimeZone, after_ts: i64) -> Result<Option<i64>, String> {
        let start_ts = Timestamp::from_second(after_ts.saturating_add(60))
            .map_err(|_| "起始时间超出范围".to_owned())?;
        let start = start_ts.to_zoned_datetime(tz.clone());
        let mut year = start.year();
        let max_year = year + 8;
        let mut month = start.month() as u32;
        let mut day = start.day() as u32;
        let mut hour = start.hour() as u32;
        let mut minute = start.minute() as u32;

        while year <= max_year {
            let Some(next_month) = self.month.next_ge(month) else {
                year += 1;
                month = 1;
                day = 1;
                hour = 0;
                minute = 0;
                continue;
            };
            if next_month != month {
                month = next_month;
                day = 1;
                hour = 0;
                minute = 0;
            }
            let max_day = Date::new(year, month as i8, 1)
                .map_err(|e| e.to_string())?
                .days_in_month() as u32;
            if day > max_day {
                month += 1;
                day = 1;
                hour = 0;
                minute = 0;
                if month > 12 {
                    year += 1;
                    month = 1;
                }
                continue;
            }
            let date = Date::new(year, month as i8, day as i8).map_err(|e| e.to_string())?;
            if !self.matches_day(date) {
                day += 1;
                hour = 0;
                minute = 0;
                continue;
            }
            let Some(next_hour) = self.hour.next_ge(hour) else {
                day += 1;
                hour = 0;
                minute = 0;
                continue;
            };
            if next_hour != hour {
                hour = next_hour;
                minute = 0;
            }
            let Some(next_min) = self.minute.next_ge(minute) else {
                hour += 1;
                minute = 0;
                if hour > 23 {
                    day += 1;
                    hour = 0;
                }
                continue;
            };
            minute = next_min;
            let dt = DateTime::new(year, month as i8, day as i8, hour as i8, minute as i8, 0, 0)
                .map_err(|e| e.to_string())?;
            if let Ok(zoned) = dt.to_zoned_datetime(tz.clone()) {
                let ts = zoned.timestamp().as_second();
                // Skip wall times that map backwards inside fall-back overlaps
                // before `after_ts` and keep strict forward progress.
                if ts > after_ts {
                    // Reject nonexistent spring-forward times that jiff shifts forward
                    // onto a non-matching minute/hour.
                    if zoned.hour() as u32 == hour && zoned.minute() as u32 == minute {
                        return Ok(Some(ts));
                    }
                }
            }
            minute += 1;
            if minute > 59 {
                minute = 0;
                hour += 1;
                if hour > 23 {
                    hour = 0;
                    day += 1;
                }
            }
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ts(s: &str) -> i64 {
        s.parse::<Timestamp>().unwrap().as_second()
    }

    fn iso(sec: i64, tz: &str) -> String {
        Timestamp::from_second(sec)
            .unwrap()
            .to_zoned_datetime(TimeZone::get(tz).unwrap())
            .strftime("%Y-%m-%d %H:%M %Z")
            .to_string()
    }

    #[test]
    fn cron_respects_timezone_weekdays_and_sunday_alias() {
        // 2026-12-30 is Wednesday.
        let after = ts("2026-12-30T16:50:00+08:00");
        let next = next_run_after(
            &ScheduleKind::Cron {
                expr: "0 9 * * 1-5".into(),
            },
            "Asia/Shanghai",
            after,
        )
        .unwrap()
        .unwrap();
        assert_eq!(iso(next, "Asia/Shanghai"), "2026-12-31 09:00 CST");

        let sun = next_run_after(
            &ScheduleKind::Cron {
                expr: "30 10 * * 7".into(),
            },
            "UTC",
            ts("2026-12-30T00:00:00Z"),
        )
        .unwrap()
        .unwrap();
        assert_eq!(iso(sun, "UTC"), "2027-01-03 10:30 UTC");
    }

    #[test]
    fn cron_handles_leap_year_and_vixie_dom_or_dow() {
        let leap = next_run_after(
            &ScheduleKind::Cron {
                expr: "0 0 29 2 *".into(),
            },
            "UTC",
            ts("2026-12-30T00:00:00Z"),
        )
        .unwrap()
        .unwrap();
        assert_eq!(iso(leap, "UTC"), "2028-02-29 00:00 UTC");

        // 1st of month OR Monday: Dec 30 2026 is Wednesday -> Jan 1 2027 comes before Jan 4 Monday.
        let either = next_run_after(
            &ScheduleKind::Cron {
                expr: "0 8 1 * 1".into(),
            },
            "UTC",
            ts("2026-12-30T09:00:00Z"),
        )
        .unwrap()
        .unwrap();
        assert_eq!(iso(either, "UTC"), "2027-01-01 08:00 UTC");
    }

    #[test]
    fn cron_skips_dst_spring_forward_gap() {
        // America/New_York springs forward on 2026-03-08 from 02:00 to 03:00.
        let next = next_run_after(
            &ScheduleKind::Cron {
                expr: "30 2 * * *".into(),
            },
            "America/New_York",
            ts("2026-03-08T01:00:00-05:00"),
        )
        .unwrap()
        .unwrap();
        assert_eq!(iso(next, "America/New_York"), "2026-03-09 02:30 EDT");
    }

    #[test]
    fn every_and_at_schedules_and_misfire_policy() {
        let anchor = ts("2026-12-30T10:00:00Z");
        let every = ScheduleKind::Every {
            interval_secs: 3600,
            anchor_at: Some(anchor),
        };
        assert_eq!(
            next_run_after(&every, "UTC", anchor + 3700).unwrap(),
            Some(anchor + 7200)
        );
        let mut task = AutomationTask {
            id: "t1".into(),
            name: "检查依赖".into(),
            prompt: "summary".into(),
            workspace: PathBuf::from("/tmp/ws"),
            schedule: every,
            timezone: "UTC".into(),
            enabled: true,
            permission_mode: "dontAsk".into(),
            misfire: MisfirePolicy::Skip,
            timeout_secs: 600,
            max_failures: 3,
            consecutive_failures: 0,
            created_at: anchor,
            updated_at: anchor,
            next_run_at: Some(anchor),
            last_run_at: None,
            last_status: None,
            last_session_id: None,
        };
        assert_eq!(
            evaluate_due(&task, anchor + 900).unwrap(),
            DueDecision::Skip {
                scheduled_for: anchor,
                next_after: Some(anchor + 3600),
            }
        );
        task.misfire = MisfirePolicy::RunLatest;
        assert_eq!(
            evaluate_due(&task, anchor + 900).unwrap(),
            DueDecision::Run {
                scheduled_for: anchor,
                next_after: Some(anchor + 3600),
            }
        );
        task.schedule = ScheduleKind::At {
            run_at: "2026-12-30T10:00:00Z".into(),
        };
        task.misfire = MisfirePolicy::Skip;
        assert_eq!(
            evaluate_due(&task, anchor + 120).unwrap(),
            DueDecision::Run {
                scheduled_for: anchor,
                next_after: None,
            }
        );
        assert_eq!(
            evaluate_due(&task, anchor + AT_GRACE_SECS + 1).unwrap(),
            DueDecision::Skip {
                scheduled_for: anchor,
                next_after: None,
            }
        );
    }

    #[test]
    fn validation_rejects_bad_inputs() {
        let mut task = AutomationTask {
            id: "bad".into(),
            name: "test".into(),
            prompt: "hi".into(),
            workspace: PathBuf::from("/tmp/ws"),
            schedule: ScheduleKind::Cron {
                expr: "0 9 * *".into(),
            },
            timezone: "UTC".into(),
            enabled: true,
            permission_mode: "dontAsk".into(),
            misfire: MisfirePolicy::Skip,
            timeout_secs: 600,
            max_failures: 3,
            consecutive_failures: 0,
            created_at: 0,
            updated_at: 0,
            next_run_at: None,
            last_run_at: None,
            last_status: None,
            last_session_id: None,
        };
        assert!(validate_task(&mut task).is_err());
        task.schedule = ScheduleKind::Cron {
            expr: "0 9 * * 1-5".into(),
        };
        task.permission_mode = "bypassPermissions".into();
        assert!(validate_task(&mut task).is_err());
        task.permission_mode = "dontAsk".into();
        task.timezone = "Mars/Olympus".into();
        assert!(validate_task(&mut task).is_err());
        task.timezone = "UTC".into();
        task.workspace = PathBuf::from("relative/ws");
        assert!(validate_task(&mut task).is_err());
    }
}
