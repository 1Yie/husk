//! The driver executes exactly one step at a time. It owns the native handle
//! and revalidates the bound turn before and after every asynchronous call.
use super::*;
use std::time::Duration;

#[async_trait::async_trait]
pub trait BrowserDriver: Send + Sync {
    async fn invoke_step(&self, id: u64, step: &Value) -> Result<Value, String>;
    fn activity(&self, id: u64, status: &str);
}

pub enum Outcome {
    Text(String),
    Navigate(Value),
    Download(String),
    ActionInterrupted {
        action: &'static str,
        completed: usize,
        discarded: usize,
    },
}

#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
pub struct StepRecord {
    pub index: usize,
    pub status: &'static str,
    pub action: String,
    pub summary: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

const MAX_SUMMARY_TEXT: usize = 200;
const DEFAULT_DRAG_MS: u64 = 300;
const MAX_DRAG_STEPS: u32 = 30;

fn clip_quoted(text: &str) -> String {
    let total = text.chars().count();
    if total > MAX_SUMMARY_TEXT {
        let clipped: String = text.chars().take(MAX_SUMMARY_TEXT).collect();
        format!("{clipped:?} ({total} chars)")
    } else {
        format!("{text:?}")
    }
}

fn target_ref(step: &Value, key: &str) -> Option<String> {
    let raw = step.get(key)?;
    if let Some(s) = raw.as_str() {
        return Some(s.to_owned());
    }
    raw.get("ref")
        .and_then(|v| v.as_str())
        .or_else(|| raw.get("text").and_then(|v| v.as_str()))
        .or_else(|| raw.get("role").and_then(|v| v.as_str()))
        .map(ToOwned::to_owned)
}

fn step_summary(step: &Value) -> String {
    let action = step["action"].as_str().unwrap_or("");
    let target = target_ref(step, "target");
    match action {
        "fill" => format!(
            "fill {} {}",
            target.unwrap_or_default(),
            clip_quoted(step["value"].as_str().unwrap_or(""))
        )
        .trim()
        .to_owned(),
        "select" => format!(
            "select {} {}",
            target.unwrap_or_default(),
            clip_quoted(step["options"].as_str().unwrap_or(""))
        )
        .trim()
        .to_owned(),
        "assert_text" => format!(
            "assert_text {} {}",
            target.unwrap_or_default(),
            clip_quoted(step["text"].as_str().unwrap_or(""))
        )
        .trim()
        .to_owned(),
        "press" => format!(
            "press {} {:?}",
            target.unwrap_or_default(),
            step["key"].as_str().unwrap_or("")
        )
        .trim()
        .to_owned(),
        "scroll" => {
            let mut parts = Vec::new();
            if let Some(t) = target {
                parts.push(t);
            }
            if let Some(dy) = step["deltaY"].as_i64() {
                parts.push(format!("deltaY={dy}"));
            }
            if let Some(dx) = step["deltaX"].as_i64() {
                parts.push(format!("deltaX={dx}"));
            }
            format!("scroll {}", parts.join(" ")).trim().to_owned()
        }
        "hover" => {
            let mut parts = Vec::new();
            if let Some(t) = target {
                parts.push(t);
            }
            if let Some(ms) = step["durationMs"].as_u64() {
                parts.push(format!("{ms}ms"));
            }
            format!("hover {}", parts.join(" ")).trim().to_owned()
        }
        "drag" => {
            let from = target.unwrap_or_default();
            let to = target_ref(step, "to").unwrap_or_default();
            let timing = step["durationMs"]
                .as_u64()
                .map(|ms| format!(" {ms}ms"))
                .unwrap_or_default();
            format!("drag {from} → {to}{timing}")
        }
        "wait_for" => format!(
            "wait_for {} {}",
            target.unwrap_or_default(),
            step["state"].as_str().unwrap_or("visible")
        )
        .trim()
        .to_owned(),
        "wait_for_load" => "wait_for_load".to_owned(),
        _ => match target {
            Some(t) => format!("{action} {t}"),
            None => action.to_owned(),
        },
    }
}

fn drag_plan(duration_ms: Option<u64>) -> (u32, Duration) {
    let total_ms = duration_ms.unwrap_or(DEFAULT_DRAG_MS).clamp(1, 10_000);
    let steps = (total_ms / 30).clamp(2, u64::from(MAX_DRAG_STEPS)) as u32;
    let step_wait = Duration::from_micros(((total_ms * 1000) / u64::from(steps)).max(1000));
    (steps, step_wait)
}

async fn run_drag(driver: &impl BrowserDriver, id: u64, step: &Value) -> Result<Value, String> {
    let start_step = json!({
        "action": "drag_start",
        "target": step["target"],
        "to": step["to"],
    });
    let start = driver.invoke_step(id, &start_step).await?;
    if start["wait"].is_string() || start["interrupted"] == true {
        return Ok(start);
    }
    let result = finish_drag(driver, id, step, &start).await;
    if !matches!(&result, Ok(reply) if reply["result"].is_string()) {
        let _ = driver
            .invoke_step(id, &json!({"action":"drag_cancel"}))
            .await;
    }
    result
}

async fn finish_drag(
    driver: &impl BrowserDriver,
    id: u64,
    step: &Value,
    start: &Value,
) -> Result<Value, String> {
    let from = start["from"].as_array().ok_or("Missing drag start point")?;
    let to = start["to"].as_array().ok_or("Missing drag end point")?;
    let (fx, fy) = (
        from.first()
            .and_then(Value::as_f64)
            .ok_or("Invalid drag start")?,
        from.get(1)
            .and_then(Value::as_f64)
            .ok_or("Invalid drag start")?,
    );
    let (tx, ty) = (
        to.first()
            .and_then(Value::as_f64)
            .ok_or("Invalid drag end")?,
        to.get(1)
            .and_then(Value::as_f64)
            .ok_or("Invalid drag end")?,
    );
    let (move_steps, step_wait) = drag_plan(step["durationMs"].as_u64());
    for i in 1..=move_steps {
        let ratio = f64::from(i) / f64::from(move_steps);
        let x = fx + (tx - fx) * ratio;
        let y = fy + (ty - fy) * ratio;
        let moved = driver
            .invoke_step(id, &json!({"action":"drag_move","x":x,"y":y}))
            .await?;
        if moved["wait"].is_string() || moved["interrupted"] == true {
            return Ok(moved);
        }
        tokio::time::sleep(step_wait).await;
    }
    driver
        .invoke_step(id, &json!({"action":"drag_end","x":tx,"y":ty}))
        .await
}

fn fill_skipped(records: &mut Vec<StepRecord>, action_steps: &[Value], from: usize) {
    for (idx, step) in action_steps.iter().enumerate().skip(from) {
        records.push(StepRecord {
            index: idx + 1,
            status: "skipped",
            action: step["action"].as_str().unwrap_or("").to_owned(),
            summary: step_summary(step),
            error: None,
        });
    }
}

pub async fn execute(
    driver: &impl BrowserDriver,
    id: u64,
    steps: Vec<Value>,
) -> Result<Outcome, String> {
    execute_batch(driver, id, steps).await.map(|(out, _)| out)
}

pub async fn execute_batch(
    driver: &impl BrowserDriver,
    id: u64,
    steps: Vec<Value>,
) -> Result<(Outcome, Vec<StepRecord>), String> {
    let count = steps.len()
        - usize::from(steps.len() > 1 && steps.last().is_some_and(|s| s["action"] == "read"));
    let action_steps: Vec<Value> = steps.iter().take(count).cloned().collect();
    let mut records = Vec::with_capacity(count);
    let mut output = String::new();
    let mut paused = false;
    let mut discarded = None;
    let mut dispatched = None;
    for (done, mut step) in steps.into_iter().enumerate() {
        let wait_until = tokio::time::Instant::now()
            + Duration::from_millis(step["timeoutMs"].as_u64().unwrap_or(10000));
        let deadline = tokio::time::Instant::now() + Duration::from_secs(120);
        let original_action = step["action"].as_str().unwrap_or("").to_owned();
        let original_summary = step_summary(&step);
        let hover_ms = if original_action == "hover" {
            step["durationMs"].as_u64()
        } else {
            None
        };
        loop {
            let reply = if step["action"] == "drag" {
                run_drag(driver, id, &step).await
            } else {
                driver.invoke_step(id, &step).await
            };
            let mut data = match reply {
                Ok(data) => data,
                Err(error) => {
                    if done == count && step["action"] == "read" {
                        if let Some(action) = dispatched {
                            return Ok((
                                Outcome::ActionInterrupted {
                                    action,
                                    completed: done,
                                    discarded: 0,
                                },
                                records,
                            ));
                        }
                    }
                    return Err(error);
                }
            };
            if step["action"] == "scroll"
                && data["deltaX"].is_number()
                && data["deltaY"].is_number()
            {
                step["deltaX"] = data["deltaX"].clone();
                step["deltaY"] = data["deltaY"].clone();
                if step["deltaX"] == 0 && step["deltaY"] == 0 {
                    data["interrupted"] = json!(true);
                }
            }
            // A read may wait for the user or for navigation several times.
            // Keep the previous dispatch confirmation until that observation resolves.
            dispatched = match step["action"].as_str() {
                Some("read") => dispatched,
                Some("click") if data["clickDispatched"] == true => Some("click"),
                Some("press") if data["actionDispatched"] == true => Some("press"),
                Some("submit") if data["actionDispatched"] == true => Some("submit"),
                _ => None,
            };
            if let Some(action) =
                dispatched.filter(|_| step["action"] != "read" && data["pageChanged"] == true)
            {
                if done < count {
                    records.push(StepRecord {
                        index: done + 1,
                        status: "ok",
                        action: original_action.clone(),
                        summary: original_summary.clone(),
                        error: None,
                    });
                    fill_skipped(&mut records, &action_steps, done + 1);
                }
                return Ok((
                    Outcome::ActionInterrupted {
                        action,
                        completed: done + 1,
                        discarded: count.saturating_sub(done + 1),
                    },
                    records,
                ));
            }
            if let Some(reason) = data["wait"].as_str() {
                if tokio::time::Instant::now() >= deadline {
                    return Err("Timed out waiting for user input to finish".into());
                }
                if matches!(reason, "private" | "user") {
                    if !paused {
                        driver.activity(
                            id,
                            if reason == "private" {
                                "pagePrivate"
                            } else {
                                "pagePaused"
                            },
                        );
                        paused = true;
                    }
                    if discarded.is_none() && step["waitForPage"] != true {
                        let code = if reason == "private" {
                            "private_input"
                        } else {
                            "user_input"
                        };
                        discarded = Some(code);
                        if done < count {
                            records.push(StepRecord {
                                index: done + 1,
                                status: "failed",
                                action: original_action.clone(),
                                summary: original_summary.clone(),
                                error: Some(code.to_owned()),
                            });
                            fill_skipped(&mut records, &action_steps, done + 1);
                        }
                        step = json!({"action":"read"});
                    }
                } else {
                    if !matches!(reason, "load" | "element" | "download")
                        || (reason == "download" && step["action"] != "download")
                    {
                        return Err(
                            "outcome_unknown: Invalid wait response. Do not retry automatically."
                                .into(),
                        );
                    }
                    if tokio::time::Instant::now() >= wait_until {
                        return Err(format!(
                            "Timed out after {done} steps. Take a fresh snapshot."
                        ));
                    }
                }
                tokio::time::sleep(Duration::from_millis(150)).await;
                continue;
            }
            if paused {
                driver.activity(id, "pageActive");
                paused = false;
            }
            if data["interrupted"] == true {
                if discarded.is_some() {
                    return Err("Page changed. Take a fresh snapshot.".into());
                }
                let reason = if step["action"] == "scroll" && data["result"] == "No movement" {
                    "scroll_no_movement"
                } else {
                    "page_changed"
                };
                discarded = Some(reason);
                if done < count {
                    records.push(StepRecord {
                        index: done + 1,
                        status: "failed",
                        action: original_action.clone(),
                        summary: step_summary(&step),
                        error: Some(reason.to_owned()),
                    });
                    fill_skipped(&mut records, &action_steps, done + 1);
                }
                step = json!({"action":"read"});
                continue;
            }
            if let Some(bytes) = data["download"].as_str() {
                if step["action"] != "download" {
                    return Err("Invalid download response".into());
                }
                return Ok((Outcome::Download(bytes.into()), records));
            }
            output = data["result"]
                .as_str()
                .filter(|s| s.len() <= 65536)
                .ok_or("Invalid or oversized page result")?
                .to_owned();
            if step["action"] == "navigate" {
                return Ok((Outcome::Navigate(step), records));
            }
            if done < count && discarded.is_none() {
                records.push(StepRecord {
                    index: done + 1,
                    status: "ok",
                    action: original_action.clone(),
                    summary: step_summary(&step),
                    error: None,
                });
                if let Some(ms) = hover_ms {
                    tokio::time::sleep(Duration::from_millis(ms)).await;
                }
            }
            break;
        }
        if discarded.is_some() {
            output=json!({"status":"interrupted","completedSteps":done,"discardedSteps":count.saturating_sub(done),"reason":discarded,"snapshot":serde_json::from_str::<Value>(&output).unwrap_or_else(|_|json!(output))}).to_string();
            break;
        }
    }
    Ok((Outcome::Text(output), records))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[derive(Default)]
    struct Driver(Mutex<Vec<String>>);
    #[async_trait::async_trait]
    impl BrowserDriver for Driver {
        async fn invoke_step(&self, _: u64, step: &Value) -> Result<Value, String> {
            let op = step["action"].as_str().unwrap();
            self.0.lock().unwrap().push(op.into());
            match op {
                "click" if step["target"] == "@r1" => {
                    Ok(json!({"clickDispatched":true,"result":"Click dispatched"}))
                }
                "press" | "submit" => Ok(json!({"actionDispatched":true,"pageChanged":true})),
                "click" => Err("outcome_unknown".into()),
                "fill" => Ok(json!({"wait":"private"})),
                "scroll" => Ok(json!({"result":"No movement","deltaX":0,"deltaY":0})),
                "read" if self.0.lock().unwrap().first().is_some_and(|x| x == "click") => {
                    Err("page changed".into())
                }
                "read" if self.0.lock().unwrap().as_slice() == ["fill", "read"] => {
                    Ok(json!({"wait":"private"}))
                }
                "read" => Ok(json!({"result":"{}"})),
                _ => panic!("unexpected action"),
            }
        }
        fn activity(&self, _: u64, _: &str) {}
    }
    #[tokio::test]
    async fn a_failed_snapshot_preserves_the_click_receipt() {
        let driver = Driver::default();
        let result = execute(
            &driver,
            1,
            vec![
                json!({"action":"click","target":"@r1"}),
                json!({"action":"read"}),
            ],
        )
        .await
        .unwrap();
        assert!(matches!(
            result,
            Outcome::ActionInterrupted {
                action: "click",
                completed: 1,
                discarded: 0
            }
        ));
        assert_eq!(*driver.0.lock().unwrap(), ["click", "read"]);
    }
    #[tokio::test]
    async fn navigation_discards_remaining_writes() {
        for op in ["press", "submit"] {
            let driver = Driver::default();
            let outcome = execute(
                &driver,
                1,
                vec![
                    json!({"action":op}),
                    json!({"action":"click"}),
                    json!({"action":"read"}),
                ],
            )
            .await
            .unwrap();
            assert!(
                matches!(outcome, Outcome::ActionInterrupted {action, completed:1, discarded:1} if action == op)
            );
            assert_eq!(*driver.0.lock().unwrap(), [op]);
        }
    }
    #[tokio::test]
    async fn a_lost_write_reply_is_never_retried() {
        let driver = Driver::default();
        let result = execute(
            &driver,
            1,
            vec![json!({"action":"click"}), json!({"action":"click"})],
        )
        .await;
        assert!(matches!(result,Err(ref error) if error=="outcome_unknown"));
        assert_eq!(*driver.0.lock().unwrap(), ["click"]);
    }
    #[tokio::test]
    async fn scroll_at_boundary_does_not_run_remaining_writes() {
        let driver = Driver::default();
        let (out, records) = execute_batch(
            &driver,
            1,
            vec![
                json!({"action":"scroll","deltaY":100}),
                json!({"action":"click","target":"@r1"}),
            ],
        )
        .await
        .unwrap();
        let Outcome::Text(text) = out else { panic!() };
        assert!(text.contains("scroll_no_movement"));
        assert_eq!(records.len(), 2);
        assert_eq!(records[0].summary, "scroll deltaY=0 deltaX=0");
        assert_eq!(records[1].status, "skipped");
        assert!(!driver.0.lock().unwrap().iter().any(|s| s == "click"));
    }

    #[tokio::test]
    async fn private_input_discards_the_batch_and_recovers_with_a_new_snapshot() {
        let driver = Driver::default();
        let (result, records) = execute_batch(
            &driver,
            1,
            vec![json!({"action":"fill"}), json!({"action":"click"})],
        )
        .await
        .unwrap();
        let Outcome::Text(text) = result else {
            panic!()
        };
        let reply: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(reply["discardedSteps"], 2);
        assert_eq!(reply["reason"], "private_input");
        assert_eq!(records.len(), 2);
        assert_eq!(*driver.0.lock().unwrap(), ["fill", "read", "read"]);
    }

    #[tokio::test]
    async fn execute_batch_records_summaries_and_drives_drag_interpolation() {
        #[derive(Default)]
        struct DragDriver(Mutex<Vec<String>>);
        #[async_trait::async_trait]
        impl BrowserDriver for DragDriver {
            async fn invoke_step(&self, _: u64, step: &Value) -> Result<Value, String> {
                let op = step["action"].as_str().unwrap();
                self.0.lock().unwrap().push(op.into());
                match op {
                    "fill" => Ok(json!({"result":"Filled"})),
                    "drag_start" => {
                        Ok(json!({"from":[10.0, 20.0],"to":[110.0, 70.0],"result":"Drag started"}))
                    }
                    "drag_move" => Ok(json!({"result":"Drag moved"})),
                    "drag_end" => Ok(json!({"result":"Drag ended"})),
                    "read" if self.0.lock().unwrap().as_slice() == ["fill", "read"] => {
                        Ok(json!({"wait":"private"}))
                    }
                    "read" => Ok(json!({"result":"{}"})),
                    _ => Err(format!("unexpected {op}")),
                }
            }
            fn activity(&self, _: u64, _: &str) {}
        }
        let driver = DragDriver::default();
        let (out, records) = execute_batch(
            &driver,
            1,
            vec![
                json!({"action":"fill","target":{"ref":"@r1"},"value":"hello"}),
                json!({"action":"drag","target":{"ref":"@r2"},"to":{"ref":"@r3"},"durationMs":60}),
                json!({"action":"read"}),
            ],
        )
        .await
        .unwrap();
        assert!(matches!(out, Outcome::Text(_)));
        assert_eq!(records.len(), 2);
        assert_eq!(records[0].summary, "fill @r1 \"hello\"");
        assert_eq!(records[1].summary, "drag @r2 → @r3 60ms");
        let calls = driver.0.lock().unwrap();
        assert_eq!(calls.first().map(String::as_str), Some("fill"));
        assert_eq!(calls.get(1).map(String::as_str), Some("drag_start"));
        assert_eq!(
            calls.iter().filter(|s| s.as_str() == "drag_move").count(),
            2
        );
        assert_eq!(calls.get(4).map(String::as_str), Some("drag_end"));
        assert_eq!(calls.last().map(String::as_str), Some("read"));
    }
}
