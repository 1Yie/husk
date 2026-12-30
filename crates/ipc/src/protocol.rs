//! Negotiate before creating a workspace or dispatching any user operation.
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

pub const VERSION: u32 = 1;
/// Small JSON lines remain strictly bounded, including the newline.
/// Large requests are admitted only after window authentication.
pub const LINE_LIMIT: usize = 64 * 1024;
/// Reply budgets include the envelope and the terminating newline.
pub const DESKTOP_REPLY_LIMIT: usize = 16 * 1024 * 1024;
pub const WINDOW_REPLY_LIMIT: usize = 32 * 1024 * 1024;
pub const UPLOAD_CHUNK: usize = 32 * 1024;
pub const UPLOAD_LIMIT: usize = 4 * 1024 * 1024;
pub const FORMAT: u32 = 1;
pub const BUILD: &str = env!("CARGO_PKG_VERSION");
pub const FEATURES: &[&str] = &[
    "receipts",
    "drain",
    "upgrade",
    "editor_eof",
    "editor_scope",
    "workspace_events",
    "window",
    "device_stream",
    "device_auto",
    "device_delivery",
    "scoped_plugins",
    "settings_revision",
    "control_receipts",
    "window_resume",
    "manifest_revision",
    "device_policy",
    "notification_owner",
    "bounded_requests",
    "conflict_review",
    "device_text",
    "device_preview",
    "queue_promote",
    "feed_pages",
    "script_tool",
    "automations",
];

/// Actor counters restart with the process. A decision that replaces local
/// history must name the process and the instance that displayed the conflict.
pub fn conflict_id(generation: &str, instance: u64) -> String {
    format!("{generation}:{instance}")
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Hello {
    pub workspace: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub editor_grants: Option<PathBuf>,
    pub version: u32,
    pub generation: String,
    pub min_version: Option<u32>,
    pub max_version: Option<u32>,
    pub min_format: Option<u32>,
    pub max_format: Option<u32>,
    pub build: Option<String>,
    #[serde(default)]
    pub required_features: Vec<String>,
    #[serde(default)]
    pub window: bool,
}

impl Hello {
    pub fn new(generation: String, workspace: Option<PathBuf>, role: &str) -> Self {
        let required = match role {
            "editor" => &["editor_eof", "editor_scope", "drain"][..],
            "window" => &[
                "receipts",
                "drain",
                "upgrade",
                "workspace_events",
                "window",
                "device_stream",
                "scoped_plugins",
                "settings_revision",
                "control_receipts",
                "window_resume",
                "manifest_revision",
                "device_policy",
                "notification_owner",
                "bounded_requests",
                "conflict_review",
                "device_text",
                "device_preview",
                "queue_promote",
                "feed_pages",
            ][..],
            _ => &["receipts", "drain", "device_text"][..],
        };
        Self {
            workspace,
            editor_grants: None,
            version: VERSION,
            generation,
            min_version: Some(VERSION),
            max_version: Some(VERSION),
            min_format: Some(FORMAT),
            max_format: Some(FORMAT),
            build: Some(BUILD.to_string()),
            required_features: required.iter().map(|s| s.to_string()).collect(),
            window: role == "window",
        }
    }
    pub fn compatible(&self) -> bool {
        self.min_version.unwrap_or(self.version) <= VERSION
            && self.max_version.unwrap_or(self.version) >= VERSION
            && self.min_format.unwrap_or(FORMAT) <= FORMAT
            && self.max_format.unwrap_or(FORMAT) >= FORMAT
            && self
                .required_features
                .iter()
                .all(|f| FEATURES.contains(&f.as_str()))
    }
    pub fn accepts(&self, reply: &serde_json::Value) -> bool {
        reply["ok"] == true
            && reply["version"] == VERSION
            && reply["format"] == FORMAT
            && reply["generation"] == self.generation
            && reply["build"].is_string()
            && self.required_features.iter().all(|f| {
                reply["features"]
                    .as_array()
                    .is_some_and(|list| list.iter().any(|v| v == f))
            })
    }
}
