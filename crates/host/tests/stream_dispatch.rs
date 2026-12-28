use husk_host::command::UiCommand;
use husk_host::session::{SessionActor, SessionConfig};

#[tokio::test]
async fn only_completed_calls_dispatch_with_final_arguments() {
    use husk_llm::{ProviderConfig, ProviderFactory, ProviderKind};
    use serde_json::json;
    use std::io::{Read, Write};
    for case in ["differs", "whole", "incomplete", "failed"] {
        let dir = tempfile::tempdir().unwrap();
        for name in ["old", "new"] {
            std::fs::create_dir(dir.path().join(name)).unwrap();
            std::fs::write(dir.path().join(name).join(format!("marker_{name}")), "x").unwrap();
        }
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let cfg = ProviderConfig {
            kind: ProviderKind::OpenaiResponses,
            base_url: format!("http://{}/v1", listener.local_addr().unwrap()),
            api_key: "fixture".into(),
            ..Default::default()
        };
        let provider = ProviderFactory::build(&cfg).unwrap();
        let mut evs = vec![];
        let mut item = json!({"type":"function_call","id":"fc_1","call_id":"call_1","name":"list_dir","arguments":"","status":"in_progress"});
        evs.push(json!({"type":"response.output_item.added","sequence_number":1,"output_index":0,"item":item}));
        if case != "whole" {
            evs.push(json!({"type":"response.function_call_arguments.delta","sequence_number":2,"item_id":"fc_1","output_index":0,"delta":"{\"path\":\"old\"}"}));
        }
        item["status"] = "completed".into();
        item["arguments"] = "{\"path\":\"new\"}".into();
        if case != "incomplete" {
            evs.push(json!({"type":"response.output_item.done","sequence_number":3,"output_index":0,"item":item}));
        }
        let mut status = "completed";
        if case == "failed" {
            status = "failed";
        }
        if case == "incomplete" {
            status = "incomplete";
            item["status"] = "incomplete".into();
        }
        let mut response = json!({"id":"resp_1","object":"response","model":"test-model","created_at":1,"status":status,"output":[item],"tools":[]});
        if case == "incomplete" {
            response["incomplete_details"] = json!({"reason":"max_output_tokens"});
        }
        evs.push(json!({"type":if case=="incomplete"{"response.incomplete"}else{"response.completed"},"sequence_number":4,"response":response}));
        let body = evs
            .iter()
            .map(|e| format!("data: {e}\n\n"))
            .collect::<String>()
            + "data: [DONE]\n\n";
        let end="data: {\"type\":\"response.output_text.delta\",\"sequence_number\":1,\"item_id\":\"m\",\"output_index\":0,\"content_index\":0,\"delta\":\"done\"}\n\ndata: {\"type\":\"response.completed\",\"sequence_number\":2,\"response\":{\"id\":\"resp_2\",\"object\":\"response\",\"model\":\"test-model\",\"created_at\":1,\"status\":\"completed\",\"output\":[],\"tools\":[]}}\n\ndata: [DONE]\n\n";
        std::thread::spawn(move || {
            for body in [body, end.into()]
                .into_iter()
                .take(if status == "completed" { 2 } else { 1 })
            {
                let (mut socket, _) = listener.accept().unwrap();
                let mut data = Vec::new();
                let mut buf = [0u8; 8192];
                loop {
                    let n = socket.read(&mut buf).unwrap();
                    if n == 0 {
                        return;
                    }
                    data.extend_from_slice(&buf[..n]);
                    if let Some(i) = data.windows(4).position(|x| x == b"\r\n\r\n") {
                        let len = String::from_utf8_lossy(&data[..i])
                            .to_lowercase()
                            .lines()
                            .find_map(|s| {
                                s.strip_prefix("content-length: ")
                                    .and_then(|v| v.parse::<usize>().ok())
                            })
                            .unwrap_or(0);
                        if data.len() >= i + 4 + len {
                            break;
                        }
                    }
                }
                write!(socket,"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",body.len(),body).unwrap();
            }
        });
        let (mut actor, mut channels) = SessionActor::spawn(SessionConfig {
            workspace_root: dir.path().to_path_buf(),
            paths: agent_paths::AppPaths::for_tests("kernel"),
            provider: provider.clone(),
            model: "test-model".into(),
            temperature: 0.0,
            permission_mode: "auto".into(),
            agent_mode: "build".into(),
            track_dirty: false,
            thinking_level: None,
            thinking_level_map: None,
            context_window: None,
            compact_at: None,
            approval_timeout: None,
            question_timeout: None,
            model_input: Vec::new(),
            model_params: None,
            memory_enabled: false,
            memory_distill: false,
            queued_prompts: Vec::new(),
            plugins: None,
            provider_name: "test".into(),
        });
        actor.handle(UiCommand::Prompt { text: "go".into() }).await;

        let mut finished = vec![];
        let mut errors = vec![];
        while let Some(ev) = channels.event_rx.try_recv() {
            match ev {
                agent_ipc::UiEvent::ToolCallFinished { content, .. } => finished.push(content),
                agent_ipc::UiEvent::Error(e) => errors.push(e),
                _ => {}
            }
        }
        if status == "completed" {
            assert_eq!(finished.len(), 1, "{case} {errors:?}");
            assert!(finished[0].contains("marker_new"), "{case} {finished:?}");
        } else {
            assert!(finished.is_empty(), "{case} {finished:?}");
            assert!(!errors.is_empty());
        }
    }
}

husk_store::isolate_test_storage!();
