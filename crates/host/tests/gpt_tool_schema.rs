//! Exercise the GPT adapters with the actual host registry. A successful
//! local JSON Schema validation alone doesn't mean a function can be declared.
use agent_llm::{ChatMessage, ProviderConfig, ProviderFactory, ProviderKind};
use futures::StreamExt;
use husk_host::session::base_registries;
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;

async fn capture(kind: ProviderKind, tools: Value) -> Value {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let cfg = ProviderConfig {
        kind,
        api_key: "fixture".into(),
        base_url: format!("http://{}/v1", listener.local_addr().unwrap()),
        ..Default::default()
    };
    let provider =
        ProviderFactory::build_with_conversation(&cfg, None, Some("schema-test")).unwrap();
    let send = async {
        let mut stream = provider
            .chat_stream(
                "gpt-5",
                &[ChatMessage::user("hello")],
                Some(tools),
                0.4,
                None,
                &Default::default(),
            )
            .await
            .unwrap();
        while stream.next().await.is_some() {}
    };
    let receive = async {
        // Refuse the Codex WebSocket upgrade so its HTTP fallback goes
        // through the same request-body assertions as the other adapters.
        if kind == ProviderKind::OpenaiCodexResponses {
            let mut upgrade = BufReader::new(listener.accept().await.unwrap().0);
            let mut line = String::new();
            upgrade.read_line(&mut line).await.unwrap();
            assert!(line.starts_with("GET "));
            while line != "\r\n" {
                line.clear();
                assert!(upgrade.read_line(&mut line).await.unwrap() > 0);
            }
            upgrade.get_mut().write_all(b"HTTP/1.1 426 Upgrade Required\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await.unwrap();
        }
        let mut reader = BufReader::new(listener.accept().await.unwrap().0);
        let mut length = None;
        loop {
            let mut line = String::new();
            assert!(reader.read_line(&mut line).await.unwrap() > 0);
            if line == "\r\n" {
                break;
            }
            if let Some((key, value)) = line.split_once(':') {
                if key.eq_ignore_ascii_case("content-length") {
                    length = Some(value.trim().parse::<usize>().unwrap());
                }
            }
        }
        let mut body = vec![0; length.unwrap()];
        reader.read_exact(&mut body).await.unwrap();
        serde_json::from_slice(&body).unwrap()
    };
    tokio::select! {
        body = receive => body,
        _ = send => panic!("request ended before capture"),
        _ = tokio::time::sleep(std::time::Duration::from_secs(5)) => panic!("no local request"),
    }
}

#[tokio::test]
async fn gpt_functions_advertise_object_parameters() {
    let mut tools = base_registries().0.request_schema();
    tools
        .as_array_mut()
        .unwrap()
        .push(agent_kernel::code_mode::script_schema());
    for kind in [
        ProviderKind::OpenaiResponses,
        ProviderKind::OpenaiCompat,
        ProviderKind::OpenaiCodexResponses,
    ] {
        let body = capture(kind, tools.clone()).await;
        let functions: Vec<_> = body["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|tool| tool.get("function").unwrap_or(tool))
            .collect();
        let invalid: Vec<_> = functions
            .iter()
            .filter(|f| f["parameters"]["type"] != "object")
            .map(|f| &f["name"])
            .collect();
        assert!(
            invalid.is_empty(),
            "{kind:?} has non-object function parameters: {invalid:?}"
        );
        let batch = functions
            .iter()
            .find(|f| f["name"] == "batch_execute")
            .unwrap();
        let params = &batch["parameters"];
        assert_eq!(params["required"], json!(["calls"]));
        assert!(params.get("anyOf").is_none());
        let calls = &params["properties"]["calls"];
        assert_eq!(calls["type"], "array");
        assert_eq!(calls["items"]["properties"]["tool"]["type"], "string");
        assert_eq!(calls["items"]["properties"]["args"]["type"], "object");
        assert_eq!(
            calls["items"]["properties"]["args"]["additionalProperties"],
            true
        );
        assert!(functions.iter().any(|f| f["name"] == "codemode"));
    }
}
