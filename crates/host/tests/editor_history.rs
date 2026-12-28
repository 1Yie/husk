use husk_host::{
    external::{editor_history_revision, editor_revision, EditorHistory},
    session_manager::SessionManager,
};
use husk_llm::ChatMessage;
use husk_store::SessionStore;

#[test]
fn desktop_can_read_acp_turns_and_concurrent_edits_are_preserved() {
    let temp = tempfile::tempdir().unwrap();
    husk_host::office::init_store(temp.path().join("private"));
    let root = temp.path().join("project");
    std::fs::create_dir(&root).unwrap();
    let desktop = SessionStore::open(&root).unwrap();
    let active = desktop.next_id().unwrap();
    desktop.set_last_active(active).unwrap();
    let mut acp = EditorHistory::open(&root, ("local".into(), "model".into())).unwrap();
    assert!(desktop.list().is_empty());
    let mut rows = vec![
        ChatMessage::system("editor only"),
        ChatMessage::user("hello"),
        ChatMessage::assistant("answer"),
    ];
    let before = editor_revision(&root);
    acp.save(&rows, "build", Some("high".into())).unwrap();
    assert_ne!(editor_revision(&root), before);
    let id = desktop.list()[0].id;
    assert_ne!(id, active);
    assert_eq!(desktop.last_active(), Some(active));
    let (page, _, turns, _, revision) =
        SessionManager::display_snapshot(&desktop, id, None, 30).unwrap();
    assert_eq!(turns, 1);
    assert_eq!(page.len(), 2);
    assert_eq!(page[1]["content"], "answer");
    assert_eq!(
        revision,
        format!("{:016x}", editor_history_revision(&desktop, id).unwrap())
    );
    desktop.rename(id, "custom").unwrap();
    rows.extend([ChatMessage::user("next"), ChatMessage::assistant("another")]);
    acp.save(&rows, "plan", None).unwrap();
    assert_eq!(desktop.list().len(), 1);
    assert_eq!(desktop.meta(id).unwrap().title, "custom");
    let mut takeover = desktop.load_history(id).unwrap();
    takeover.push(ChatMessage::user("from desktop"));
    desktop.snapshot(id, &takeover).unwrap();
    assert!(editor_history_revision(&desktop, id).is_none());
    assert!(acp.check().is_err());
    assert!(acp.save(&rows, "build", None).is_err());
    assert_eq!(desktop.load_history(id).unwrap().len(), 5);
    desktop.remove(id).unwrap();
    assert!(acp.save(&rows, "build", None).is_err());
    assert!(desktop.list().is_empty());
}

husk_store::isolate_test_storage!();
