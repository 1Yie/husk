//! Desktop IPC dispatcher for profile-level automated tasks.

use super::super::{automations::SaveInput, Service};
use serde_json::{json, Value};
use std::sync::Arc;

pub(super) fn handles(op: &str) -> bool {
    matches!(
        op,
        "automation_list"
            | "automation_save"
            | "automation_toggle"
            | "automation_stop"
            | "automation_delete"
            | "automation_run_now"
            | "automation_runs"
    )
}

pub(super) fn dispatch(
    op: &str,
    payload: Option<Value>,
    core: &Arc<Service>,
) -> Result<Value, String> {
    match op {
        "automation_list" => core.automations.list(),
        "automation_runs" => {
            let args = payload.unwrap_or_default();
            let task_id = args.get("task_id").and_then(Value::as_str);
            let limit = args.get("limit").and_then(Value::as_u64).unwrap_or(50) as usize;
            core.automations.runs(task_id, limit)
        }
        "automation_save" => {
            let raw = payload.ok_or("缺少任务参数")?;
            let input: SaveInput =
                serde_json::from_value(raw).map_err(|e| format!("任务参数格式错误：{e}"))?;
            let task = core.automations.save(input)?;
            notify_refresh(core, &task.id);
            Ok(json!({ "task": task }))
        }
        "automation_stop" => {
            let args = payload.ok_or("缺少运行参数")?;
            let id = args["id"].as_str().ok_or("缺少任务编号")?;
            core.automations
                .stop(id, args["run_id"].as_str().ok_or("缺少运行编号")?)?;
            notify_refresh(core, id);
            Ok(json!({"stopping":true}))
        }
        "automation_toggle" => {
            let args = payload.ok_or("缺少任务参数")?;
            let id = args["id"].as_str().ok_or("缺少任务编号")?;
            let enabled = args["enabled"].as_bool().ok_or("缺少启用状态")?;
            let task = core.automations.toggle(id, enabled)?;
            notify_refresh(core, &task.id);
            Ok(json!({ "task": task }))
        }
        "automation_delete" => {
            let args = payload.ok_or("缺少任务参数")?;
            let id = args["id"].as_str().ok_or("缺少任务编号")?;
            core.automations.delete(id)?;
            notify_refresh(core, id);
            Ok(json!({ "deleted": id }))
        }
        "automation_run_now" => {
            let args = payload.ok_or("缺少任务参数")?;
            let id = args["id"].as_str().ok_or("缺少任务编号")?;
            let run = core.automations.start_manual_run(core, id)?;
            Ok(json!({ "run": run }))
        }
        _ => Err(format!("unknown automation op: {op}")),
    }
}

fn notify_refresh(core: &Service, task_id: &str) {
    core.windows.events.send(Arc::new(json!({
        "control": "automations",
        "task_id": task_id,
        "notify": false,
    })));
}
