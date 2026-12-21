//! Verify actual provider requests and the separate persistent transcript.
use std::sync::Arc;

use agent_llm::types::StreamChunk;
use agent_testkit::ScriptedProvider;
use husk_host::command::UiCommand;
use husk_host::session::{SessionActor, SessionConfig};

/// Every test in this binary shares one `memory.db` (one per process), so each
/// writes facts and keys under a token no other test uses.
fn store_for(workspace: &std::path::Path) -> agent_context::memory::MemoryStore {
    let dir = std::env::temp_dir().join(format!("husk-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    agent_context::memory::MemoryStore::open(&dir.join("memory.db"), workspace).unwrap()
}

fn session(workspace: &std::path::Path, stub: Arc<ScriptedProvider>) -> SessionActor {
    let (actor, _ch) = SessionActor::spawn(SessionConfig {
        workspace_root: workspace.to_path_buf(),
        paths: agent_paths::AppPaths::for_tests("kernel"),
        provider: stub,
        model: "m".into(),
        temperature: 0.0,
        permission_mode: "bypass".into(),
        agent_mode: "build".into(),
        track_dirty: false,
        thinking_level: None,
        thinking_level_map: None,
        context_window: None,
        compact_at: None,
        approval_timeout: None,
        question_timeout: None,
        model_input: Vec::new(),
        model_params: None,
        memory_enabled: true,
        memory_distill: false,
        queued_prompts: Vec::new(),
        plugins: None,
        provider_name: "t".into(),
    });
    actor
}

fn remember_call(key: &str, value: &str) -> Vec<StreamChunk> {
    vec![
        StreamChunk::ToolCallDelta {
            slot: 0,
            id: Some("c1".into()),
            name: Some("remember".into()),
            args_delta: serde_json::json!({ "key": key, "value": value }).to_string(),
        },
        StreamChunk::Done {
            prompt_tokens: Some(5),
            completion_tokens: Some(5),
            cached_tokens: None,
        },
    ]
}

async fn prompt(actor: &mut SessionActor, text: &str) {
    actor.handle(UiCommand::Prompt { text: text.into() }).await;
}

#[tokio::test]
async fn requests_resolve_memory_fresh_and_the_transcript_contains_no_recall_bytes() {
    let dir = tempfile::tempdir().unwrap();
    let store = store_for(dir.path());
    let id = store
        .upsert_fact("zzpingu alpha beta convention", 0.6)
        .unwrap();
    let stub = Arc::new(ScriptedProvider::new());
    for _ in 0..3 {
        stub.script_text("ok");
    }
    let mut actor = session(dir.path(), stub.clone());
    prompt(&mut actor, "zzpingu alpha").await;
    prompt(&mut actor, "zzpingu alpha").await;
    assert!(store.remove_fact(id).unwrap());
    prompt(&mut actor, "zzpingu alpha").await;
    let messages = stub.seen_messages.lock().unwrap();
    assert_eq!(messages.len(), 3);
    for m in &messages[..2] {
        assert_eq!(
            m.join(" ").matches("zzpingu alpha beta convention").count(),
            1
        );
    }
    assert!(!messages[2].join(" ").contains("beta convention"));
    assert!(actor.history().iter().all(|m| !m
        .content
        .as_deref()
        .unwrap_or_default()
        .contains("beta convention")));
}

#[tokio::test]
async fn model_preference_needs_confirmation_and_revocation_applies_mid_session() {
    let dir = tempfile::tempdir().unwrap();
    let stub =
        Arc::new(ScriptedProvider::new().with_script(remember_call("nxmsg_key", "nxmsg value")));
    for _ in 0..4 {
        stub.script_text("ok");
    }
    let mut actor = session(dir.path(), stub.clone());
    prompt(&mut actor, "remember this").await;
    let store = store_for(dir.path());
    let proposal = store.review_rows().unwrap().pop().unwrap();
    assert!(store.persona("nxmsg_key").unwrap().is_none());
    assert!(!stub.seen_messages.lock().unwrap()[1]
        .join(" ")
        .contains("nxmsg value"));
    store
        .review(
            proposal.id,
            proposal.tx,
            agent_context::memory::Decision::Confirm,
            None,
        )
        .unwrap();
    assert_eq!(
        store.confirmed_persona().unwrap().len(),
        1,
        "{:?}",
        store.explain(proposal.id)
    );
    prompt(&mut actor, "现在呢").await;
    assert!(stub.seen_messages.lock().unwrap()[2]
        .join(" ")
        .contains("nxmsg value"));
    store.remove_persona("nxmsg_key").unwrap();
    prompt(&mut actor, "再查").await;
    assert!(!stub.seen_messages.lock().unwrap()[3]
        .join(" ")
        .contains("nxmsg value"));
}

#[tokio::test]
async fn search_is_a_reference_and_rechecked_before_replay() {
    let dir = tempfile::tempdir().unwrap();
    let store = store_for(dir.path());
    let id = store.upsert_fact("lilac deployment canary_418", 0.7);
    let id = id.unwrap();
    let mut script = remember_call("k", "v");
    if let StreamChunk::ToolCallDelta {
        name, args_delta, ..
    } = &mut script[0]
    {
        *name = Some("memory_search".into());
        *args_delta = serde_json::json!({"query":"lilac deployment"}).to_string();
    }
    let stub = Arc::new(ScriptedProvider::new().with_script(script));
    stub.script_text("ok");
    stub.script_text("ok");
    let mut actor = session(dir.path(), stub.clone());
    prompt(&mut actor, "check earlier decisions").await;
    assert!(stub.seen_messages.lock().unwrap()[1]
        .join(" ")
        .contains("canary_418"));
    assert!(actor.history().iter().all(|m| !m
        .content
        .as_deref()
        .unwrap_or_default()
        .contains("canary_418")));
    store.remove_fact(id).unwrap();
    prompt(&mut actor, "again").await;
    assert!(!stub.seen_messages.lock().unwrap()[2]
        .join(" ")
        .contains("canary_418"));
}

#[tokio::test]
async fn verbatim_user_preference_reaches_next_request_without_review() {
    let dir = tempfile::tempdir().unwrap();
    let stub =
        Arc::new(ScriptedProvider::new().with_script(remember_call("language", "用中文回答")));
    stub.script_text("ok");
    stub.script_text("ok");
    let mut actor = session(dir.path(), stub.clone());
    prompt(&mut actor, "请记住：用中文回答").await;
    let store = store_for(dir.path());
    assert_eq!(
        store.persona("language").unwrap().as_deref(),
        Some("用中文回答")
    );
    prompt(&mut actor, "下一题").await;
    assert!(stub.seen_messages.lock().unwrap()[2]
        .iter()
        .any(|s| s.contains("Confirmed preferences") && s.contains("用中文回答")));
}

#[tokio::test]
async fn wiki_sources_are_rechecked_between_samples_and_never_copied_to_history() {
    use agent_context::memory::{PageDraft, PageKind};
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("routes.txt");
    std::fs::write(&source, "v1").unwrap();
    let store = store_for(root.path());
    let page = store
        .save_page(PageDraft {
            id: 0,
            version: 0,
            title: "路由约定".into(),
            kind: PageKind::Wiki,
            markdown: "原始规则 zroute-v1".into(),
            sources: vec!["routes.txt".into()],
            review_days: 90,
        })
        .unwrap();
    let stub = Arc::new(ScriptedProvider::new());
    for _ in 0..4 {
        stub.script_text("ok");
    }
    let mut actor = session(root.path(), stub.clone());
    prompt(&mut actor, "解释路由约定").await;
    std::fs::write(&source, "v2").unwrap();
    prompt(&mut actor, "解释路由约定").await;
    let mut draft = page.draft;
    draft.markdown = "更新规则 zroute-v2".into();
    store.save_page(draft).unwrap();
    prompt(&mut actor, "解释路由约定").await;
    actor
        .handle(UiCommand::SetMemory {
            enabled: false,
            distill: false,
        })
        .await;
    prompt(&mut actor, "解释路由约定").await;
    let requests = stub.seen_messages.lock().unwrap();
    assert!(requests[0].join(" ").contains("zroute-v1"));
    assert!(!requests[1].join(" ").contains("zroute-"));
    assert!(requests[2].join(" ").contains("zroute-v2"));
    assert!(!requests[2].join(" ").contains("zroute-v1"));
    assert!(!requests[3].join(" ").contains("zroute-"));
    assert!(actor.history().iter().all(|m| !m
        .content
        .as_deref()
        .unwrap_or_default()
        .contains("zroute-")));
}

#[tokio::test]
async fn foreground_decision_and_direct_note_build_a_wiki_without_distillation() {
    let dir = tempfile::tempdir().unwrap();
    let mut script = remember_call("release", "部署前先跑冒烟测试");
    if let StreamChunk::ToolCallDelta { args_delta, .. } = &mut script[0] {
        *args_delta =
            serde_json::json!({"kind":"decision","key":"release","value":"部署前先跑冒烟测试"})
                .to_string();
    }
    let stub = Arc::new(ScriptedProvider::new().with_script(script));
    stub.script_text("ok");
    stub.script_text("ok");
    let mut actor = session(dir.path(), stub.clone());
    prompt(&mut actor, "记住：部署前先跑冒烟测试").await;
    prompt(&mut actor, "记住：部署后监控错误率").await;
    let store = store_for(dir.path());
    let pages = tokio::time::timeout(std::time::Duration::from_secs(10), async {
        loop {
            let pages = store.memory_pages().unwrap();
            if pages.len() >= 3 {
                break pages;
            }
            tokio::time::sleep(std::time::Duration::from_millis(30)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(pages.len(), 3);
    assert!(pages.iter().any(|p| p.generated.contains("**决策**")));
    assert!(pages
        .iter()
        .any(|p| p.generated.matches("[[").count() == 2 && p.generated.contains("监控错误率")));
    assert_eq!(stub.seen_messages.lock().unwrap().len(), 3);
}
