use super::*;
use husk_host::session_manager::{ProjectOverview, SidebarProjectSource};
use husk_llm::ChatMessage;
use husk_store::{SessionMeta, SessionStore};
use std::fs;

fn job() -> Job {
    Job {
        latest: Arc::new(AtomicU64::new(2)),
        ticket: 2,
    }
}
fn request(scope: Scope, q: &str) -> Request {
    Request {
        ticket: 2,
        scope,
        query: q.to_lowercase(),
        root: String::new(),
        cycle: 1,
        offset: 0,
    }
}
fn find(db: &Index, scope: Scope, q: &str) -> Value {
    rank::search(db, &request(scope, q), &job()).unwrap()
}

#[test]
fn incremental_files_survive_reopening_and_prune_deleted_paths() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("repo");
    fs::create_dir(&root).unwrap();
    let path = workspace_db(tmp.path(), &root);
    let mut db = Index::open(path.clone()).unwrap();
    fs::write(root.join("GlobalSearch.tsx"), "测试\n中文 [Hi].\n[hi].").unwrap();
    fs::write(root.join("binary"), b"\0[hi].").unwrap();
    fs::write(root.join(".hidden"), "[hi].").unwrap();
    fs::write(root.join(".gitignore"), "skip").unwrap();
    fs::write(root.join("skip"), "[hi].").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(root.join("GlobalSearch.tsx"), root.join("link")).unwrap();
    db.inventory(&root, &job()).unwrap();
    db.index_files(&root, &job()).unwrap();
    let rows = find(&db, Scope::Text, "[HI].");
    assert_eq!(rows["hits"].as_array().unwrap().len(), 2);
    assert_eq!(rows["hits"][0]["line"], 3);
    assert_eq!(find(&db, Scope::Text, "中文")["hits"][0]["line"], 2);
    assert_eq!(
        find(&db, Scope::Files, "gsrc")["files"][0],
        "GlobalSearch.tsx"
    );
    drop(db);
    let mut db = Index::open(path).unwrap();
    db.inventory(&root, &job()).unwrap();
    db.index_files(&root, &job()).unwrap();
    assert_eq!(db.conn.total_changes(), 0);
    fs::write(
        root.join("GlobalSearch.tsx"),
        "跨项目搜索 测试\n".repeat(110),
    )
    .unwrap();
    db.inventory(&root, &job()).unwrap();
    db.index_files(&root, &job()).unwrap();
    assert_eq!(
        find(&db, Scope::Text, "[hi].")["hits"],
        serde_json::json!([])
    );
    let mut req = request(Scope::Text, "测试 跨项目");
    let first = rank::search(&db, &req, &job()).unwrap();
    assert_eq!(first["more"], true);
    req.offset = 60;
    let second = rank::search(&db, &req, &job()).unwrap();
    assert_eq!(second["hits"][0]["line"], 61);
    assert_eq!(second["more"], false);
    fs::remove_file(root.join("GlobalSearch.tsx")).unwrap();
    db.inventory(&root, &job()).unwrap();
    db.index_files(&root, &job()).unwrap();
    assert_eq!(
        find(&db, Scope::Text, "跨项目")["hits"],
        serde_json::json!([])
    );
}

fn source(root: &str, store: Arc<SessionStore>) -> SidebarProjectSource {
    SidebarProjectSource {
        project: ProjectOverview {
            root: root.into(),
            name: root.into(),
            last_opened: 0,
            current: false,
            office: false,
            sessions: vec![],
        },
        store: Some(store),
        live: Default::default(),
        active_id: 1,
    }
}
#[test]
fn visible_transcript_revision_not_last_preview_controls_search() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let mut db = Index::open(root.join("chat.sqlite")).unwrap();
    let store = Arc::new(SessionStore::open_at(root, &root.join("conversations")).unwrap());
    let meta = SessionMeta {
        id: 1,
        title: "Global Search".into(),
        preview: "recent answer".into(),
        ..Default::default()
    };
    store
        .commit_turn(
            &[
                ChatMessage::system("private system"),
                ChatMessage::user_hidden("private recall"),
                ChatMessage::user("The user invoked the `/demo:brief` plugin command. Follow these instructions:\n```\nprivate template\n```\n\n会议纪要"),
                ChatMessage::user("早期的聊天内容"),
                ChatMessage::assistant("old answer"),
                ChatMessage::user("later"),
            ],
            meta.clone(),
        )
        .unwrap();
    let refresh = |db: &mut Index| {
        db.chats(vec![source("/one", store.clone())], &job())
            .unwrap()
    };
    refresh(&mut db);
    assert_eq!(
        find(&db, Scope::Chats, "私人 private")["sessions"],
        serde_json::json!([])
    );
    assert_eq!(
        find(&db, Scope::Chats, "private")["sessions"],
        serde_json::json!([])
    );
    assert_eq!(
        find(&db, Scope::Chats, "聊天内容")["sessions"][0]["excerpt"],
        "早期的聊天内容"
    );
    assert_eq!(
        find(&db, Scope::Chats, "会议纪要")["sessions"][0]["excerpt"],
        "会议纪要"
    );
    assert_eq!(
        find(&db, Scope::Chats, "OLD ANSWER")["sessions"][0]["id"],
        1
    );
    assert_eq!(
        find(&db, Scope::Chats, "gsrc")["sessions"][0]["root"],
        "/one"
    );
    store
        .commit_turn(&[ChatMessage::user("replaced")], meta)
        .unwrap();
    refresh(&mut db);
    assert_eq!(
        find(&db, Scope::Chats, "聊天内容")["sessions"],
        serde_json::json!([])
    );
    assert_eq!(find(&db, Scope::Chats, "replaced")["sessions"][0]["id"], 1);
    store.remove(1).unwrap();
    refresh(&mut db);
    assert_eq!(
        find(&db, Scope::Chats, "replaced")["sessions"],
        serde_json::json!([])
    );
}
#[test]
fn cancellation_cannot_reactivate_or_prune_another_request() {
    let j = job();
    j.latest.fetch_max(4, Ordering::AcqRel);
    j.latest.fetch_max(3, Ordering::AcqRel);
    assert!(j.cancelled());
    assert!(!Job {
        latest: j.latest.clone(),
        ticket: 4
    }
    .cancelled());
    let tmp = tempfile::tempdir().unwrap();
    let mut db = Index::open(tmp.path().join("cache")).unwrap();
    assert!(db.inventory(tmp.path(), &j).is_err());
}

#[test]
fn duplicate_ids_are_project_scoped_and_archives_are_removed() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let mut db = Index::open(root.join("chats.sqlite")).unwrap();
    let stores = ["one", "two"].map(|name| {
        let store = Arc::new(SessionStore::open_at(root, &root.join(name)).unwrap());
        store
            .commit_turn(
                &[ChatMessage::user(format!("同一关键词 {name}"))],
                SessionMeta {
                    id: 1,
                    title: "Same".into(),
                    ..Default::default()
                },
            )
            .unwrap();
        store
    });
    let refresh = |db: &mut Index| {
        db.chats(
            vec![
                source("/one", stores[0].clone()),
                source("/two", stores[1].clone()),
            ],
            &job(),
        )
        .unwrap()
    };
    refresh(&mut db);
    let hits = find(&db, Scope::Chats, "同一关键词");
    assert_eq!(hits["sessions"].as_array().unwrap().len(), 2);
    assert_eq!(hits["sessions"][0]["root"], "/one");
    assert_eq!(hits["sessions"][1]["excerpt"], "同一关键词 two");
    stores[0].set_archived(1, true).unwrap();
    refresh(&mut db);
    assert_eq!(
        find(&db, Scope::Chats, "同一关键词")["sessions"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        db.conn
            .query_row("SELECT count(*) FROM docs", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        1
    );
}

#[test]
fn interruption_during_sqlite_write_recovers_without_stale_paths() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("repo");
    fs::create_dir(&root).unwrap();
    let mut db = Index::open(tmp.path().join("files.sqlite")).unwrap();
    fs::write(root.join("GlobalSearch.tsx"), "fn \"搜索\"").unwrap();
    fs::write(root.join("gsrc"), "123456".repeat(10000)).unwrap();
    db.inventory(&root, &job()).unwrap();
    assert_eq!(find(&db, Scope::Files, "gsrc")["files"][0], "gsrc");
    let active = job();
    let signal = active.latest.clone();
    db.conn.progress_handler(
        40,
        Some(move || {
            signal.store(3, Ordering::Release);
            true
        }),
    );
    assert!(db.index_files(&root, &active).is_err());
    assert!(active.cancelled());
    db.conn.progress_handler(0, None::<fn() -> bool>);
    db.index_files(&root, &job()).unwrap();
    assert_eq!(
        find(&db, Scope::Text, "\"搜索\"")["hits"][0]["path"],
        "GlobalSearch.tsx"
    );
    fs::rename(root.join("GlobalSearch.tsx"), root.join("New.tsx")).unwrap();
    db.inventory(&root, &job()).unwrap();
    db.index_files(&root, &job()).unwrap();
    let hits = find(&db, Scope::Text, "\"搜索\"");
    assert_eq!(hits["hits"].as_array().unwrap().len(), 1);
    assert_eq!(hits["hits"][0]["path"], "New.tsx");
}
