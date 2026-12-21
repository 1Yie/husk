//! Opt-in macOS HUD regression. Uses only the wait action and DOM events in
//! the test's own window. No desktop capture, input injection or model traffic.
#[cfg(not(target_os = "macos"))]
fn main() {}

#[cfg(target_os = "macos")]
#[path = "ipc/overlay.rs"]
#[allow(dead_code, unused_imports)]
mod overlay;

#[cfg(target_os = "macos")]
async fn exercise(app: tauri::AppHandle) {
    use agent_llm::types::StreamChunk;
    use husk_host::{
        command::UiCommand,
        session::{SessionActor, SessionConfig},
    };
    use std::{
        sync::{atomic::Ordering, Arc},
        time::Duration,
    };
    use tauri::Manager;
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path();
    let provider = Arc::new(agent_testkit::ScriptedProvider::new());
    provider.push_script(vec![
        StreamChunk::ToolCallDelta {
            slot: 0,
            id: Some("wait".into()),
            name: Some("computer".into()),
            args_delta: r#"{"action":"wait","duration_ms":10000}"#.into(),
        },
        StreamChunk::Done {
            prompt_tokens: None,
            completion_tokens: None,
            cached_tokens: None,
        },
    ]);
    provider.script_text("done");
    let (mut actor, _channels) = SessionActor::spawn(SessionConfig {
        workspace_root: path.into(),
        paths: agent_paths::AppPaths::new(path.join("cfg"), path.join("data"), ".husk"),
        provider,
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
    });
    let cancel = actor.cancel_writer();
    let run = tokio::spawn(async move {
        actor
            .handle(UiCommand::Prompt {
                text: "wait".into(),
            })
            .await;
    });
    loop {
        assert!(
            !run.is_finished(),
            "desktop action ended before the HUD became ready"
        );
        if let Some(hud) = app.get_webview_window("computer-hud") {
            let (tx, rx) = tokio::sync::oneshot::channel();
            let tx = std::sync::Mutex::new(Some(tx));
            hud.eval_with_callback(
                "document.getElementById('action')?.textContent || ''".to_string(),
                move |s| {
                    if let Some(tx) = tx.lock().unwrap().take() {
                        let _ = tx.send(s);
                    }
                },
            )
            .unwrap();
            // WKWebView can discard an evaluation while its first page loads.
            if rx.await.is_ok_and(|text| text.contains("正在等待")) {
                assert!(!hud.is_focused().unwrap());
                assert!(app.get_webview_window("computer-glow").is_none());
                hud.eval("document.getElementById('stop').click()").unwrap();
                break;
            }
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    tokio::time::timeout(Duration::from_secs(3), run)
        .await
        .unwrap()
        .unwrap();
    assert!(cancel.load(Ordering::Acquire));
    tokio::time::timeout(Duration::from_secs(2), async {
        while app.get_webview_window("computer-hud").is_some() {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .unwrap();
    println!("Native desktop HUD showed the wait, preserved focus and stopped the owning turn");
}

#[cfg(target_os = "macos")]
fn main() {
    if std::env::var_os("HUSK_TEST_NATIVE_DESKTOP").is_none() {
        return;
    }
    use std::io::{Read, Write};
    let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/", server.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in server.incoming().flatten() {
            let mut stream = stream;
            let _ = stream.read(&mut [0; 4096]);
            let html = include_str!("../frontend/public/overlay-hud.html");
            let _ = write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", html.len(),html);
        }
    });
    let mut context = tauri::generate_context!();
    context.config_mut().app.windows.clear();
    context.config_mut().build.dev_url = Some(url.parse().unwrap());
    tauri::Builder::default()
        .invoke_handler(tauri::generate_handler![
            overlay::computer_hud_ready,
            overlay::stop_computer_control
        ])
        .setup(move |app| {
            // Keep the event loop alive after Stop destroys the HUD.
            tauri::WindowBuilder::new(app, "fixture")
                .visible(false)
                .build()?;
            let handle = app.handle().clone();
            overlay::install(&handle);
            tauri::async_runtime::spawn(async move {
                let run = tauri::async_runtime::spawn(exercise(handle.clone()));
                let result = tokio::time::timeout(std::time::Duration::from_secs(15), run).await;
                handle.exit(if matches!(result, Ok(Ok(()))) {
                    0
                } else {
                    eprintln!("native desktop test failed {result:?}");
                    1
                });
            });
            Ok(())
        })
        .run(context)
        .unwrap();
}
