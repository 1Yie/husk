//! A single authoritative inventory per conversation. A tab key is never reused,
//! even if the URL is the same. Only the desktop driver sees platform handles.
use serde::Serialize;
use serde_json::{json, Value};
use std::sync::Arc;
mod actions;
pub use actions::{execute, execute_batch, BrowserDriver, Outcome, StepRecord};
mod tools;
pub use tools::{catalog, observe_mode, steps};
pub const CURSOR_SCRIPT: &str = include_str!("scripts/cursor.js");
pub const SCRIPT: &str = concat!(
    "(() => {\n",
    include_str!("scripts/cursor.js"),
    include_str!("scripts/page.js"),
    "\n})();"
);
pub type PageReply = tokio::sync::oneshot::Sender<Result<Value, String>>;
pub type PageExecutor = Arc<dyn Fn(Value, PageReply) + Send + Sync>;

pub fn allowed_web_url(url: &url::Url) -> bool {
    matches!(url.scheme(), "http" | "https")
        && url.username().is_empty()
        && url.password().is_none()
        && url.host_str().is_some_and(|h| {
            !matches!(
                h.trim_end_matches('.'),
                "tauri.localhost" | "ipc.localhost" | "asset.localhost"
            )
        })
}

pub fn web_url(args: &Value) -> Result<String, String> {
    let url = args["url"]
        .as_str()
        .filter(|s| s.len() <= 8192)
        .and_then(|s| url::Url::parse(s).ok())
        .filter(allowed_web_url)
        .ok_or("Expected an external HTTP(S) URL without credentials")?;
    Ok(url.into())
}

#[derive(Serialize, Clone, Debug)]
pub struct Tab {
    pub key: String,
    pub url: String,
    pub title: String,
    pub loading: bool,
    pub zoom: u64,
    pub document: u64,
    #[serde(rename = "canGoBack")]
    pub can_go_back: bool,
    #[serde(rename = "canGoForward")]
    pub can_go_forward: bool,
    #[serde(skip)]
    pub reference: String,
}
#[derive(Serialize, Clone, Debug, Default)]
pub struct BrowserSession {
    pub tabs: Vec<Tab>,
    pub active: String,
    pub version: u64,
}
impl BrowserSession {
    pub fn current(&self) -> Option<&Tab> {
        self.tabs.iter().find(|t| t.key == self.active)
    }
    pub fn open(&mut self, url: String, new_tab: bool) -> Result<(), String> {
        if !new_tab && self.current().is_some_and(|t| t.url.is_empty()) {
            let tab = self.tabs.iter_mut().find(|t| t.key == self.active).unwrap();
            tab.loading = !url.is_empty();
            tab.url = url;
        } else {
            let mut bytes = [0; 16];
            getrandom::fill(&mut bytes).map_err(|_| "无法分配标签")?;
            let id = u128::from_be_bytes(bytes);
            self.active = format!(
                "{:08x}-{:04x}-{:04x}-{:04x}-{:012x}",
                id >> 96,
                (id >> 80) as u16,
                (id >> 64) as u16,
                (id >> 48) as u16,
                id & 0xffffffffffff
            );
            self.tabs.push(Tab {
                key: self.active.clone(),
                reference: format!("t{:016x}", id as u64),
                title: String::new(),
                loading: !url.is_empty(),
                url,
                zoom: 100,
                document: 0,
                can_go_back: false,
                can_go_forward: false,
            });
        }
        self.version += 1;
        Ok(())
    }
    pub fn select(&mut self, key: &str) -> Result<(), String> {
        if !self.tabs.iter().any(|t| t.key == key) {
            return Err("标签已关闭".into());
        }
        self.active = key.into();
        self.version += 1;
        Ok(())
    }
    pub fn close(&mut self, key: &str) -> Result<(), String> {
        let i = self
            .tabs
            .iter()
            .position(|t| t.key == key)
            .ok_or("标签已关闭")?;
        self.tabs.remove(i);
        if self.active == key {
            self.active = self
                .tabs
                .get(i.saturating_sub(1))
                .map(|t| t.key.clone())
                .unwrap_or_default();
        }
        self.version += 1;
        Ok(())
    }
    pub fn update(&mut self, key: &str, change: impl FnOnce(&mut Tab)) -> bool {
        let Some(t) = self.tabs.iter_mut().find(|t| t.key == key) else {
            return false;
        };
        change(t);
        self.version += 1;
        true
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn duplicate_urls_have_distinct_live_handles() {
        let mut b = BrowserSession::default();
        b.open(String::new(), true).unwrap();
        let first = b.active.clone();
        b.open("https://example.org".into(), false).unwrap();
        assert_eq!(b.active, first);
        b.open("https://example.org".into(), false).unwrap();
        assert_ne!(b.active, first);
        assert_ne!(b.tabs[0].reference, b.tabs[1].reference);
        b.close(&first).unwrap();
        assert!(!b.update(&first, |_| panic!()));
        assert!(b.select(&first).is_err());
        assert_eq!(b.version, 4);
    }
}
