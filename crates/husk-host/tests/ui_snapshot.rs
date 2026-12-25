use std::sync::{
    atomic::{AtomicBool, AtomicUsize, Ordering},
    Arc,
};

use agent_capabilities::{UiCtx, UiSlot, WorkspaceCtx};
use agent_computer::ui::{UiApp, UiBackend, UiSnapshot};
use agent_ipc::UiEvent;
use agent_kernel::engine::{Engine, EngineIo};
use agent_kernel::permissions::PermissionGate;
use agent_kernel::tools::{registry::ToolVerdict, ToolCtx};
use agent_llm::types::{ChatMessage, StreamChunk};
use agent_testkit::ScriptedProvider;
use husk_host::session::base_registries;

#[derive(Default)]
struct Fake(AtomicUsize);

#[async_trait::async_trait]
impl UiBackend for Fake {
    async fn perform(
        &self,
        request: agent_computer::ui::Request,
        _: Option<Arc<AtomicBool>>,
    ) -> anyhow::Result<()> {
        assert_eq!(request.app, "KWrite");
        self.0.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }

    async fn apps(&self) -> anyhow::Result<Vec<UiApp>> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Ok(Vec::new())
    }

    async fn snapshot(&self, app: &str) -> anyhow::Result<UiSnapshot> {
        assert_eq!(app, "KWrite");
        self.0.fetch_add(1, Ordering::SeqCst);
        Ok(UiSnapshot {
            snapshot_id: 1,
            nodes: Vec::new(),
            truncated: false,
            notes: Vec::new(),
        })
    }
}

#[test]
fn only_parent_has_tool_and_backend() {
    let (parent, child) = base_registries();
    assert!(parent.spec("ui_snapshot").unwrap().readonly);
    assert!(child.spec("ui_snapshot").is_none());
    assert!(child.readonly_only().spec("ui_snapshot").is_none());
    let ctx = ToolCtx::new().with_ui_backend(Arc::new(Fake::default()));
    assert!(ctx.ui_backend().is_ok());
    assert!(ctx.ext.inheritable().get::<UiSlot>().is_none());
}

async fn dispatch(tool: &str, mode: &str, args: &str, approved: bool, expected_card: Option<&str>) {
    let dir = tempfile::tempdir().unwrap();
    let fake = Arc::new(Fake::default());
    let ctx = ToolCtx::new()
        .with_workspace(dir.path())
        .with_ui_backend(fake.clone());
    let provider = Arc::new(ScriptedProvider::new());
    provider.push_script(vec![
        StreamChunk::ToolCallDelta {
            slot: 0,
            id: Some("inspect".into()),
            name: Some(tool.into()),
            args_delta: args.into(),
        },
        StreamChunk::Done {
            prompt_tokens: None,
            completion_tokens: None,
            cached_tokens: None,
        },
    ]);
    provider.script_text("done");
    let mut engine = Engine::new(
        provider,
        Arc::new(base_registries().0),
        Arc::new(ctx),
        "test-model",
        0.0,
    );
    engine.set_permissions(PermissionGate::from_mode_str(mode).with_policy(
        "computer",
        Arc::new(agent_coding::computer_policy::ComputerPolicy),
    ));
    engine.set_agent_mode("build");
    let (ui_tx, mut rx) = agent_kernel::channels::UiSink::channel();
    let (_tx, steer_rx) = tokio::sync::mpsc::channel(4);
    let mut io = EngineIo {
        ui_tx,
        steer_rx,
        notice_rx: tokio::sync::mpsc::channel(4).1,
        cancel: Arc::new(AtomicBool::new(false)),
    };
    let slot = engine.decision_slot();
    let mut history = vec![ChatMessage::system("kernel")];
    let turn = engine.run_turn(&mut io, &mut history, "inspect".into());
    tokio::pin!(turn);
    let mut cards = 0;
    loop {
        tokio::select! {
            result = &mut turn => { result.unwrap(); break; }
            Some(event) = rx.recv() => {
                if let UiEvent::ApprovalRequested { request_id, tool_name, diff, .. } = event {
                    assert_eq!(tool_name, tool);
                    assert!(diff.contains(expected_card.expect("unexpected card")));
                    assert_eq!(fake.0.load(Ordering::SeqCst), 0);
                    cards += 1;
                    *slot.lock().unwrap() = Some((request_id, ToolVerdict { approved, action: None }));
                }
            }
        }
    }
    assert_eq!(cards, usize::from(expected_card.is_some()));
    assert_eq!(
        fake.0.load(Ordering::SeqCst),
        usize::from(approved && expected_card.is_some())
    );
}

#[tokio::test]
async fn application_input_requires_computer_permission() {
    let args = r#"{"app":"KWrite","snapshot_id":1,"element":7,"action":"left_click"}"#;
    dispatch("computer", "default", args, false, Some("KWrite")).await;
    dispatch("computer", "default", args, true, Some("KWrite")).await;
    dispatch("computer", "dontAsk", args, false, None).await;
}

#[tokio::test]
async fn approval_precedes_inspection() {
    let args = r#"{"app":"KWrite"}"#;
    dispatch("ui_snapshot", "default", args, false, Some("KWrite")).await;
    dispatch("ui_snapshot", "default", args, true, Some("KWrite")).await;
    dispatch(
        "ui_snapshot",
        "default",
        "{}",
        false,
        Some("List running applications"),
    )
    .await;
    dispatch("ui_snapshot", "dontAsk", args, false, None).await;
    dispatch("ui_snapshot", "dontAsk", "{}", false, None).await;
}
