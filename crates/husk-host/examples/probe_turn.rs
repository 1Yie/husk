use std::time::Duration;

fn main() -> std::io::Result<()> {
    let root = std::path::PathBuf::from("/home/ichiyo/Workspace/agent-rs");
    let paths = agent_paths::AppPaths::new(
        std::env::temp_dir().join("probe/config"),
        std::env::temp_dir().join("probe/data"),
        ".husk",
    );
    let (mut mgr, mut rx) =
        husk_host::session_manager::SessionManager::spawn_at(Some(root), paths)?;
    eprintln!(
        "booted, active={} provider={} model={}",
        mgr.active_id, mgr.provider_name, mgr.model_name
    );
    mgr.open_session(112)?;
    let target = husk_host::command::SessionTarget {
        root: mgr.workspace_root.to_string_lossy().into_owned(),
        id: mgr.active_id,
    };
    let state = std::sync::Arc::new(std::sync::Mutex::new(mgr));
    let events = state.clone();
    std::thread::spawn(move || {
        while let Some(message) = rx.blocking_recv() {
            if !message.apply(&events) {
                continue;
            }
            let (id, ev) = (message.id, message.event);
            let s = format!("{ev:?}");
            eprintln!("EV[{id}] {}", &s[..s.len().min(200)]);
        }
    });
    let submit = |cmd| husk_host::session_manager::SessionManager::submit(&state, &target, cmd);
    // Match the live session: cline + deepseek-v4.1-flash + max thinking + auto.
    submit(husk_host::command::UiCommand::SetModel {
        provider: "cline(chat compat)".into(),
        model: "deepseek/deepseek-v4.1-flash".into(),
    })
    .unwrap();
    submit(husk_host::command::UiCommand::SetThinkingLevel {
        level: "max".into(),
    })
    .unwrap();
    submit(husk_host::command::UiCommand::SetPermissionMode {
        mode: "auto".into(),
    })
    .unwrap();
    std::thread::sleep(Duration::from_secs(1));
    submit(husk_host::command::UiCommand::Prompt {
        text: "/slugify Java 实践".into(),
    })
    .unwrap();
    eprintln!("prompt sent, watching 120s...");
    for i in 0..24 {
        std::thread::sleep(Duration::from_secs(5));
        let running = state.lock().unwrap().active().is_some_and(|h| h.running);
        eprintln!("t+{}s running={running}", (i + 1) * 5);
        if !running && i > 1 {
            eprintln!("turn done");
            break;
        }
    }
    Ok(())
}
