//! Reading rules that survive a model switch — the parts of `session.rs` that
//! are pure enough to pin without an actor.

use super::*;

#[tokio::test]
async fn a_failed_queue_pop_neither_executes_nor_loses_the_prompt() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("sessions");
    let store = Arc::new(husk_store::SessionStore::open_at(dir.path(), &db).unwrap());
    let id = store.next_id().unwrap();
    let provider = Arc::new(agent_testkit::ScriptedProvider::new());
    provider.script_text("must not run");
    let (mut actor, mut channels) = SessionActor::spawn_with_id(
        SessionConfig {
            workspace_root: dir.path().into(),
            paths: agent_paths::AppPaths::for_tests("kernel"),
            provider,
            provider_name: "test".into(),
            model: "test".into(),
            temperature: 0.0,
            permission_mode: "default".into(),
            agent_mode: "build".into(),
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
            queued_prompts: vec!["parked".into()],
            memory_enabled: false,
            memory_distill: false,
        },
        id,
    );
    actor.store = Some(store.clone());
    store.update_queue(id, vec!["parked".into()]).unwrap();
    let lock = db
        .join(store.dir_name().unwrap())
        .join(format!("{id}.lock"));
    std::fs::rename(&lock, lock.with_extension("saved")).unwrap();
    std::fs::create_dir(&lock).unwrap();
    actor
        .handle(UiCommand::Internal(crate::command::Internal::DrainQueue))
        .await;
    assert_eq!(*actor.queued.lock().unwrap(), ["parked"]);
    assert_eq!(store.meta(id).unwrap().queued_prompts, ["parked"]);
    let mut reported = false;
    while let Some(event) = channels.event_rx.try_recv() {
        assert!(!matches!(
            event,
            UiEvent::QueuedPrompts { .. } | UiEvent::UserPrompt(_)
        ));
        reported |=
            matches!(event, UiEvent::SystemMessage(msg) if msg.contains("保存待执行任务失败"));
    }
    assert!(reported);
}

/// The `<!-- linked -->` region: the model has to know a linked file is
/// reachable before it tries, and a session with no grants spends nothing on
/// the concept.
#[test]
fn the_linked_block_names_each_grant_and_its_access() {
    let block = linked_roots_block(&[
        agent_capabilities::LinkedRoot {
            path: std::path::PathBuf::from("/w/kernel"),
            access: agent_capabilities::RootAccess::ReadWrite,
        },
        agent_capabilities::LinkedRoot {
            path: std::path::PathBuf::from("/w/docs"),
            access: agent_capabilities::RootAccess::Read,
        },
    ]);
    assert!(block.contains("/w/kernel\"  (read-write)"), "{block}");
    assert!(block.contains("/w/docs\"  (read-only)"), "{block}");
    assert!(block.contains("absolute path"), "{block}");

    assert!(linked_roots_block(&[]).is_empty(), "no grants, no block");
}

/// The re-rendered tail starts at whichever marker comes first, so a prompt
/// carrying both sections never keeps a copy of either.
#[test]
fn the_tail_starts_at_the_first_marker() {
    let both = "head\n\n## User instructions — project (/a)\n\nx\n\n## Rules\n\nr";
    assert_eq!(prompt_tail_start(both), Some("head".len()));
    // Rules without any AGENTS.md have no instructions marker — the rules
    // marker still anchors the truncation.
    assert_eq!(
        prompt_tail_start("head\n\n## Rules\n\nr"),
        Some("head".len())
    );
    assert_eq!(prompt_tail_start("head"), None);
}

/// A resume re-renders the whole tail: a rule edited since the session was
/// persisted must reach the reopened conversation, and a deleted one must not
/// survive as a stale constraint.
#[test]
fn a_resume_re_renders_the_rules_tail() {
    fn resume(prompt: &str, root: &std::path::Path, paths: &agent_paths::AppPaths) -> String {
        resume_prompt(prompt, String::new(), root, paths)
    }

    let dir = tempfile::tempdir().unwrap();
    let paths = agent_paths::AppPaths::new(dir.path().join("husk"), dir.path(), ".husk");
    let rules_dir = crate::rules::workspace_rules_dir(dir.path(), &paths);
    std::fs::create_dir_all(&rules_dir).unwrap();
    std::fs::write(
        rules_dir.join("style.md"),
        "---\ndescription: d\n---\nALWAYS X\n",
    )
    .unwrap();

    let mut first = String::from("head");
    append_prompt_tail(&mut first, dir.path(), &paths);
    assert!(first.contains("ALWAYS X"), "{first}");
    assert!(
        !first.contains("## User instructions"),
        "no AGENTS.md here: {first}"
    );

    // The rule is edited while the prompt on disk still has the old body.
    std::fs::write(
        rules_dir.join("style.md"),
        "---\ndescription: d\n---\nALWAYS Y\n",
    )
    .unwrap();
    let resumed = resume(&first, dir.path(), &paths);
    assert!(resumed.contains("ALWAYS Y"), "{resumed}");
    assert!(!resumed.contains("ALWAYS X"), "{resumed}");
    assert_eq!(resumed.matches("## Rules").count(), 1, "{resumed}");

    // With an AGENTS.md section too, the earlier marker wins: one copy each.
    std::fs::write(dir.path().join("AGENTS.md"), "PROJECT RULES\n").unwrap();
    let both = resume(&resumed, dir.path(), &paths);
    assert_eq!(both.matches("## User instructions").count(), 1, "{both}");
    assert_eq!(both.matches("## Rules").count(), 1, "{both}");
    assert!(both.contains("PROJECT RULES"), "{both}");

    // Deleted rule files drop the section on the next resume, and the
    // instructions section survives it.
    std::fs::remove_dir_all(&rules_dir).unwrap();
    let gone = resume(&both, dir.path(), &paths);
    assert!(!gone.contains("## Rules"), "{gone}");
    assert!(gone.contains("PROJECT RULES"), "{gone}");
}

#[test]
fn batch_bash_uses_argument_review_only_for_one_shot_queries() {
    use serde_json::json;
    for command in [
        "git log -8 --oneline",
        "git log --oneline -42",
        "git diff --name-status",
        "git branch --show-current",
        "git status --short && git branch --show-current",
        "git status && pwd",
    ] {
        assert!(
            batch_query(
                "bash",
                &json!({"command": command, "persistent": false, "timeout_secs": 5})
            ),
            "{command}"
        );
    }
    for args in [
        json!({"command":"git log -8 --oneline", "persistent":true}),
        json!({"command":"pwd", "unknown":true}),
        json!({"command":"git log -8 --output=report"}),
        json!({"command":"cd src && git status"}),
        json!({"command":"git status; pwd"}),
        json!({"command":"git status && git branch new"}),
        json!({"command":"git log -8 --oneline > report"}),
        json!({"command":"git branch new"}),
    ] {
        assert!(!batch_query("bash", &args), "{args}");
    }
    assert!(!batch_query("other", &json!({"command":"pwd"})));
}
