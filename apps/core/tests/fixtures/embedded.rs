//! Copy into the pre-migration husk-host/examples tree. This is a thin
//! stdin adapter for the existing embedded manager, not part of either app.
use agent_paths::AppPaths;
use husk_host::{
    command::{SessionTarget, UiCommand},
    session_manager::SessionManager,
};
use serde_json::{json, Value};
use std::{
    io::{self, BufRead},
    sync::{Arc, Mutex},
};

fn main() -> anyhow::Result<()> {
    let home = std::env::current_dir()?.canonicalize()?;
    anyhow::ensure!(
        home.join("synthetic-only").is_file()
            && home == std::path::Path::new(&std::env::var("HOME")?).canonicalize()?
    );
    let root = home.join("workspace");
    let paths = AppPaths::new(home.join("config"), home.join("data"), ".husk");
    let (mut manager, mut events) = SessionManager::spawn_at(Some(root.clone()), paths)?;
    let id = manager.active_id;
    let target = SessionTarget {
        root: root.to_str().unwrap().into(),
        id,
    };
    let store = manager.active_store().unwrap();
    anyhow::ensure!(store.is_durable() && manager.model_info().active_model == "m");
    let state = Arc::new(Mutex::new(manager));
    let relay = state.clone();
    std::thread::spawn(move || {
        while let Some(event) = events.blocking_recv() {
            if event.apply(&relay) {
                let _ = event.next_cursor();
            }
        }
    });
    println!("{}", json!({"id":id}));
    for text in io::stdin().lock().lines() {
        let call: Value = serde_json::from_str(&text?)?;
        let submit = |cmd| SessionManager::submit(&state, &target, cmd).map_err(anyhow::Error::msg);
        let result = match call["op"].as_str().unwrap() {
            "seed" => {
                let mut meta = store.meta(id).unwrap();
                meta.title = "Synthetic benchmark".into();
                store.commit_turn(
                    &[
                        agent_llm::ChatMessage::user("fixture"),
                        agent_llm::ChatMessage::assistant("reply"),
                    ],
                    meta,
                )?;
                store.set_last_active(id)?;
                json!(id)
            }
            "list" => json!(store
                .list()
                .iter()
                .map(|m| json!({"id":m.id}))
                .collect::<Vec<_>>()),
            "inspect" => {
                let (history, total, turns, _, _) = SessionManager::display_snapshot(
                    &store,
                    call["id"].as_i64().unwrap(),
                    None,
                    50,
                )?;
                json!({"history":history,"total":total,"turns":turns})
            }
            "prompt" => {
                submit(UiCommand::Prompt {
                    text: call["text"].as_str().unwrap().into(),
                })?;
                json!(true)
            }
            "status" => {
                let manager = state.lock().unwrap();
                let handle = manager.active().unwrap();
                json!({"approval": handle.pending_interactions().1,"running":handle.running})
            }
            "decide" => {
                submit(UiCommand::ToolDecision {
                    request_id: call["request_id"].as_u64().unwrap(),
                    approved: false,
                    action: None,
                })?;
                json!(true)
            }
            "cancel" => {
                submit(UiCommand::Cancel)?;
                json!(true)
            }
            _ => anyhow::bail!("unknown request"),
        };
        println!("{}", json!({"result":result}));
    }
    Ok(())
}
