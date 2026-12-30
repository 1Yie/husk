//! Explicit catalog reads only. Do not forward profile credentials or follow redirects.
use serde_json::Value;
use std::time::Duration;

fn address(raw: &str) -> Result<reqwest::Url, String> {
    let url = reqwest::Url::parse(raw).map_err(|_| "请输入有效的 HTTPS 地址")?;
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || url.host_str().is_none()
    {
        return Err("目录须使用不含凭据、查询和片段的 HTTPS 地址".into());
    }
    Ok(url)
}
fn parse(bytes: &[u8]) -> Result<Value, String> {
    let mut value: Value = serde_json::from_slice(bytes).map_err(|_| "目录不是有效的 JSON")?;
    let rows = if value.get("plugins").is_some() {
        value["plugins"].take()
    } else if value.is_array() {
        value
    } else {
        Value::Array(vec![value])
    };
    let list = rows.as_array().ok_or("无效插件目录")?;
    if list.len() > 100
        || list.iter().any(|p| {
            !p["id"].is_string()
                || !p["name"].is_string()
                || p["kind"] == "mcp"
                || (!p["entry"].is_null() && p["kind"] != "wasm")
        })
    {
        return Err("目录最多包含 100 个独立插件，且不能包含 MCP 服务".into());
    }
    Ok(rows)
}
pub(super) async fn read(payload: Option<Value>) -> Result<Value, String> {
    let url = address(
        payload
            .as_ref()
            .and_then(|p| p["url"].as_str())
            .ok_or("缺少目录地址")?,
    )?;
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(15))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|_| "无法创建目录请求")?;
    let mut response = client
        .get(url)
        .send()
        .await
        .map_err(|_| "无法访问插件目录")?;
    if !response.status().is_success() {
        return Err(format!("插件目录返回 HTTP {}", response.status().as_u16()));
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| "插件目录下载中断")? {
        if bytes.len() + chunk.len() > 1024 * 1024 {
            return Err("插件目录超过 1 MiB".into());
        }
        bytes.extend_from_slice(&chunk);
    }
    parse(&bytes)
}
#[test]
fn plugin_catalog_rejects_credentials_and_mixed_entries() {
    assert!(address("https://example.org/plugins.json").is_ok());
    for url in [
        "http://example.org",
        "https://user:pass@example.org",
        "https://example.org?token=x",
    ] {
        assert!(address(url).is_err())
    }
    assert!(parse(br#"{"plugins":[{"id":"brief","name":"Brief"}]}"#).is_ok());
    assert!(parse(br#"{"id":"bridge","name":"Bridge","entry":{"command":"x"}}"#).is_err());
}
