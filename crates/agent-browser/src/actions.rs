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

pub async fn execute(
    driver: &impl BrowserDriver,
    id: u64,
    steps: Vec<Value>,
) -> Result<Outcome, String> {
    let count = steps.len()
        - usize::from(steps.len() > 1 && steps.last().is_some_and(|s| s["action"] == "read"));
    let mut output = String::new();
    let mut paused = false;
    let mut discarded = None;
    let mut dispatched = None;
    for (done, mut step) in steps.into_iter().enumerate() {
        let wait_until = tokio::time::Instant::now()
            + Duration::from_millis(step["timeoutMs"].as_u64().unwrap_or(10000));
        let deadline = tokio::time::Instant::now() + Duration::from_secs(120);
        loop {
            let data = match driver.invoke_step(id, &step).await {
                Ok(data) => data,
                Err(error) => {
                    if done == count && step["action"] == "read" {
                        if let Some(action) = dispatched {
                            return Ok(Outcome::ActionInterrupted {
                                action,
                                completed: done,
                                discarded: 0,
                            });
                        }
                    }
                    return Err(error);
                }
            };
            dispatched = match step["action"].as_str() {
                Some("click") if data["clickDispatched"] == true => Some("click"),
                Some("press") if data["actionDispatched"] == true => Some("press"),
                Some("submit") if data["actionDispatched"] == true => Some("submit"),
                _ => None,
            };
            if let Some(action) = dispatched.filter(|_| data["pageChanged"] == true) {
                return Ok(Outcome::ActionInterrupted {
                    action,
                    completed: done + 1,
                    discarded: count.saturating_sub(done + 1),
                });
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
                    if step["waitForPage"] != true {
                        discarded = Some(if reason == "private" {
                            "private_input"
                        } else {
                            "user_input"
                        });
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
                discarded = Some("page_changed");
                step = json!({"action":"read"});
                continue;
            }
            if let Some(bytes) = data["download"].as_str() {
                if step["action"] != "download" {
                    return Err("Invalid download response".into());
                }
                return Ok(Outcome::Download(bytes.into()));
            }
            output = data["result"]
                .as_str()
                .filter(|s| s.len() <= 65536)
                .ok_or("Invalid or oversized page result")?
                .to_owned();
            if step["action"] == "navigate" {
                return Ok(Outcome::Navigate(step));
            }
            break;
        }
        if discarded.is_some() {
            output=json!({"status":"interrupted","completedSteps":done,"discardedSteps":count.saturating_sub(done),"reason":discarded,"snapshot":serde_json::from_str::<Value>(&output).unwrap_or_else(|_|json!(output))}).to_string();
            break;
        }
    }
    Ok(Outcome::Text(output))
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
                "read" if self.0.lock().unwrap().first().is_some_and(|x| x == "click") => {
                    Err("page changed".into())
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
    async fn private_input_discards_the_batch_and_recovers_with_a_new_snapshot() {
        let driver = Driver::default();
        let result = execute(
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
        assert_eq!(*driver.0.lock().unwrap(), ["fill", "read"]);
    }
}
