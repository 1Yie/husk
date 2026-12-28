//! Engine-level guarantees of the `computer` approval path, driven through a
//! real `run_turn`: what the approval card shows, that a session grant does
//! not cover `launch`, and that long tasks retain their permission checks.

use std::sync::{Arc, Mutex};

use agent_capabilities::{DesktopCtx, UiCtx, WorkspaceCtx};
use agent_computer::ui::{Action, Request, UiApp, UiBackend, UiSnapshot};
use agent_ipc::UiEvent;
use agent_kernel::engine::{Engine, EngineIo};
use agent_kernel::permissions::{PermissionGate, PermissionMode};
use agent_kernel::tools::ToolCtx;
use husk_llm::types::{ChatMessage, StreamChunk};

use agent_testkit::ScriptedProvider;

/// Records every input call so a test can say what actually reached the
/// desktop, and what did not.
#[derive(Default)]
struct Recorder {
    /// Shared so the approval callback can write into the same log.
    calls: Arc<Mutex<Vec<String>>>,
    switch_window_after: Mutex<Option<String>>,
    refuse_prepare: bool,
}

impl Recorder {
    fn shared_log(&self) -> Arc<Mutex<Vec<String>>> {
        self.calls.clone()
    }
}

#[async_trait::async_trait]
impl agent_computer::DesktopBackend for Recorder {
    fn id(&self) -> &'static str {
        "recorder"
    }
    async fn foreground_window(&self) -> anyhow::Result<(u32, u64)> {
        let trigger = self.switch_window_after.lock().unwrap();
        let switched = trigger
            .as_ref()
            .is_some_and(|entry| self.calls.lock().unwrap().contains(entry));
        Ok((42, if switched { 2 } else { 1 }))
    }
    async fn screenshot(
        &self,
        dest: &std::path::Path,
    ) -> anyhow::Result<agent_computer::ScreenshotMeta> {
        Ok(agent_computer::ScreenshotMeta {
            path: dest.to_path_buf(),
            display: [10, 10],
            image: [10, 10],
        })
    }
    async fn click(&self, _b: agent_computer::MouseButton, at: [i32; 2]) -> anyhow::Result<()> {
        self.calls.lock().unwrap().push(format!("click {at:?}"));
        Ok(())
    }
    async fn double_click(&self, _at: [i32; 2]) -> anyhow::Result<()> {
        Ok(())
    }
    async fn move_to(&self, _at: [i32; 2]) -> anyhow::Result<()> {
        Ok(())
    }
    async fn drag(&self, _f: [i32; 2], _t: [i32; 2]) -> anyhow::Result<()> {
        Ok(())
    }
    async fn type_text(&self, t: &str) -> anyhow::Result<()> {
        self.calls.lock().unwrap().push(format!("type {t}"));
        Ok(())
    }
    async fn key(&self, _c: &str, _h: Option<u64>) -> anyhow::Result<()> {
        Ok(())
    }
    async fn scroll(
        &self,
        _d: agent_computer::ScrollDir,
        _a: i32,
        _at: Option<[i32; 2]>,
    ) -> anyhow::Result<()> {
        Ok(())
    }
    async fn cursor_position(&self) -> anyhow::Result<[i32; 2]> {
        Ok([0, 0])
    }
    async fn launch_app(&self, command: &str) -> anyhow::Result<()> {
        self.calls.lock().unwrap().push(format!("launch {command}"));
        Ok(())
    }
    async fn prepare(&self) -> anyhow::Result<()> {
        self.calls.lock().unwrap().push("prepare".into());
        if self.refuse_prepare {
            anyhow::bail!("input access was refused");
        }
        Ok(())
    }
}

fn done() -> StreamChunk {
    StreamChunk::Done {
        prompt_tokens: None,
        completion_tokens: None,
        cached_tokens: None,
    }
}

/// One assistant round that issues the given `computer` calls.
fn round(calls: &[serde_json::Value]) -> Vec<StreamChunk> {
    let mut v: Vec<StreamChunk> = calls
        .iter()
        .enumerate()
        .map(|(i, a)| StreamChunk::ToolCallDelta {
            slot: i,
            id: Some(format!("call_{i}")),
            name: Some("computer".into()),
            args_delta: a.to_string(),
        })
        .collect();
    v.push(done());
    v
}

struct Rig {
    engine: Engine,
    desk: Arc<Recorder>,
    dir: tempfile::TempDir,
}

impl Rig {
    fn desk_log(&self) -> Arc<Mutex<Vec<String>>> {
        self.desk.shared_log()
    }
}

fn rig(mode: &str, grant: &[&str], scripts: Vec<Vec<StreamChunk>>) -> Rig {
    rig_with(mode, grant, scripts, false)
}

fn rig_with(
    mode: &str,
    grant: &[&str],
    scripts: Vec<Vec<StreamChunk>>,
    refuse_prepare: bool,
) -> Rig {
    let dir = tempfile::tempdir().unwrap();
    let desk = Arc::new(Recorder {
        refuse_prepare,
        ..Default::default()
    });
    let stub = Arc::new(ScriptedProvider::new());
    for s in scripts {
        stub.push_script(s);
    }
    stub.script_text("done");
    let mut ctx = ToolCtx::new()
        .with_workspace(dir.path())
        .with_ui_backend(desk.clone())
        .with_desktop(desk.clone());
    ctx.ext
        .insert_shared(Arc::new(husk_device::control::ControlScope::new(|| true)));
    let ctx = Arc::new(ctx);
    let mut engine = Engine::new(
        stub,
        Arc::new(husk_host::session::base_registries().0),
        ctx.clone(),
        "test-model",
        0.0,
    );
    // Use the same product policy as a live session.
    engine.set_policy(Box::new(husk_coding::policy::CodingPolicy::from_ctx(&ctx)));
    let mut gate = PermissionGate::from_mode_str(mode).with_policy(
        "computer",
        Arc::new(husk_coding::computer_policy::ComputerPolicy),
    );
    for g in grant {
        gate.allow_tool_for_session(g);
    }
    engine.set_permissions(gate);
    engine.set_agent_mode("build");
    Rig { engine, desk, dir }
}

/// Run one turn; `answer` is called for every approval card with
/// `(tool, diff)` and returns the verdict. Returns `(history, cards)`.
async fn run(
    r: &mut Rig,
    answer: impl Fn(&str, &str) -> bool + Send + Sync + 'static,
) -> (Vec<ChatMessage>, Vec<(String, String)>) {
    let (ui_tx, mut ui_rx) = agent_kernel::channels::UiSink::channel();
    let (_steer_tx, steer_rx) = tokio::sync::mpsc::channel(4);
    let mut io = EngineIo {
        ui_tx,
        steer_rx,
        notice_rx: tokio::sync::mpsc::channel(4).1,
        cancel: Arc::new(std::sync::atomic::AtomicBool::new(false)),
    };
    let slot = r.engine.decision_slot();
    let cards = Arc::new(Mutex::new(Vec::<(String, String)>::new()));
    let cards2 = cards.clone();
    // Cards and input share one log, so a test can assert their order.
    let card_log = Some(r.desk_log());
    let pump = tokio::spawn(async move {
        while let Some(ev) = ui_rx.recv().await {
            if let UiEvent::ApprovalRequested {
                request_id,
                tool_name,
                diff,
                ..
            } = ev
            {
                if let Some(log) = &card_log {
                    log.lock().unwrap().push(format!("card {tool_name}"));
                }
                let ok = answer(&tool_name, &diff);
                cards2.lock().unwrap().push((tool_name, diff));
                *slot.lock().unwrap() = Some((
                    request_id,
                    agent_kernel::tools::registry::ToolVerdict {
                        approved: ok,
                        action: None,
                    },
                ));
            }
        }
    });
    let mut history = vec![ChatMessage::system("kernel")];
    r.engine
        .run_turn(&mut io, &mut history, "go".into())
        .await
        .expect("turn completes");
    // The engine/ctx may still hold sink clones, so the channel never closes
    // by itself: give the pump a moment to drain what is queued, then stop it.
    drop(io);
    let _ = tokio::time::timeout(std::time::Duration::from_millis(200), pump).await;
    let cards = cards.lock().unwrap().clone();
    (history, cards)
}

/// What actually reached the desktop, in order: the control events
/// (`prepare`, `card …`) share the log but are not input.
fn actions(r: &Rig) -> Vec<String> {
    r.desk
        .calls
        .lock()
        .unwrap()
        .iter()
        .filter(|e| *e != "prepare" && !e.starts_with("card "))
        .cloned()
        .collect()
}

fn tool_results(h: &[ChatMessage]) -> Vec<String> {
    h.iter()
        .filter(|m| m.role == husk_llm::Role::Tool)
        .map(|m| m.content.clone().unwrap_or_default())
        .collect()
}

/// The card must show what will be typed/launched, not just the action name —
/// otherwise "allow for this session" is a blind signature.
#[tokio::test]
async fn approval_card_shows_the_text_and_command() {
    let mut r = rig(
        "default",
        &[],
        vec![round(&[
            serde_json::json!({"action": "type", "text": "echo pwned\n"}),
            serde_json::json!({"action": "launch", "text": "kwrite /etc/hosts"}),
        ])],
    );
    let (_h, cards) = run(&mut r, |_, _| false).await;
    let diffs: Vec<&str> = cards.iter().map(|c| c.1.as_str()).collect();
    assert_eq!(
        diffs,
        ["type \"echo pwned\\n\"", "launch \"kwrite /etc/hosts\""]
    );
    assert!(actions(&r).is_empty(), "denied: nothing ran");
}

/// A session grant lets clicks and typing through without a card, but
/// `launch` still asks — and runs only when approved.
#[tokio::test]
async fn session_grant_does_not_cover_launch() {
    let calls = [
        serde_json::json!({"action": "left_click", "coordinate": [1, 2]}),
        serde_json::json!({"action": "launch", "text": "kwrite a.txt"}),
        serde_json::json!({"action": "type", "text": "hi"}),
    ];

    // Denied card: click + type run, launch does not.
    let mut r = rig("default", &["computer"], vec![round(&calls)]);
    let (_h, cards) = run(&mut r, |_, _| false).await;
    assert_eq!(cards.len(), 1, "only launch asks: {cards:?}");
    assert_eq!(cards[0].1, "launch \"kwrite a.txt\"");
    assert_eq!(
        actions(&r),
        ["click [1, 2]".to_string(), "type hi".to_string()]
    );

    // Approved card: launch runs too, in order.
    let mut r = rig("default", &["computer"], vec![round(&calls)]);
    let (_h, cards) = run(&mut r, |_, _| true).await;
    assert_eq!(cards.len(), 1);
    assert_eq!(
        actions(&r),
        [
            "click [1, 2]".to_string(),
            "launch kwrite a.txt".to_string(),
            "type hi".to_string()
        ]
    );
}

/// An explicit `computer:launch` allow rule pre-approves it.
#[tokio::test]
async fn explicit_launch_rule_skips_the_card() {
    let mut r = rig(
        "default",
        &["computer", "computer:launch"],
        vec![round(&[
            serde_json::json!({"action": "launch", "text": "kwrite"}),
        ])],
    );
    let (_h, cards) = run(&mut r, |_, _| false).await;
    assert!(cards.is_empty());
    assert_eq!(actions(&r), ["launch kwrite".to_string()]);
}

/// A fresh temporary grant cannot be installed in unattended mode.
#[tokio::test]
async fn launch_is_denied_under_dont_ask() {
    let mut r = rig(
        "dontAsk",
        &["computer"],
        vec![round(&[
            serde_json::json!({"action": "launch", "text": "kwrite"}),
        ])],
    );
    let (h, cards) = run(&mut r, |_, _| true).await;
    assert!(cards.is_empty());
    assert!(actions(&r).is_empty());
    assert!(
        tool_results(&h)[0].contains("approval"),
        "{:?}",
        tool_results(&h)
    );
}

#[tokio::test]
async fn distinct_inputs_continue_past_sixty_calls() {
    let calls: Vec<_> = (0..75)
        .map(|i| serde_json::json!({"action": "left_click", "coordinate": [i, i]}))
        .collect();
    let mut r = rig("default", &["computer"], vec![round(&calls)]);
    let (history, cards) = run(&mut r, |_, _| false).await;
    assert!(cards.is_empty());
    assert_eq!(actions(&r).len(), calls.len());
    assert_eq!(tool_results(&history).len(), calls.len());
}

/// Switching permission mode in place keeps the session grant (the gate used
/// to be rebuilt, silently dropping it while the overlay stayed up).
#[tokio::test]
async fn mode_switch_keeps_the_session_grant() {
    let mut r = rig(
        "default",
        &["computer"],
        vec![round(&[
            serde_json::json!({"action": "left_click", "coordinate": [3, 4]}),
        ])],
    );
    {
        let slot = r.engine.permissions_writer();
        slot.write()
            .unwrap()
            .set_mode(PermissionMode::from_str("acceptEdits"));
    }
    let (_h, cards) = run(&mut r, |_, _| false).await;
    assert!(cards.is_empty(), "grant survived the switch: {cards:?}");
    assert_eq!(actions(&r), ["click [3, 4]".to_string()]);
    let _ = &r.dir;
}

/// The desktop grant is requested BEFORE the in-app approval card, so the
/// system prompt comes first and the card is never followed by a surprise.
#[tokio::test]
async fn desktop_grant_is_requested_before_the_approval_card() {
    let mut r = rig(
        "default",
        &[],
        vec![round(&[
            serde_json::json!({"action": "left_click", "coordinate": [1, 2]}),
        ])],
    );
    let log = r.desk_log();
    let (_h, cards) = run(&mut r, |_, _| true).await;
    assert_eq!(cards.len(), 1);
    let order = log.lock().unwrap().clone();
    let prepare = order
        .iter()
        .position(|e| e == "prepare")
        .expect("prepare ran");
    let card = order
        .iter()
        .position(|e| e.starts_with("card "))
        .expect("card shown");
    assert!(prepare < card, "prepare must precede the card: {order:?}");
    let clicks = r
        .desk
        .calls
        .lock()
        .unwrap()
        .iter()
        .filter(|e| e.starts_with("click"))
        .count();
    assert_eq!(clicks, 1, "the approved click ran once");
}

/// If the grant is refused, the approval card is never shown and nothing runs.
#[tokio::test]
async fn refused_grant_skips_the_approval_card() {
    let mut r = rig_with(
        "default",
        &[],
        vec![round(&[
            serde_json::json!({"action": "left_click", "coordinate": [1, 2]}),
        ])],
        true,
    );
    let (h, cards) = run(&mut r, |_, _| true).await;
    assert!(
        cards.is_empty(),
        "no card for an action that cannot run: {cards:?}"
    );
    assert!(actions(&r).is_empty(), "refused grant: no input ran");
    assert!(
        tool_results(&h)[0].contains("computer control unavailable"),
        "{:?}",
        tool_results(&h)
    );
}

#[tokio::test]
async fn desktop_actions_still_work_after_other_tools() {
    let bash_calls: Vec<serde_json::Value> = (0..70)
        .map(|i| serde_json::json!({"command": format!("echo {i}")}))
        .collect();
    let mut bash_round: Vec<StreamChunk> = bash_calls
        .iter()
        .enumerate()
        .map(|(i, a)| StreamChunk::ToolCallDelta {
            slot: i,
            id: Some(format!("bash_{i}")),
            name: Some("bash".into()),
            args_delta: a.to_string(),
        })
        .collect();
    bash_round.push(done());
    let desk_round = round(&[
        serde_json::json!({"action": "left_click", "coordinate": [1, 1]}),
        serde_json::json!({"action": "left_click", "coordinate": [2, 2]}),
        serde_json::json!({"action": "left_click", "coordinate": [3, 3]}),
    ]);
    let mut r = rig(
        "default",
        &["computer", "bash"],
        vec![bash_round, desk_round],
    );
    let (_h, _cards) = run(&mut r, |_, _| true).await;

    assert_eq!(
        actions(&r).len(),
        3,
        "desktop actions after bash calls: {:?}",
        actions(&r)
    );
}

#[async_trait::async_trait]
impl UiBackend for Recorder {
    async fn apps(&self) -> anyhow::Result<Vec<UiApp>> {
        unreachable!()
    }
    async fn snapshot(&self, _: &str) -> anyhow::Result<UiSnapshot> {
        unreachable!()
    }
    async fn perform(
        &self,
        req: Request,
        _: Option<Arc<std::sync::atomic::AtomicBool>>,
    ) -> anyhow::Result<()> {
        let action = match req.action {
            Action::Click(..) => "click",
            Action::Key(_) => "key",
            Action::Type(_) => "type",
            _ => panic!("unexpected application input"),
        };
        self.calls
            .lock()
            .unwrap()
            .push(format!("{} {} {action}", req.app, req.snapshot_id));
        tokio::time::advance(std::time::Duration::from_secs(2)).await;
        Ok(())
    }
}

// Quiet session 53 stopped at the eighth document. Simulate twenty distinct
// snapshot IDs and eight input steps per item, spanning over five minutes.
#[tokio::test(start_paused = true)]
async fn twenty_documents_continue_across_batches_and_elapsed_time() {
    let scripts = (1..=20)
        .map(|doc| {
            let steps = serde_json::json!([
                {"action":"left_click","coordinate":[10,10]},
                {"action":"key","text":"super+a"},
                {"action":"type","text":format!("title {doc}")},
                {"action":"left_click","coordinate":[20,20]},
                {"action":"type","text":format!("body {doc}")},
                {"action":"left_click","coordinate":[30,30]},
                {"action":"left_click","coordinate":[40,40]},
                {"action":"left_click","coordinate":[50,50]}
            ]);
            let mut script =
                round(&[serde_json::json!({"app":"Quiet","snapshot_id":doc,"actions":steps})]);
            if let StreamChunk::ToolCallDelta { id, .. } = &mut script[0] {
                *id = Some(format!("doc_{doc}"));
            }
            script
        })
        .collect();
    let mut r = rig("default", &["computer"], scripts);
    let started = tokio::time::Instant::now();
    let (history, cards) = run(&mut r, |_, _| false).await;
    assert!(cards.is_empty());
    let delivered = actions(&r);
    assert_eq!(delivered.len(), 160);
    assert_eq!(delivered.last().unwrap(), "Quiet 20 click");
    assert!(started.elapsed().as_secs() >= 320);
    let receipts = tool_results(&history);
    assert_eq!(receipts.len(), 20);
    for receipt in receipts {
        let data: serde_json::Value = serde_json::from_str(&receipt).unwrap();
        assert_eq!(data["completedSteps"], 8);
        assert_eq!(data["status"], "completed");
    }
}

#[tokio::test(start_paused = true)]
async fn long_sequence_is_validated_in_full_before_delivery() {
    let mut steps: Vec<_> = (0..80)
        .map(|i| serde_json::json!({"action":"type","text":format!("step{i}")}))
        .collect();
    let valid = serde_json::json!({"actions": steps});
    steps.push(serde_json::json!({"action":"launch", "text":"Editor"}));
    let invalid = serde_json::json!({"actions": steps});
    let mut r = rig("default", &["computer"], vec![round(&[valid, invalid])]);
    let (history, _) = run(&mut r, |_, _| false).await;
    assert_eq!(actions(&r).len(), 80);
    assert!(tool_results(&history).last().unwrap().contains("launch"));
}

#[tokio::test(start_paused = true)]
async fn long_sequence_stops_at_window_change_and_reports_progress() {
    let steps: Vec<_> = (1..=80)
        .map(|i| serde_json::json!({"action":"type","text":format!("step{i}")}))
        .collect();
    let batch = serde_json::json!({"actions": steps});
    let mut r = rig("default", &["computer"], vec![round(&[batch])]);
    *r.desk.switch_window_after.lock().unwrap() = Some("type step65".into());
    let (history, _) = run(&mut r, |_, _| false).await;
    let delivered = actions(&r);
    assert_eq!(delivered.len(), 65);
    assert_eq!(delivered.last().unwrap(), "type step65");
    let receipt: serde_json::Value = serde_json::from_str(&tool_results(&history)[0]).unwrap();
    assert_eq!(receipt["status"], "interrupted");
    assert_eq!(receipt["completedSteps"], 65);
    assert_eq!(receipt["discardedSteps"], 15);
    assert!(receipt["error"]
        .as_str()
        .unwrap()
        .contains("foreground window changed"));
    assert_eq!(receipt["steps"][65]["status"], "failed");
    assert_eq!(receipt["steps"][66]["status"], "skipped");
}

#[tokio::test]
async fn grant_does_not_silently_authorize_app_observation() {
    for mode in ["snapshot", "screenshot", " ScreenShot "] {
        let args = serde_json::json!({"action":"left_click","app":"Editor","snapshot_id":1,"element":1,"observe":mode});
        let mut r = rig("default", &["computer"], vec![round(&[args])]);
        let (_, cards) = run(&mut r, |_, _| false).await;
        assert_eq!(cards.len(), 1);
        assert!(cards[0].1.contains("observe="));
        assert!(actions(&r).is_empty());
    }
}

husk_store::isolate_test_storage!();
