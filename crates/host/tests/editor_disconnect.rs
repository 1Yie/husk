use husk_host::external::{editor_attached, EditorActor};
use husk_llm::{AppConfig, ProviderConfig, Role};
use husk_store::SessionStore;
use std::sync::{atomic::AtomicBool, Arc};
use tokio::sync::{oneshot, watch};

#[test]
fn desktop_takeover_waits_for_an_abandoned_editor_write() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("workspace");
    std::fs::create_dir(&root).unwrap();
    let paths = agent_paths::AppPaths::new(
        temp.path().join("config"),
        temp.path().join("data"),
        ".husk",
    );
    husk_host::office::init_store(paths.data_dir.clone());
    let store = SessionStore::open(&root).unwrap();
    let mut config = AppConfig::default();
    config.providers.insert(
        "local".into(),
        ProviderConfig {
            base_url: "http://127.0.0.1:1/v1".into(),
            api_key: "test".into(),
            ..Default::default()
        },
    );
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .max_blocking_threads(1)
        .build()
        .unwrap();
    runtime.block_on(async {
        let cancel = Arc::new(AtomicBool::new(false));
        let mut editor = EditorActor::open(
            &root,
            &paths,
            &config,
            ("local".into(), "test".into()),
            "test",
            cancel.clone(),
            vec![],
        )
        .await
        .unwrap();
        // Keep the first checkpoint queued while the connection drops its turn.
        let (release, blocked) = oneshot::channel();
        let blocker = tokio::task::spawn_blocking(move || blocked.blocking_recv());
        let gate = husk_host::admission::Admission::default();
        let (_tx, signal) = watch::channel(());
        {
            let turn = editor.run(
                "draft".into(),
                Arc::new(gate.enter().unwrap()),
                cancel,
                signal,
                |_| true,
            );
            tokio::pin!(turn);
            assert!(futures::poll!(turn).is_pending());
        }
        assert!(editor_attached(&root, 1));
        drop(editor);
        assert!(
            editor_attached(&root, 1),
            "desktop could attach before the queued write"
        );
        assert!(gate.drain());
        assert!(!gate.seal());
        release.send(()).unwrap();
        blocker.await.unwrap().unwrap();
        // The blocking writer and the asynchronous event relay must both exit.
        tokio::time::timeout(std::time::Duration::from_secs(3), async {
            while gate.status().1 != 0 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        assert!(gate.seal());
        assert!(!editor_attached(&root, 1));
        let history = store.load_history_checked(1).unwrap().unwrap();
        assert_eq!(history[0].role, Role::User);
        assert_eq!(history[0].content.as_deref(), Some("draft"));
    });
}

husk_store::isolate_test_storage!();
