use super::*;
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
    use agent_llm::types::StreamChunk;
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
    let (mut actor, _channels) = SessionActor::spawn_with_id(
        SessionConfig {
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
        },
        11,
    );
    actor
        .handle(UiCommand::Prompt {
            text: "Open the test site".into(),
        })
        .await;
    let visible = provider.tool_names.lock().unwrap()[0]
        .iter()
        .any(|n| n == name);
    let observed = actor.history().iter().any(|row| {
        row.content
            .as_deref()
            .is_some_and(|s| s.contains("example.org") && s.contains("document"))
    });
    if mode == "build" {
        for (text, sidebar) in [
            ("用电脑控制打开 Chrome", false),
            ("/browser 搜索 Chrome", true),
            ("继续", true),
            ("/computer 打开浏览器", false),
            ("打开百度搜索", true),
        ] {
            provider.script_text("done");
            actor.handle(UiCommand::Prompt { text: text.into() }).await;
            let calls = provider.tool_names.lock().unwrap();
            let names = calls.last().unwrap();
            assert_eq!(names.iter().any(|n| n == "browser_act"), sidebar, "{text}");
            for desktop in ["computer", "screenshot", "ui_snapshot"] {
                assert_eq!(
                    names.iter().any(|n| n == desktop),
                    !sidebar,
                    "{text} {desktop}"
                );
            }
        }
    }
    (visible, observed)
}

#[tokio::test]
async fn shared_browser_lifecycle() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let root = root.as_path();
    let file = root.join("browser.json");
    std::fs::write(
        &file,
        r#"{"enabled":true,"autoOpen":true,"endpoint":"https://invalid.test","debug":true}"#,
    )
    .unwrap();
    init(
        file,
        Box::new(move |e| {
            if e["status"] == "pageIntent" {
                let slot = slot(
                    Path::new(e["root"].as_str().unwrap()),
                    e["id"].as_i64().unwrap(),
                )
                .unwrap();
                slot.accept_open(e["request"].as_u64().unwrap()).unwrap();
            }
            assert_ne!(e["status"], "pageRequest");
        }),
    );
    assert!(configure("get", Config::default()).await.unwrap()["config"]
        .get("endpoint")
        .is_none());
    let mut ctx = ToolCtx::new();
    let mut reg = ToolRegistry::new();
    install(&mut reg, &mut ctx, 1);
    for (name, _) in agent_browser::catalog(true) {
        assert_ne!(reg.spec(name).unwrap().class, ToolClass::Observation);
    }
    assert!(ctx.ext.inheritable().get::<Binding>().is_none());
    let s = slot(root, 1).unwrap();
    let begin = || begin_page_task(&ctx, root, 1).unwrap();
    let run = |name: &'static str, args: Value| {
        let (slot, id) = ctx
            .ext
            .get::<Binding>()
            .unwrap()
            .0
            .lock()
            .unwrap()
            .clone()
            .unwrap();
        tokio::spawn(async move { slot.dispatch(id, name, args).await })
    };
    let request = || run("browser_snapshot", json!({}));
    let list = |all: bool| run("browser_tabs", json!({"action":"list","all":all}));
    let status = |text: &str| serde_json::from_str::<Value>(text).unwrap()[0]["status"].clone();
    let first = begin();
    assert_eq!(list(false).await.unwrap().unwrap().content, "[]");
    assert!(s.tab_state().unwrap()["tabs"][0]["url"] == "");
    assert_eq!(list(false).await.unwrap().unwrap().content, "[]");
    assert_eq!(status(&list(true).await.unwrap().unwrap().content), "blank");
    let opening = run("browser_open", json!({"url":"https://example.org/"}));
    tokio::task::yield_now().await;
    let key = s.tab_state().unwrap()["active"]
        .as_str()
        .unwrap()
        .to_owned();
    let log = Arc::new(Mutex::new(Vec::new()));
    let show = || {
        s.mount(&key).unwrap();
        s.update_tab(&key, |tab| {
            tab.loading = false;
            tab.document += 1;
        });
        let seen = log.clone();
        s.show_page(
            key.clone(),
            "https://example.org".into(),
            Arc::new(move |v, reply| {
                let action = v["step"]["action"].as_str().unwrap();
                seen.lock().unwrap().push(action.to_owned());
                let _ = reply.send(Ok(match action {
                    "highlight" => {
                        assert!(v["step"].get("value").is_none());
                        json!({"highlighted":true})
                    }
                    "fill" => json!({"result":"Updated"}),
                    "click" if v["step"]["target"]["ref"] == "@r2" => json!({"wait":"user"}),
                    _ => json!({"result":"fresh"}),
                }));
            }),
        );
    };
    show();
    assert!(opening.await.unwrap().unwrap().content.contains("ready"));
    let ready = list(false).await.unwrap().unwrap();
    assert_eq!(status(&ready.content), "ready");
    assert!(log.lock().unwrap().is_empty());
    assert_eq!(request().await.unwrap().unwrap().content, "fresh");
    let task_id = || {
        ctx.ext
            .get::<Binding>()
            .unwrap()
            .0
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .1
    };
    let task = task_id();
    s.stop_task(task).unwrap();
    assert!(request().await.unwrap().is_err());
    drop(first);
    let second = begin();
    assert!(s.stop_task(task).is_err());
    assert!(request().await.unwrap().is_ok());
    s.page_navigating(&key);
    s.update_tab(&key, |t| {
        t.loading = true;
        t.url = "https://other.example/".into()
    });
    let loading = list(false).await.unwrap().unwrap();
    assert_eq!(status(&loading.content), "loading");
    let waiting = request();
    tokio::task::yield_now().await;
    assert!(!waiting.is_finished());
    s.update_tab(&key, |t| {
        t.loading = false;
        t.document += 1
    });
    s.show_page(
        key.clone(),
        "https://other.example".into(),
        Arc::new(|_, reply| {
            let _ = reply.send(Ok(json!({"result":"new document"})));
        }),
    );
    assert_eq!(waiting.await.unwrap().unwrap().content, "new document");
    drop(second);
    show();
    let paused = begin();
    s.cover_page(&key);
    assert_eq!(list(false).await.unwrap().unwrap().content, "[]");
    let covered = list(true).await.unwrap().unwrap();
    assert_eq!(status(&covered.content), "covered");
    let pending = request();
    tokio::time::sleep(Duration::from_millis(20)).await;
    assert!(!pending.is_finished());
    s.hide_page(&key);
    assert!(tokio::time::timeout(Duration::from_secs(1), pending)
        .await
        .unwrap()
        .unwrap()
        .is_err());
    assert!(request().await.unwrap().is_err());
    assert_eq!(list(false).await.unwrap().unwrap().content, "[]");
    let hidden = list(true).await.unwrap().unwrap();
    assert_eq!(status(&hidden.content), "hidden");
    show();
    let resumed = run(
        "browser_act",
        json!({"steps":[{"action":"click","target":{"ref":"@r1"}}]}),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(resumed.content.contains("page_covered"));
    assert_eq!(request().await.unwrap().unwrap().content, "fresh");
    s.hide_page(&key);
    drop(paused);
    show();
    let batch = begin();
    log.lock().unwrap().clear();
    let result = run(
        "browser_act",
        json!({"steps":[
            {"action":"fill","target":{"ref":"@r1"},"value":"a"},
            {"action":"click","target":{"ref":"@r2"}},
            {"action":"click","target":{"ref":"@r3"}}
        ]}),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(result.content.contains("fresh") && result.content.contains("discardedSteps"));
    assert_eq!(
        *log.lock().unwrap(),
        ["highlight", "fill", "highlight", "click", "read"]
    );
    let mut config = SERVICE.get().unwrap().settings.read().unwrap().clone();
    let legacy: Config = serde_json::from_value(json!({"disableHighlight":true})).unwrap();
    assert!(legacy.disable_cursor);
    config.disable_cursor = true;
    configure("save", config.clone()).await.unwrap();
    assert_eq!(log.lock().unwrap().last().unwrap(), "cursor_clear");
    log.lock().unwrap().clear();
    let click = run(
        "browser_act",
        json!({"steps":[{"action":"click","target":{"ref":"@r3"}}]}),
    );
    assert!(click.await.unwrap().is_ok());
    assert_eq!(*log.lock().unwrap(), ["click", "read"]);
    config.disable_cursor = false;
    configure("save", config).await.unwrap();
    log.lock().unwrap().clear();
    let click = run(
        "browser_act",
        json!({"steps":[{"action":"click","target":{"ref":"@r3"}}]}),
    );
    tokio::task::yield_now().await;
    assert_eq!(*log.lock().unwrap(), ["highlight"]);
    s.cancel_task();
    assert!(click.await.unwrap().is_err());
    assert!(list(true).await.unwrap().is_err());
    assert_eq!(*log.lock().unwrap(), ["highlight", "cursor_clear"]);
    drop(batch);
    let batch = begin();
    {
        let png = json!({"data":"iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII="});
        let responses = Mutex::new(
            [
                ("capture_check", json!({"wait":"private"})),
                ("capture_check", json!({"stamp":"before"})),
                ("capture", png.clone()),
                ("capture_check", json!({"stamp":"changed"})),
                ("capture_check", json!({"wait":"user"})),
                ("capture_check", json!({"stamp":"ready"})),
                ("capture", png),
                ("capture_check", json!({"stamp":"ready"})),
            ]
            .into_iter(),
        );
        s.show_page(
            key.clone(),
            "https://example.org".into(),
            Arc::new(move |args, reply| {
                let (action, value) = responses.lock().unwrap().next().unwrap();
                assert_eq!(args["step"]["action"], action);
                reply.send(Ok(value)).unwrap();
            }),
        );
        for reason in ["sensitive input", "Screenshot discarded"] {
            let error = run("browser_screenshot", json!({}))
                .await
                .unwrap()
                .err()
                .unwrap();
            assert!(error.contains(reason), "{error}");
            assert!(!root.join(".husk/attachments").exists());
        }
        let image = run("browser_screenshot", json!({})).await.unwrap().unwrap();
        assert_eq!(image.images.len(), 1);
        assert_eq!(
            root.join(".husk/attachments").read_dir().unwrap().count(),
            1
        );
        let act_responses = Mutex::new(
        [
            ("highlight", json!({"highlighted":false})),
            ("click", json!({"clickDispatched":true,"result":"Clicked"})),
            ("capture_check", json!({"stamp":"after"})),
            ("capture", json!({"data":"iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII="})),
            ("capture_check", json!({"stamp":"after"})),
        ]
        .into_iter(),
    );
        s.show_page(
            key.clone(),
            "https://example.org".into(),
            Arc::new(move |args, reply| {
                let (action, value) = act_responses.lock().unwrap().next().unwrap();
                assert_eq!(args["step"]["action"], action);
                reply.send(Ok(value)).unwrap();
            }),
        );
        let observed = run(
            "browser_act",
            json!({"steps":[{"action":"click","target":{"ref":"@r1"}}],"observe":"screenshot"}),
        )
        .await
        .unwrap()
        .unwrap();
        let observed_json: Value = serde_json::from_str(&observed.content).unwrap();
        assert_eq!(observed_json["steps"][0]["summary"], "click @r1");
        assert_eq!(observed_json["steps"][0]["status"], "ok");
        {
            assert_eq!(observed.images.len(), 1);
            assert!(observed_json["screenshot"]["path"].is_string());
        }
        let weak = Arc::downgrade(&s);
        let source = key.clone();
        s.show_page(
            key.clone(),
            "https://example.org".into(),
            Arc::new(move |args, reply| {
                let data = match args["step"]["action"].as_str().unwrap() {
                    "highlight" => json!({"highlighted":false}),
                    "click" => json!({"clickDispatched":true,"result":"Clicked"}),
                    "capture_check" => {
                        weak.upgrade().unwrap().page_navigating(&source);
                        json!({"stamp":"late"})
                    }
                    "cursor_clear" => json!({}),
                    op => panic!("unexpected step {op}"),
                };
                let _ = reply.send(Ok(data));
            }),
        );
        let late = run(
            "browser_act",
            json!({"steps":[{"action":"click","target":"@r1"}],"observe":"screenshot"}),
        )
        .await
        .unwrap()
        .unwrap();
        let receipt: Value = serde_json::from_str(&late.content).unwrap();
        assert_eq!(receipt["clickDispatched"], true);
        assert_eq!(receipt["completedSteps"], 1);
        assert_eq!(receipt["status"], "interrupted");
        assert!(receipt["screenshotError"].is_string());
        assert!(late.images.is_empty());
    }
    // Navigation after Enter attaches a new executor. Only a read may reach it.
    let weak = Arc::downgrade(&s);
    let source = key.clone();
    s.show_page(
        key.clone(),
        "https://example.org".into(),
        Arc::new(move |args, reply| {
            let result = match args["step"]["action"].as_str().unwrap() {
                "highlight" => json!({"highlighted":false}),
                "cursor_clear" => json!({}),
                "press" => {
                    let slot = weak.upgrade().unwrap();
                    slot.hide_page(&source);
                    slot.mount(&source).unwrap();
                    slot.show_page(
                        source.clone(),
                        "https://example.org".into(),
                        Arc::new(|args, reply| {
                            assert_eq!(args["step"]["action"], "read");
                            reply.send(Ok(json!({"result":"results page"}))).unwrap();
                        }),
                    );
                    json!({"actionDispatched":true,"result":"Enter dispatched"})
                }
                op => panic!("unexpected step {op}"),
            };
            reply.send(Ok(result)).unwrap();
        }),
    );
    let enter = run(
        "browser_act",
        json!({"steps":[
            {"action":"press","key":"Enter","target":{"ref":"@r1"}},
            {"action":"submit","target":{"ref":"@r1"}}
        ]}),
    )
    .await
    .unwrap()
    .unwrap();
    let receipt: Value = serde_json::from_str(&enter.content).unwrap();
    assert_eq!(receipt["snapshot"], "results page");
    assert_eq!(receipt["discardedSteps"], 1);
    let source = key.clone();
    let weak = Arc::downgrade(&s);
    let seen = log.clone();
    log.lock().unwrap().clear();
    s.show_page(
        key.clone(),
        "https://example.org".into(),
        Arc::new(move |args, reply| {
            let action = args["step"]["action"].as_str().unwrap();
            seen.lock().unwrap().push(action.to_owned());
            let result = match action {
                "highlight" => json!({"highlighted":true}),
                "cursor_clear" => json!({}),
                "click" => {
                    weak.upgrade().unwrap()
                        .open_popup(&source, "https://other.example/next".into())
                        .unwrap();
                    json!({"clickDispatched":true,"result":"Click dispatched. Verify before proceeding."})
                }
                _ => panic!("unexpected action after popup: {action}"),
            };
            reply.send(Ok(result)).unwrap();
        }),
    );
    let popup = run(
        "browser_act",
        json!({"steps":[
            {"action":"click","target":{"ref":"@r1"}},
            {"action":"click","target":{"ref":"@r2"}}
        ]}),
    )
    .await
    .unwrap();
    assert_eq!(*log.lock().unwrap(), ["highlight", "click", "cursor_clear"]);
    let receipt: Value = serde_json::from_str(&popup.unwrap().content).unwrap();
    assert_eq!(receipt["status"], "interrupted");
    assert_eq!(receipt["completedSteps"], 1);
    assert_eq!(receipt["discardedSteps"], 1);
    assert_eq!(receipt["reason"], "page_changed_after_click");
    assert!(receipt.get("snapshot").is_none());
    let wait = run("browser_wait", json!({"condition":"load","timeoutMs":1000}));
    tokio::task::yield_now().await;
    let popup_key = s.tab_state().unwrap()["active"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(s.open_popup(&key, "https://stale.example/".into()).is_err());
    assert!(s.open_popup(&popup_key, "file:///tmp".into()).is_err());
    s.mount(&popup_key).unwrap();
    s.update_tab(&popup_key, |tab| tab.loading = false);
    s.show_page(
        popup_key.clone(),
        "https://other.example".into(),
        Arc::new(|args, reply| {
            let result = match args["step"]["action"].as_str().unwrap() {
                "wait_for_load" => "Loaded",
                "read" => "popup snapshot",
                op => panic!("unexpected popup operation: {op}"),
            };
            reply.send(Ok(json!({"result":result}))).unwrap();
        }),
    );
    assert_eq!(wait.await.unwrap().unwrap().content, "Loaded");
    let stale = run(
        "browser_act",
        json!({"steps":[{"action":"click","target":{"ref":"@r2"}}]}),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(stale.content.contains("interrupted") && stale.content.contains("popup snapshot"));
    assert_eq!(request().await.unwrap().unwrap().content, "popup snapshot");
    s.page_navigating(&popup_key);
    let timeout = run("browser_wait", json!({"condition":"load","timeoutMs":100}))
        .await
        .unwrap()
        .err()
        .unwrap();
    assert!(timeout.contains("Timed out"), "{timeout}");
    let waiting = run("browser_wait", json!({"condition":"load","timeoutMs":1000}));
    tokio::task::yield_now().await;
    assert!(!waiting.is_finished());
    s.show_page(
        popup_key.clone(),
        "https://other.example".into(),
        Arc::new(|_, reply| {
            reply.send(Ok(json!({"result":"Loaded"}))).unwrap();
        }),
    );
    assert_eq!(waiting.await.unwrap().unwrap().content, "Loaded");
    s.page_navigating(&popup_key);
    let pending = run("browser_wait", json!({"condition":"load","timeoutMs":1000}));
    tokio::task::yield_now().await;
    s.stop_task(task_id()).unwrap();
    let stopped = pending.await.unwrap().err().unwrap();
    assert!(stopped.contains("stopped"), "{stopped}");
    drop(batch);
    let batch = begin();
    s.user_tabs("new", "", String::new()).unwrap();
    assert!(request().await.unwrap().is_err());
    assert!(s.mount(&key).is_err());
    drop(batch);

    let cancelled = begin();
    deactivate(root, 1);
    assert!(run("browser_open", json!({"url":"https://example.org"}))
        .await
        .unwrap()
        .is_err());
    drop(cancelled);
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
    let mut config = SERVICE.get().unwrap().settings.read().unwrap().clone();
    config.block_agent = true;
    configure("save", config).await.unwrap();
    assert!(begin_page_task(&ctx, root, 1).is_none());
    remove(root, None);
}

#[test]
fn attachment_scope() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    assert!(files::upload(&root, "../secret").is_err());
    let result = files::download(&root, "aGVsbG8=").unwrap();
    let info: Value = serde_json::from_str(&result.content).unwrap();
    let path = root.join(info["path"].as_str().unwrap());
    assert_eq!(
        files::upload(&root, path.file_name().unwrap().to_str().unwrap()).unwrap(),
        "aGVsbG8="
    );
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&path, path.with_file_name("alias")).unwrap();
        assert!(files::upload(&root, "alias").is_err());

        // A workspace accessed through a symlinked parent (such as macOS /tmp -> /private/tmp)
        // must still allow browser download & upload staging inside the real workspace.
        let link_dir = tempfile::tempdir().unwrap();
        let symlinked_root = link_dir.path().join("linked-ws");
        std::os::unix::fs::symlink(&root, &symlinked_root).unwrap();
        let dl = files::download(&symlinked_root, "d29ybGQ=").unwrap();
        let dl_info: Value = serde_json::from_str(&dl.content).unwrap();
        let dl_rel = dl_info["path"].as_str().unwrap();
        assert!(dl_rel.starts_with(".husk/attachments/"));
        let dl_name = Path::new(dl_rel).file_name().unwrap().to_str().unwrap();
        assert_eq!(files::upload(&symlinked_root, dl_name).unwrap(), "d29ybGQ=");
    }
}

#[test]
fn browser_mutation_and_upload_require_approval_in_auto_while_screenshot_is_normal() {
    use agent_kernel::permissions::{Decision, PermissionGate};

    let ctx = Arc::new(ToolCtx::new());
    let mut reg = ToolRegistry::new();
    register_specs(&mut reg);

    let auto = PermissionGate::from_mode_str("auto");
    let accept = PermissionGate::from_mode_str("acceptEdits");
    let default = PermissionGate::from_mode_str("default");
    let bypass = PermissionGate::from_mode_str("bypassPermissions");

    for name in [
        "browser_open",
        "browser_navigate",
        "browser_act",
        "browser_upload",
        "browser_download",
        "browser_tabs",
    ] {
        let spec = reg.spec(name).expect(name);
        let review = spec.review.as_ref().expect(name)(&json!({}), &ctx);
        assert_eq!(review.risk, CallRisk::RequiresApproval, "{name}");
        assert!(
            matches!(
                auto.decide(name, Some(spec.class), spec.readonly, review.risk, ""),
                Decision::Ask { .. }
            ),
            "{name} must ask in auto"
        );
        assert_eq!(
            bypass.decide(name, Some(spec.class), spec.readonly, review.risk, ""),
            Decision::Allow,
            "{name} allowed in bypass"
        );
    }

    let shot = reg.spec("browser_screenshot").unwrap();
    let shot_review = shot.review.as_ref().unwrap()(&json!({}), &ctx);
    assert_eq!(shot_review.risk, CallRisk::Normal);
    assert_eq!(
        auto.decide(
            "browser_screenshot",
            Some(shot.class),
            shot.readonly,
            shot_review.risk,
            ""
        ),
        Decision::Allow
    );
    assert_eq!(
        accept.decide(
            "browser_screenshot",
            Some(shot.class),
            shot.readonly,
            shot_review.risk,
            ""
        ),
        Decision::Allow
    );
    assert!(matches!(
        default.decide(
            "browser_screenshot",
            Some(shot.class),
            shot.readonly,
            shot_review.risk,
            ""
        ),
        Decision::Ask { .. }
    ));
}

#[tokio::test]
async fn desktop_turn_rejects_even_direct_browser_calls() {
    use agent_coding::control::{ControlScope, Target};
    let mut ctx = ToolCtx::new();
    crate::control::install(&mut ctx);
    ctx.ext
        .get::<ControlScope>()
        .unwrap()
        .begin(Target::Desktop);
    let ctx = Arc::new(ctx);
    let mut registry = ToolRegistry::new();
    register_specs(&mut registry);
    let spec = registry.spec("browser_open").unwrap();
    let args = json!({"url":"https://example.org/"});
    assert!(spec.review.as_ref().unwrap()(&args, &ctx)
        .deny
        .unwrap()
        .contains("desktop"));
    assert!((spec.exec)(args, ctx)
        .await
        .err()
        .unwrap()
        .to_string()
        .contains("desktop"));
}
