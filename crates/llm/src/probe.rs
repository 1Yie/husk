//! Lightweight real-wire connectivity probe for a draft or saved provider.
//!
//! Runs through [`RigProvider`] with a dedicated short-timeout HTTP client so
//! every `ProviderKind` (Chat Completions, Responses, Codex WebSocket,
//! Anthropic, Gemini) exercises its actual transport, auth, and model routing
//! without relying on vendor-specific `/models` endpoints.

use std::time::{Duration, Instant};

use futures::StreamExt;
use serde::Serialize;

use crate::config::{AppConfig, FastTier, ProviderConfig, SecretResolution};
use crate::factory::{client_user_agent, ProviderFactory};
use crate::provider::{LlmProvider, ModelParams};
use crate::rig_bridge::RigProvider;
use crate::types::{ChatMessage, StreamChunk};

/// Default wall-clock cap for a single connectivity check.
pub const DEFAULT_PROBE_TIMEOUT: Duration = Duration::from_secs(15);

/// Result of probing a `(ProviderConfig, model_id)` pair.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ProbeResult {
    pub ok: bool,
    pub latency_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

fn probe_http_client(timeout: Duration) -> anyhow::Result<reqwest::Client> {
    let connect = timeout.min(Duration::from_secs(8));
    reqwest::Client::builder()
        .user_agent(client_user_agent())
        .timeout(timeout)
        .connect_timeout(connect)
        .build()
        .map_err(anyhow::Error::from)
}

/// Remove resolved secret material (raw and percent-encoded) from diagnostic
/// text so gateway error echoes or URL query strings never surface an API key.
pub fn redact_secret(text: &str, secret: &str) -> String {
    if secret.is_empty() {
        return text.to_string();
    }
    let mut out = text.replace(secret, "<REDACTED>");
    let encoded = percent_encode_secret(secret);
    if encoded != secret {
        out = out.replace(&encoded, "<REDACTED>");
    }
    out
}

fn percent_encode_secret(secret: &str) -> String {
    let mut out = String::with_capacity(secret.len());
    for byte in secret.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// Send a minimal single-turn completion probe and stop as soon as the model
/// produces a valid delta or finishes cleanly.
pub async fn probe_provider(
    cfg: &ProviderConfig,
    model_id: &str,
    timeout: Duration,
) -> ProbeResult {
    let started = Instant::now();
    let elapsed = || started.elapsed().as_millis().min(u64::MAX as u128) as u64;

    let model = model_id.trim();
    if cfg.base_url.trim().is_empty() {
        return ProbeResult {
            ok: false,
            latency_ms: elapsed(),
            error: Some("Base URL 不能为空".into()),
        };
    }
    if model.is_empty() {
        return ProbeResult {
            ok: false,
            latency_ms: elapsed(),
            error: Some("请填写要测试的模型 ID".into()),
        };
    }

    let key = match AppConfig::resolve_secret(cfg) {
        SecretResolution::Resolved(s) | SecretResolution::Plaintext(s) => s,
        SecretResolution::Unavailable(why) => {
            return ProbeResult {
                ok: false,
                latency_ms: elapsed(),
                error: Some(why),
            };
        }
        SecretResolution::Empty => String::new(),
    };

    let provider = match probe_http_client(timeout)
        .and_then(|client| RigProvider::new(cfg, key.clone(), client, None, None))
    {
        Ok(p) => p.with_fast_mode(FastTier::Off),
        Err(err) => {
            return ProbeResult {
                ok: false,
                latency_ms: elapsed(),
                error: Some(redact_secret(&err.to_string(), &key)),
            };
        }
    };

    let mut params: ModelParams = ProviderFactory::model_params(cfg, model);
    // Keep output tiny while clearing OpenAI Responses' 16-token minimum.
    params.max_tokens = Some(params.max_tokens.map_or(32, |cap| cap.clamp(16, 64)));
    let messages = [ChatMessage::user("Reply with OK")];

    let attempt = tokio::time::timeout(timeout, async {
        let mut stream = provider
            .chat_stream(model, &messages, None, 0.0, None, &params)
            .await
            .map_err(|err| err.to_string())?;
        while let Some(item) = stream.next().await {
            match item {
                Ok(
                    StreamChunk::ContentDelta(_)
                    | StreamChunk::ReasoningDelta(_)
                    | StreamChunk::Done { .. },
                ) => return Ok(()),
                Ok(StreamChunk::Error(message)) => return Err(message),
                Ok(StreamChunk::Interrupted { reason, .. }) => {
                    return Err(if reason.is_empty() {
                        "响应在完成前被中断".into()
                    } else {
                        reason
                    });
                }
                Ok(_) => continue,
                Err(err) => return Err(err.to_string()),
            }
        }
        Err("上游未返回有效响应内容".into())
    })
    .await;

    match attempt {
        Ok(Ok(())) => ProbeResult {
            ok: true,
            latency_ms: elapsed(),
            error: None,
        },
        Ok(Err(err)) => ProbeResult {
            ok: false,
            latency_ms: elapsed(),
            error: Some(redact_secret(&err, &key)),
        },
        Err(_) => ProbeResult {
            ok: false,
            latency_ms: elapsed(),
            error: Some(format!("连接超时（{} 秒内未收到响应）", timeout.as_secs())),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::ProviderKind;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    async fn read_http_request(socket: &mut tokio::net::TcpStream) {
        let mut bytes = Vec::new();
        let mut buf = [0; 4096];
        loop {
            let n = socket.read(&mut buf).await.unwrap();
            if n == 0 {
                break;
            }
            bytes.extend_from_slice(&buf[..n]);
            if let Some(split) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
                let head = String::from_utf8_lossy(&bytes[..split]);
                let length: usize = head
                    .lines()
                    .find_map(|l| {
                        let (k, v) = l.split_once(':')?;
                        k.eq_ignore_ascii_case("content-length")
                            .then(|| v.trim().parse().ok())
                            .flatten()
                    })
                    .unwrap_or(0);
                if bytes.len() >= split + 4 + length {
                    break;
                }
            }
        }
    }

    #[tokio::test]
    async fn probe_succeeds_on_valid_sse_reply() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            read_http_request(&mut socket).await;
            let body = concat!(
                "data: {\"id\":\"c\",\"object\":\"chat.completion.chunk\",\"created\":1,",
                "\"model\":\"gpt-test\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"OK\"},",
                "\"finish_reason\":null}]}\n\n",
                "data: [DONE]\n\n"
            );
            let reply = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            socket.write_all(reply.as_bytes()).await.unwrap();
        });

        let cfg = ProviderConfig {
            kind: ProviderKind::OpenaiCompat,
            base_url: format!("http://{addr}/v1"),
            api_key: "sk-probe-ok".into(),
            ..Default::default()
        };
        let res = probe_provider(&cfg, "gpt-test", Duration::from_secs(5)).await;
        server.await.unwrap();
        assert!(res.ok, "expected ok, got: {res:?}");
        assert!(res.error.is_none());
    }

    #[tokio::test]
    async fn probe_redacts_secret_from_upstream_error() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let secret = "sk-super-secret+key/123";
        let secret_copy = secret.to_string();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            read_http_request(&mut socket).await;
            let body = format!("{{\"error\":{{\"message\":\"invalid api key {secret_copy}\"}}}}");
            let reply = format!(
                "HTTP/1.1 401 Unauthorized\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            socket.write_all(reply.as_bytes()).await.unwrap();
        });

        let cfg = ProviderConfig {
            kind: ProviderKind::OpenaiCompat,
            base_url: format!("http://{addr}/v1"),
            api_key: secret.into(),
            ..Default::default()
        };
        let res = probe_provider(&cfg, "gpt-test", Duration::from_secs(5)).await;
        server.await.unwrap();
        assert!(!res.ok);
        let msg = res.error.unwrap_or_default();
        assert!(!msg.contains(secret), "secret leaked in error: {msg}");
        assert!(
            msg.contains("<REDACTED>"),
            "expected redaction marker: {msg}"
        );
    }

    #[tokio::test]
    async fn probe_reports_missing_env_var_without_network() {
        let cfg = ProviderConfig {
            kind: ProviderKind::OpenaiCompat,
            base_url: "http://127.0.0.1:1/v1".into(),
            api_key: "env:HUSK_TEST_DEFINITELY_UNSET_KEY_987654".into(),
            ..Default::default()
        };
        let res = probe_provider(&cfg, "gpt-test", Duration::from_secs(2)).await;
        assert!(!res.ok);
        assert!(res.error.is_some());
    }

    #[tokio::test]
    async fn probe_respects_timeout() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (_socket, _) = listener.accept().await.unwrap();
            tokio::time::sleep(Duration::from_secs(5)).await;
        });

        let cfg = ProviderConfig {
            kind: ProviderKind::OpenaiCompat,
            base_url: format!("http://{addr}/v1"),
            ..Default::default()
        };
        let res = probe_provider(&cfg, "gpt-test", Duration::from_millis(250)).await;
        server.abort();
        assert!(!res.ok);
        assert!(
            res.error.as_deref().unwrap_or_default().contains("超时"),
            "unexpected error: {res:?}"
        );
    }

    #[test]
    fn redact_secret_handles_raw_and_percent_encoded_values() {
        let secret = "AIzaSy+Test/Key=1";
        let raw = format!("request failed for https://example.com?key={secret}");
        assert!(!redact_secret(&raw, secret).contains(secret));
        let encoded = format!(
            "request failed for https://example.com?key={}",
            percent_encode_secret(secret)
        );
        let cleaned = redact_secret(&encoded, secret);
        assert!(!cleaned.contains(&percent_encode_secret(secret)));
        assert!(cleaned.contains("<REDACTED>"));
    }
}
