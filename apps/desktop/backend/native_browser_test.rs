//! Opt-in desktop regression. Only serves a temporary loopback page, with no
//! application IPC handlers or access to a user's Husk state.

use {
    husk_device::browser,
    serde_json::{json, Value},
    std::sync::Arc,
    tauri::{Manager, Webview},
};

#[path = "ipc/browser/native.rs"]
#[allow(dead_code, unused_imports)]
mod native;

async fn eval(view: &Webview, code: &str) -> Value {
    let (tx, rx) = tokio::sync::oneshot::channel();
    let send = std::sync::Mutex::new(Some(tx));
    view.eval_with_callback(code.to_string(), move |s| {
        if let Some(tx) = send.lock().unwrap().take() {
            let _ = tx.send(s);
        }
    })
    .unwrap();
    serde_json::from_str(&rx.await.unwrap()).unwrap()
}
async fn exercise(app: tauri::AppHandle, url: String) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().canonicalize().unwrap();
    let root = path.to_str().unwrap();
    let (events, mut activity) = tokio::sync::mpsc::unbounded_channel();
    browser::init(
        browser::Config {
            enabled: true,
            ..Default::default()
        },
        Box::new(move |v| {
            let _ = events.send(v);
        }),
    );
    let main = app.get_webview("fixture").unwrap();
    let slot = browser::slot(&path, 1).unwrap();
    let create = || {
        let state = slot.user_tabs("new", "", url.clone()).unwrap();
        json!({"tab":state["active"],"url":url,"x":4,"y":4,"width":480,"height":275,"radius":6})
    };
    let show =
        |args: &Value| native::control(&main, slot.clone(), 1, "pageShow", args.clone()).unwrap();
    // Drive the actual parent registry. Only the model and the shell's layout
    // responses are scripted. There is no plugin manager.
    use agent_llm_core::types::StreamChunk;
    use husk_host::{
        command::UiCommand,
        session::{SessionActor, SessionConfig},
    };
    let provider = Arc::new(agent_testkit::ScriptedProvider::new());
    for (index, (name, args)) in [
        ("browser_tabs", json!({"action":"list"})),
        ("browser_open", json!({"url":url})),
        ("browser_find", json!({"target":{"role":"searchbox"}})),
        (
            "browser_wait",
            json!({"condition":"text","text":"frame ready","timeoutMs":5000}),
        ),
        ("browser_snapshot", json!({"mode":"interactive"})),
        ("browser_tabs", json!({"action":"list"})),
        ("browser_screenshot", json!({})),
    ]
    .into_iter()
    .enumerate()
    {
        provider.push_script(vec![
            StreamChunk::ToolCallDelta {
                slot: 0,
                id: Some(format!("{name}_{index}")),
                name: Some(name.into()),
                args_delta: args.to_string(),
            },
            StreamChunk::Done {
                prompt_tokens: Some(10),
                completion_tokens: Some(5),
                cached_tokens: None,
            },
        ]);
    }
    provider.script_text("done");
    let (mut actor, _channels) = SessionActor::spawn_with_id(
        SessionConfig {
            workspace_root: path.clone(),
            paths: agent_paths::AppPaths::for_tests("kernel"),
            provider: provider.clone(),
            provider_name: "test".into(),
            model: "test".into(),
            temperature: 0.0,
            permission_mode: "bypassPermissions".into(),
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
            queued_prompts: vec![],
            memory_enabled: false,
            memory_distill: false,
        },
        1,
    );

    let mut first = Value::Null;
    {
        let turn = actor.handle(UiCommand::Prompt {
            text: "Open the local fixture and capture it".into(),
        });
        tokio::pin!(turn);
        loop {
            tokio::select! {
                _=&mut turn=>break,
                Some(event)=activity.recv()=>match event["status"].as_str(){
                    Some("pageIntent")=>{native::control(&main,slot.clone(),1,"pageAccept",event).unwrap();}
                    Some("pages") if event["open"]==true=>{
                        first=json!({"tab":event["pages"]["active"],"url":url,"x":4,"y":4,"width":480,"height":275,"radius":6});
                        show(&first);
                    }
                    Some("pageRequest")=>panic!("unexpected browser authorization"),
                    _=>()
                }
            }
        }
    }
    let history: Vec<_> = actor
        .history()
        .iter()
        .filter(|row| row.role == agent_llm_core::types::Role::Tool)
        .filter_map(|row| row.content.as_deref())
        .collect();
    assert_eq!(history.first().copied(), Some("[]"), "{history:?}");
    assert!(
        history.iter().any(|text| text.contains("searchbox")),
        "{history:?}"
    );
    assert!(
        !history.iter().any(|text| text.contains("已切换")),
        "{history:?}"
    );
    assert!(
        history.iter().any(|text| text.contains("Matched")),
        "{history:?}"
    );
    assert!(
        history.iter().any(|text| text.contains("Shared tab")),
        "{history:?}"
    );
    assert!(
        path.join(".husk/attachments")
            .read_dir()
            .unwrap()
            .flatten()
            .any(|e| e.path().extension().is_some_and(|ext| ext == "png")),
        "{history:?}"
    );
    let loaded = || async {
        loop {
            let state = slot.tab_state().unwrap();
            if state["tabs"]
                .as_array()
                .unwrap()
                .iter()
                .all(|t| t["document"].as_u64().unwrap() > 0)
            {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
    };
    loaded().await;
    let view = app
        .webviews()
        .into_iter()
        .find(|(name, _)| name.ends_with(first["tab"].as_str().unwrap()))
        .unwrap()
        .1;
    let ua = eval(&view, "navigator.userAgent").await;
    assert_eq!(
        ua,
        eval(&view, "document.querySelector('meta[name=ua]').content").await
    );
    let ua = ua.as_str().unwrap();
    #[cfg(target_os = "macos")]
    assert!(
        ua.contains(" Version/") && ua.ends_with(" Safari/605.1.15"),
        "{ua}"
    );
    println!("Native tab HTTP and JS UA: {ua}");
    let read = "window.__huskPageStep(location.origin,1,{action:'read'})";
    let data = eval(&view, read).await;
    let snapshot: Value = serde_json::from_str(data["result"].as_str().unwrap()).unwrap();
    let input = &snapshot["elements"][0]["ref"];
    let preview =
        format!("window.__huskPageStep(location.origin,1,{{action:'highlight',target:{input}}})");
    assert_eq!(eval(&view, &preview).await["highlighted"], true);
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    assert_eq!(
        eval(
            &view,
            "(() => {const surface = document.documentElement.lastElementChild; return surface.getAttribute('aria-hidden') === 'true' && getComputedStyle(surface).pointerEvents === 'none' && surface.getBoundingClientRect().width === innerWidth})()"
        )
        .await,
        true
    );
    let fill = format!(
        "window.__huskPageStep(location.origin,1,{{action:'fill',target:{input},value:'first'}})"
    );
    assert_eq!(eval(&view, &fill).await["result"], "Updated");
    let enter = format!(
        "(() => {{const box = document.querySelector('input'); box.onkeydown = e => box.dataset.key = e.key; window.__huskPageStep(location.origin,1,{{action:'press',key:'Enter',target:{input}}}); return box.dataset.key}})()"
    );
    assert_eq!(eval(&view, &enter).await, "Enter");
    native::hide(&main, root, 1, &first).unwrap();
    let second = create();
    show(&second);
    loaded().await;
    native::hide(&main, root, 1, &second).unwrap();
    slot.user_tabs("select", first["tab"].as_str().unwrap(), String::new())
        .unwrap();
    show(&first);
    show(&first);
    assert_eq!(app.webviews().len(), 3);
    assert_eq!(
        eval(&view, "document.querySelector('input').value").await,
        "first"
    );
    // A managed turn issued by this session borrows the already mounted
    // tab without copying its cookies or sharing it with diagnostic windows.
    let current = husk_device::NativeTurn::for_browser_session(&path, 1).unwrap();
    let snapshot = current
        .execute("browser_snapshot", json!({"mode":"interactive"}))
        .await
        .unwrap();
    assert!(snapshot.text.contains("searchbox"), "{}", snapshot.text);
    assert_eq!(
        eval(&view, "document.querySelector('input').value").await,
        "first"
    );
    let capture = current
        .execute("browser_screenshot", json!({}))
        .await
        .unwrap();
    assert!(capture
        .image
        .as_deref()
        .unwrap()
        .starts_with(b"\x89PNG\r\n\x1a\n"));
    assert!(current.execute("computer", json!({})).await.is_err());
    assert!(husk_device::NativeTurn::for_browser_session(&path, -1).is_err());
    slot.cancel_task();
    assert!(current.stopped());
    assert!(current
        .execute("browser_snapshot", json!({}))
        .await
        .is_err());
    drop(current);
    assert!(Arc::ptr_eq(&slot, &browser::peek_slot(&path, 1).unwrap()));
    assert_eq!(
        eval(&view, "document.querySelector('input').value").await,
        "first"
    );
    let image = native::snapshot(&main, &slot, 1, &first).await.unwrap();
    assert!(image
        .as_str()
        .unwrap()
        .starts_with("data:image/png;base64,iVBOR"));
    assert!(slot
        .open_popup(first["tab"].as_str().unwrap(), url.clone())
        .is_err());
    show(&first);
    // WebKit can preconnect without sending headers on that socket. The
    // fixture must still serve the next navigation on a separate connection.
    let _idle =
        std::net::TcpStream::connect(url.strip_prefix("http://").unwrap().trim_end_matches('/'))
            .unwrap();
    // Verify both the destination and the buttons after history restoration.
    let next = format!("{url}history");
    for (action, flag, expected) in [
        ("pageNavigate", "canGoBack", &next),
        ("pageBack", "canGoForward", &url),
    ] {
        let mut args = first.clone();
        args["url"] = json!(next);
        native::control(&main, slot.clone(), 1, action, args).unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(4), async {
            loop {
                let state = slot.tab_state().unwrap();
                let current = state["tabs"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|t| t["key"] == first["tab"])
                    .unwrap();
                if current["loading"] == false
                    && current[flag] == true
                    && current["url"] == expected.as_str()
                {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(30)).await;
            }
        })
        .await
        .unwrap_or_else(|_| {
            panic!(
                "{action} expected {expected} with {flag}, got {:?}",
                slot.tab_state()
            )
        });
    }
    eval(
        &view,
        "(() => { const a = document.createElement('a'); a.href='/popup'; a.target='_blank'; document.body.append(a); a.click(); return true })()",
    )
    .await;
    tokio::time::timeout(std::time::Duration::from_secs(3), async {
        loop {
            let state = slot.tab_state().unwrap();
            if state["active"] != first["tab"] {
                let tabs = state["tabs"].as_array().unwrap();
                let opened = tabs.iter().find(|t| t["key"] == state["active"]).unwrap();
                assert!(opened["url"].as_str().unwrap().ends_with("/popup"));
                break;
            }
            activity.recv().await.unwrap();
        }
    })
    .await
    .expect("The active webview must route target=_blank to its browser session");
    native::close_pages(&app, root, 1);
    // Managed pages cannot alias the local session, even under the same root.
    let managed = husk_device::NativeTurn::new(&path, -1, true).unwrap();
    let isolated = browser::peek_slot(&path, -1).unwrap();
    assert!(!Arc::ptr_eq(&slot, &isolated));
    {
        let open = managed.execute("browser_open", json!({"url":url}));
        tokio::pin!(open);
        loop {
            tokio::select! {
                result=&mut open=>{result.unwrap();break;}
                Some(event)=activity.recv()=>{
                    if event["id"]!=-1{continue}
                    match event["status"].as_str(){
                        Some("pageIntent")=>{native::control(&main,isolated.clone(),-1,"pageAccept",event).unwrap();}
                        Some("pages") if event["open"]==true=>{
                            native::control(&main,isolated.clone(),-1,"pageShow",json!({"tab":event["pages"]["active"],"url":url,"x":4,"y":4,"width":480,"height":275,"radius":6})).unwrap();
                        }
                        _=>()
                    }
                }
            }
        }
    }
    let tree = managed
        .execute("browser_snapshot", json!({"mode":"interactive"}))
        .await
        .unwrap();
    assert!(tree.text.contains("searchbox"), "{}", tree.text);
    assert!(managed.execute("computer", json!({})).await.is_err());
    managed.stop();
    assert!(managed
        .execute("browser_snapshot", json!({}))
        .await
        .is_err());
    drop(managed);
    assert!(browser::peek_slot(&path, -1).is_none());
    native::close_pages(&app, root, -1);
    println!("Tauri native shared-tab and managed browser regression passed");
}

// Never make other requests wait on an idle speculative connection.
fn serve(listener: std::net::TcpListener, html: impl Fn(&str) -> String + Send + Sync + 'static) {
    use std::io::{BufRead, BufReader, Write};
    let html = Arc::new(html);
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let html = html.clone();
            std::thread::spawn(move || {
                stream
                    .set_read_timeout(Some(std::time::Duration::from_secs(5)))
                    .unwrap();
                let mut ua = String::new();
                for line in BufReader::new(&stream).lines().map_while(Result::ok) {
                    if line.is_empty() {
                        let _ = write!(stream,"HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nConnection: close\r\n\r\n{}", html(&ua));
                        return;
                    }
                    if let Some((name, value)) = line.split_once(':') {
                        if name.eq_ignore_ascii_case("user-agent") {
                            ua = value
                                .trim()
                                .replace('&', "&amp;")
                                .replace('"', "&quot;")
                                .replace('<', "&lt;");
                        }
                    }
                }
            });
        }
    });
}

fn main() {
    if std::env::var_os("HUSK_TEST_NATIVE_BROWSER").is_none() {
        return;
    }
    let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/", server.local_addr().unwrap());
    let frame = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let frame_url = format!("http://{}/", frame.local_addr().unwrap());
    serve(frame, |_| "child".into());
    serve(server, move |ua| {
        format!("<meta name=ua content=\"{ua}\"><title>Shared tab</title><input type='search' placeholder='query'><script>setTimeout(()=>{{let f=document.createElement('iframe');f.src='{frame_url}';f.onload=()=>document.body.append('frame ready');document.body.append(f)}},600)</script>")
    });
    let mut context = tauri::generate_context!();
    context.config_mut().app.windows.clear();
    // Exercise browser_open and subsequent navigation on the configured dev origin.
    context.config_mut().build.dev_url = Some(url.parse().unwrap());
    tauri::Builder::default()
        .setup(move |app| {
            tauri::WebviewWindowBuilder::new(
                app,
                "fixture",
                tauri::WebviewUrl::External(url.parse()?),
            )
            .title("Husk browser regression")
            .inner_size(490., 285.)
            .focused(false)
            .build()?;
            let handle = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                let run = tauri::async_runtime::spawn(exercise(handle.clone(), url));
                let result = tokio::time::timeout(std::time::Duration::from_secs(20), run).await;
                handle.exit(if matches!(result, Ok(Ok(()))) {
                    0
                } else {
                    eprintln!("native test failed {result:?}");
                    1
                });
            });
            Ok(())
        })
        .run(context)
        .unwrap()
}
