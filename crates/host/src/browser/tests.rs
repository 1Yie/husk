use super::*;
use serde_json::json;
use std::{path::Path, time::Duration};
// Only the language model is scripted. Exercise mode selection, argument
// validation, permission decisions, the live router and the real page result.
pub(super) async fn actor_navigation(
    path: &Path,
    url: &str,
    mode: &str,
    permission: &str,
) -> (bool, bool) {
    use crate::{
        command::UiCommand,
        session::{SessionActor, SessionConfig},
    };
    use husk_llm::types::StreamChunk;
    let provider = Arc::new(agent_testkit::ScriptedProvider::new());
    let name = "browser_navigate";
    provider.push_script(vec![
        StreamChunk::ToolCallDelta {
            slot: 0,
            id: Some("navigate".into()),
            name: Some(name.into()),
            args_delta: json!({"action":"goto","url":url}).to_string(),
        },
        StreamChunk::Done {
            prompt_tokens: Some(10),
            completion_tokens: Some(5),
            cached_tokens: None,
        },
    ]);
    provider.script_text("done");
    let cfg = SessionConfig {
        workspace_root: path.into(),
        paths: agent_paths::AppPaths::for_tests("kernel"),
        provider: provider.clone(),
        provider_name: "test".into(),
        model: "test".into(),
        temperature: 0.0,
        permission_mode: permission.into(),
        agent_mode: mode.into(),
        track_dirty: false,
        thinking_level: None,
        thinking_level_map: None,
        context_window: None,
        compact_at: None,
        approval_timeout: None,
        question_timeout: None,
        model_input: vec![],
        model_params: None,
        plugins: None,
        queued_prompts: vec![],
        memory_enabled: false,
        memory_distill: false,
    };
    // Both modes share the same mounted browser tab and session. Resume its
    // committed history when exercising the second mode.
    let saved = husk_store::SessionStore::open(path)
        .unwrap()
        .load_history_checked(11)
        .unwrap();
    let (mut actor, _channels) = match saved {
        Some(history) => SessionActor::resume(cfg, 11, history),
        None => SessionActor::spawn_with_id(cfg, 11),
    };
    let prior = actor.history().len();
    actor
        .handle(UiCommand::Prompt {
            text: "Open the test site".into(),
        })
        .await;
    let visible = provider.tool_names.lock().unwrap()[0]
        .iter()
        .any(|n| n == name);
    let observed = actor.history()[prior..].iter().any(|row| {
        row.content
            .as_deref()
            .is_some_and(|s| s.contains("example.org") && s.contains("document"))
    });
    if mode == "build" {
        // This embedded browser fixture has no desktop window or stop
        // control. Only a direct desktop command provides its own intent.
        for (text, sidebar, desktop) in [
            ("ordinary coding question", true, false),
            ("用电脑控制打开 Chrome", true, false),
            ("/browser 搜索 Chrome", true, false),
            ("继续", true, false),
            ("/computer 打开浏览器", false, true),
            ("continue", true, false),
            ("打开百度搜索", true, false),
        ] {
            provider.script_text("done");
            actor.handle(UiCommand::Prompt { text: text.into() }).await;
            let calls = provider.tool_names.lock().unwrap();
            let names = calls.last().unwrap();
            assert_eq!(names.iter().any(|n| n == "browser_act"), sidebar, "{text}");
            for tool in ["computer", "screenshot", "ui_snapshot"] {
                assert_eq!(names.iter().any(|n| n == tool), desktop, "{text} {tool}");
            }
        }
    }
    (visible, observed)
}

#[tokio::test]
async fn navigation_obeys_actor_mode_and_tool_visibility() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let root = root.as_path();
    init(
        Config {
            enabled: true,
            ..Default::default()
        },
        Box::new(|_| {}),
    );
    let native = slot(root, 11).unwrap();
    native
        .user_tabs("open", "", "https://example.org/".into())
        .unwrap();
    let tab = native.tab_state().unwrap()["active"]
        .as_str()
        .unwrap()
        .to_owned();
    native.mount(&tab).unwrap();
    native.update_tab(&tab, |t| {
        t.loading = false;
        t.document = 1
    });
    let weak = Arc::downgrade(&native);
    native.show_page(
        tab.clone(),
        "https://example.org".into(),
        Arc::new(move |args, reply| {
            if args["step"]["action"] == "goto" {
                let s = weak.upgrade().unwrap();
                s.update_tab(&tab, |t| {
                    t.url = args["step"]["url"].as_str().unwrap().into();
                    t.document += 1;
                });
                s.show_page(
                    tab.clone(),
                    "https://example.org".into(),
                    Arc::new(|_, _| {}),
                );
            }
            let _ = reply.send(Ok(json!({"result":"ready"})));
        }),
    );
    for (mode, expected) in [("build", (true, true)), ("plan", (false, false))] {
        let outcome = tokio::time::timeout(
            Duration::from_secs(12),
            actor_navigation(
                root,
                "https://example.org/api/health",
                mode,
                "bypassPermissions",
            ),
        )
        .await
        .unwrap();
        assert_eq!(outcome, expected, "{mode}");
    }
    remove(root, None);
}
