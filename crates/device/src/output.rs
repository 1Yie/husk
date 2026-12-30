//! Bound and serialize native results. Validation at the receiving end
//! remains independent of the foreground process.
use agent_tool::ToolResult;
use base64::{engine::general_purpose::STANDARD, Engine as _};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{io::Read, path::Path};

pub fn hash(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}
pub const LIMIT: usize = 12 * 1024 * 1024;
pub const CHUNK: usize = 32768;
pub const TEXT_LIMIT: usize = 512 * 1024;
pub const OVERSIZE: &str =
    "Device result exceeds 512 KiB. Check the current state. Do not replay actions.";

/// A lost observation is never permission to repeat an action. Preserve the
/// original effects, step counts, errors and delivery evidence without a
/// stale snapshot ID or a reference to a file the receiver did not accept.
pub fn without_observation(text: &str, reason: &str) -> Option<String> {
    const NEXT: &str = "Observation unavailable. Check current state before continuing. Do not replay completed inputs.";
    let receipt = if text.starts_with("Computer action: effect=") {
        let (action, _) = text.split_once("\n\n")?;
        format!("{action}\n\nObservation failed: {reason}. {NEXT}")
    } else {
        let mut payload: Value = serde_json::from_str(text).ok()?;
        if !payload["steps"].is_array() || !payload["effect"].is_string() {
            return None;
        }
        payload["observation"] = Value::Null;
        payload["observationError"] = json!(reason);
        payload["next"] = json!(NEXT);
        if payload["status"] == "completed" {
            payload["status"] = json!("observation_failed");
        }
        payload.to_string()
    };
    (receipt.len() <= TEXT_LIMIT).then_some(receipt)
}

/// Native tools return their own staged attachment. Read only that file,
/// before releasing the page/desktop, and send bounded raw PNG chunks.
pub struct Output {
    pub text: String,
    pub image: Option<Vec<u8>>,
}
impl Output {
    pub(super) fn from_tool(root: &Path, mut result: ToolResult) -> Result<Self, String> {
        if result.commit.is_some() || result.images.len() > 1 {
            return Err("不支持此设备输出类型".into());
        }
        let read_image = |file: &Path| -> Result<Vec<u8>, String> {
            let root = root.canonicalize().map_err(|_| "工作区已失效")?;
            let dir = root
                .join(crate::profile::workspace_dir_name())
                .join("attachments");
            if file.parent() != Some(dir.as_path())
                || file.is_symlink()
                || file.canonicalize().ok().as_deref() != Some(file)
                || !file.file_name().and_then(|s| s.to_str()).is_some_and(|s| {
                    (s.starts_with("shot-") || s.starts_with("browser-")) && s.ends_with(".png")
                })
            {
                return Err("截图来源无效".into());
            }
            let mut bytes = Vec::new();
            let input = husk_private_fs::read_file(file).map_err(|_| "截图无效或包含共享链接")?;
            if input.metadata().map_err(|_| "截图已失效")?.len() > LIMIT as u64 {
                return Err("截图过大".into());
            }
            input
                .take(LIMIT as u64 + 1)
                .read_to_end(&mut bytes)
                .map_err(|_| "无法读取截图")?;
            if bytes.len() > LIMIT || !bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
                return Err("无效的截图".into());
            }
            Ok(bytes)
        };
        let mut image = match result
            .images
            .pop()
            .map(|image| read_image(&image.path))
            .transpose()
        {
            Ok(image) => image,
            Err(error) => {
                result.content = without_observation(&result.content, &error).ok_or(error)?;
                None
            }
        };
        if result.content.len() > TEXT_LIMIT {
            // Preserve action receipts when only the observation overflowed.
            let mut payload: Value = serde_json::from_str(&result.content).map_err(|_| OVERSIZE)?;
            if !payload["steps"].is_array() {
                return Err(OVERSIZE.into());
            }
            let object = payload.as_object_mut().ok_or(OVERSIZE)?;
            for key in ["observation", "snapshot", "result"] {
                object.remove(key);
            }
            // A crop without its grid and base must never be accepted as a
            // full image or advance the native comparison baseline.
            image = None;
            payload["truncated"] = json!(true);
            payload["observationError"] = json!(OVERSIZE);
            payload["next"] = json!("Check current state. Do not replay completed inputs.");
            result.content = payload.to_string();
            if result.content.len() > TEXT_LIMIT {
                return Err(OVERSIZE.into());
            }
        }
        Ok(Self {
            text: result.content,
            image,
        })
    }
    pub fn transfer(
        &self,
        mut send: impl FnMut(usize, String) -> Result<(), String>,
    ) -> Result<Option<String>, String> {
        let Some(data) = &self.image else {
            return Ok(None);
        };
        for (index, part) in data.chunks(CHUNK).enumerate() {
            send(index * CHUNK, STANDARD.encode(part))?;
        }
        Ok(Some(hash(data)))
    }
}

#[test]
fn missing_or_oversized_files_preserve_the_receipt_without_a_binding() {
    use agent_llm_core::types::ImageRef;
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let dir = root
        .join(crate::profile::workspace_dir_name())
        .join("attachments");
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("shot-test.png");
    let image = ImageRef::for_path(file.clone()).unwrap();
    let capture = "[device screenshot]\nwindow of Reader and snapshot_id=12";
    let action = "Computer action: effect=unverified\nRequested click. (delivery=pointer)";
    let batch = json!({"status":"interrupted","effect":"unverified","actionDispatched":true,
        "completedSteps":1,"discardedSteps":2,"steps":[{"status":"ok"},{"status":"failed"},{"status":"skipped"}],
        "observation":capture,"error":"target changed"});
    for oversized in [false, true] {
        if oversized {
            std::fs::File::create(&file)
                .unwrap()
                .set_len((LIMIT + 1) as u64)
                .unwrap();
        }
        for text in [
            format!("{action}\n\n{capture}"),
            batch.to_string(),
            capture.into(),
        ] {
            let mut tool = ToolResult::text(text.clone());
            tool.images.push(image.clone());
            let result = Output::from_tool(&root, tool);
            if text == capture {
                assert!(result.is_err());
                continue;
            }
            let out = result.unwrap();
            assert!(out.image.is_none() && !out.text.contains("snapshot_id"));
            assert!(out.text.contains("Do not replay"));
            if text.starts_with(action) {
                assert!(out.text.starts_with(action));
            } else {
                let actual: Value = serde_json::from_str(&out.text).unwrap();
                for key in [
                    "steps",
                    "effect",
                    "status",
                    "completedSteps",
                    "discardedSteps",
                    "error",
                    "actionDispatched",
                ] {
                    assert_eq!(actual[key], batch[key]);
                }
                assert!(actual["observation"].is_null());
            }
        }
    }
    std::fs::write(&file, b"\x89PNG\r\n\x1a\n").unwrap();
    let mut long = batch;
    long["observation"] = json!(capture.repeat(TEXT_LIMIT / capture.len() + 1));
    let mut tool = ToolResult::text(long.to_string());
    tool.images.push(image);
    let out = Output::from_tool(&root, tool).unwrap();
    assert!(out.image.is_none() && !out.text.contains("snapshot_id"));
    let actual: Value = serde_json::from_str(&out.text).unwrap();
    assert_eq!(actual["truncated"], true);
    assert_eq!(actual["steps"], long["steps"]);
}

#[test]
fn long_results_remain_complete_and_parseable() {
    for text in [
        json!({"snapshot": "按钮\n".repeat(3800), "next": "page-2"}).to_string(),
        json!({"steps":[{"index":1,"status":"ok"}],"observation":"\\".repeat(48300),
               "completedSteps":1,"status":"completed"})
        .to_string(),
        "树\n".repeat(8100),
    ] {
        let out = Output::from_tool(Path::new("."), ToolResult::text(text.clone())).unwrap();
        assert_eq!(out.text.len(), text.len());
        assert_eq!(out.text, text);
    }
}

#[test]
fn oversized_observation_keeps_the_action_receipt() {
    let payload = json!({"status":"interrupted", "completedSteps":1, "discardedSteps":2,
        "steps":[{"index":1, "status":"ok","action":"click"}],
        "observation": "a".repeat(TEXT_LIMIT)});
    let out = Output::from_tool(Path::new("."), ToolResult::text(payload.to_string())).unwrap();
    let received: Value = serde_json::from_str(&out.text).unwrap();
    assert_eq!(received["steps"], payload["steps"]);
    assert_eq!(received["status"], "interrupted");
    assert_eq!(received["completedSteps"], 1);
    assert_eq!(received["discardedSteps"], 2);
    assert_eq!(received["truncated"], true);
    assert_eq!(received["observationError"], OVERSIZE);
    assert!(
        Output::from_tool(Path::new("."), ToolResult::text("a".repeat(TEXT_LIMIT + 1))).is_err()
    );
}
