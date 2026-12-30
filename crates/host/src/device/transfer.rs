//! Screenshot frames are attached to one claimed operation. No wire path,
//! pathname lookup by the client, or data URL in a journal. Incomplete frames
//! are memory-only and die on timeout, disconnect or revocation.
pub(super) mod chain;
use super::*;
use agent_kernel::compaction::{KEEP_TOOL_IMAGES, PRUNE_TOOL_IMAGES_AT};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use husk_device::output::{hash, CHUNK, LIMIT, OVERSIZE, TEXT_LIMIT};
use husk_llm::{types::ImageRef, ChatMessage, Role};
use std::{
    collections::VecDeque,
    io::{Read, Seek, Write},
    path::Path,
    time::Duration,
};
use tokio::time::Instant;

#[derive(Default, Debug)]
pub(super) struct Images {
    directory: std::sync::OnceLock<std::path::PathBuf>,
    files: Mutex<VecDeque<tempfile::NamedTempFile>>,
    pub(super) previews: Mutex<VecDeque<projection::Preview>>,
    // Number of retained frames from the last guaranteed full window view.
    // Projection may lose a prefix even before the file cache evicts it.
    chain: std::sync::atomic::AtomicUsize,
    refresh: AtomicBool,
}

fn directory(data: &Path) -> std::path::PathBuf {
    data.join("device-observations")
}

fn observation_name(name: &std::ffi::OsStr) -> bool {
    name.to_str()
        .is_some_and(|s| s.starts_with("husk-observation-") && s.ends_with(".png"))
}

/// Call only after obtaining exclusive profile ownership. Old frames have no
/// live consumer after restart. Never follow a link or remove arbitrary files.
pub fn clean_observations(data: &Path) -> anyhow::Result<()> {
    let dir = directory(data);
    husk_private_fs::private_dir(&dir)?;
    for item in std::fs::read_dir(&dir)? {
        let item = item?;
        if observation_name(&item.file_name()) && item.file_type()?.is_file() {
            std::fs::remove_file(item.path())?;
        }
    }
    Ok(())
}

impl Slot {
    fn preview_file<'a>(
        files: &'a mut VecDeque<tempfile::NamedTempFile>,
        name: &str,
    ) -> Option<&'a mut tempfile::NamedTempFile> {
        files
            .iter_mut()
            .rev()
            .take(KEEP_TOOL_IMAGES.max(1))
            .find(|f| f.path().file_name().and_then(|s| s.to_str()) == Some(name))
    }

    // An expanded tool row only needs to know whether to offer a preview.
    // Check the retained file's identity without reading or encoding the PNG.
    pub(crate) fn has_preview(&self, name: &str) -> bool {
        self.1.files.lock().is_ok_and(|mut files| {
            Self::preview_file(&mut files, name).is_some_and(|file| live_frame(file))
        })
    }

    // Only the already-open descriptor retained by this session can supply
    // bytes. Never interpret a webview argument as a filesystem path.
    pub(crate) fn preview(&self, name: &str) -> Result<String, String> {
        const EXPIRED: &str = "截图已过期或不属于当前会话";
        let mut bytes = Vec::new();
        {
            let mut files = self.1.files.lock().map_err(|_| EXPIRED)?;
            let file = Self::preview_file(&mut files, name)
                .filter(|f| live_frame(f))
                .ok_or(EXPIRED)?
                .as_file_mut();
            file.rewind().map_err(|_| EXPIRED)?;
            file.take(ImageRef::MAX_IMAGE_BYTES + 1)
                .read_to_end(&mut bytes)
                .map_err(|_| EXPIRED)?;
        }
        if bytes.len() as u64 > ImageRef::MAX_IMAGE_BYTES
            || !bytes.starts_with(b"\x89PNG\r\n\x1a\n")
        {
            return Err(EXPIRED.into());
        }
        Ok(STANDARD.encode(bytes))
    }
    pub(crate) fn locate_images(&self, data: &Path) {
        self.1.directory.get_or_init(|| directory(data));
    }

    /// Project only this session's live device frames. The journal outlives
    /// both the temporary files and, after reopening, the owning session.
    pub(crate) fn project_observations(&self, rows: &mut [ChatMessage]) {
        if let Some(link) = self.get("screenshot") {
            link.projection.lock().unwrap().apply(rows);
        }
        let mut retained = None;
        let mut visible = Vec::new();
        let mut tool_frames = 0;
        for row in rows.iter_mut().filter(|m| m.role == Role::Tool) {
            let before = row.images.len();
            row.images.retain(|image| {
                let path = &image.path;
                if !path.file_name().is_some_and(observation_name)
                    || !path
                        .parent()
                        .is_some_and(|dir| dir.ends_with("device-observations"))
                {
                    return true;
                }
                // Check up to six descriptors once, never open a path supplied
                // by a journal. A replaced or missing frame is also expired.
                let paths = retained.get_or_insert_with(|| {
                    let files = self.1.files.lock().unwrap_or_else(|e| e.into_inner());
                    files
                        .iter()
                        .filter(|f| live_frame(f))
                        .map(|f| f.path().to_owned())
                        .collect::<Vec<_>>()
                });
                let keep = paths.contains(path);
                if keep {
                    visible.push(path.clone());
                }
                keep
            });
            tool_frames += usize::from(!row.images.is_empty());
            if row.images.len() != before {
                expire_capture(row.content.get_or_insert_with(String::new));
            }
        }
        let files = self.1.files.lock().unwrap_or_else(|e| e.into_inner());
        let chain = self.1.chain.load(Ordering::Acquire);
        if chain > 0
            && (tool_frames >= PRUNE_TOOL_IMAGES_AT
                || files.len() < chain
                || !files
                    .iter()
                    .rev()
                    .take(chain)
                    .all(|f| visible.iter().any(|p| p == f.path())))
        {
            self.1.refresh.store(true, Ordering::Release);
        }
    }
}

fn live_frame(file: &tempfile::NamedTempFile) -> bool {
    let Ok(named) = file.path().symlink_metadata() else {
        return false;
    };
    if !named.is_file() {
        return false;
    }
    let Ok(owned) = husk_private_fs::check_file(file.as_file()) else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        named.dev() == owned.dev() && named.ino() == owned.ino()
    }
    #[cfg(not(unix))]
    {
        // On Windows NamedTempFile::reopen uses the handle even if its
        // path was replaced, so check the file at the name separately.
        named.len() == owned.len()
            && named
                .created()
                .is_ok_and(|time| owned.created().ok() == Some(time))
            && named.modified().ok() == owned.modified().ok()
    }
}

/// Replace the attachment marker only on a tool row whose image expired.
/// Also recognize the temporary filenames used by older desktop clients.
fn expire_capture(text: &mut String) {
    use agent_tools_computer::screenshot::ATTACHED;
    const EXPIRED: &str = "[device screenshot expired]";
    fn replace_header(text: &mut String) -> bool {
        let line = text.lines().next().unwrap_or_default();
        if line == ATTACHED {
            text.replace_range(..line.len(), EXPIRED);
            return true;
        }
        let Some(path) = line.strip_prefix("screenshot saved: ") else {
            return false;
        };
        let path = path.replace('\\', "/");
        let Some(id) = path
            .strip_prefix(".husk/attachments/shot-")
            .and_then(|s| s.strip_suffix(".png"))
        else {
            return false;
        };
        if id.len() != 6 || !id.bytes().all(|b| b.is_ascii_alphanumeric()) {
            return false;
        }
        text.replace_range(..line.len(), EXPIRED);
        true
    }
    if text.starts_with('{') {
        if !text.contains(ATTACHED) && !text.contains("screenshot saved: ") {
            return;
        }
        if let Ok(mut receipt) = serde_json::from_str::<Value>(text) {
            if receipt["steps"].is_array() && receipt["effect"].is_string() {
                if let Some(Value::String(observation)) = receipt.get_mut("observation") {
                    if replace_header(observation) {
                        *text = receipt.to_string();
                    }
                }
            }
        }
        return;
    }
    if text.contains(ATTACHED) || text.starts_with("Computer action: effect=") {
        if let Some((prefix, observation)) = text.split_once("\n\n") {
            let mut observation = observation.to_owned();
            if replace_header(&mut observation) {
                *text = format!("{prefix}\n\n{observation}");
                return;
            }
        }
    }
    if !replace_header(text) {
        text.push('\n');
        text.push_str(EXPIRED);
    }
}

impl Images {
    pub(super) fn needs_keyframe(&self) -> bool {
        // poll holds pending. complete locks the cache first, so never wait here.
        self.refresh.load(Ordering::Acquire)
            || self.files.try_lock().map_or(true, |files| {
                files.is_empty()
                    || files.len() >= PRUNE_TOOL_IMAGES_AT
                    || self.chain.load(Ordering::Acquire) == 0
            })
    }

    fn stage(&self, data: &[u8]) -> Result<(ImageRef, tempfile::NamedTempFile, [u32; 2]), String> {
        if data.len() > LIMIT || !data.starts_with(b"\x89PNG\r\n\x1a\n") {
            return Err("无效的截图".into());
        }
        let (w, h) =
            image::ImageReader::with_format(std::io::Cursor::new(data), image::ImageFormat::Png)
                .into_dimensions()
                .map_err(|_| "无效 PNG 截图")?;
        if w == 0 || h == 0 || u64::from(w) * u64::from(h) > 24_000_000 {
            return Err("截图尺寸超限".into());
        }
        // Decode with a budget and re-encode so metadata and arbitrary trailers
        // can never be interpreted as part of the attachment.
        let mut decoder =
            image::ImageReader::with_format(std::io::Cursor::new(data), image::ImageFormat::Png);
        let mut limits = image::Limits::default();
        limits.max_alloc = Some(128 * 1024 * 1024);
        decoder.limits(limits);
        let image = decoder.decode().map_err(|_| "无效 PNG 截图")?;
        let dir = self.directory.get().ok_or("截图存储尚未初始化")?;
        husk_private_fs::check_dir(dir).map_err(|_| "截图存储不可用")?;
        let mut file = tempfile::Builder::new()
            .prefix("husk-observation-")
            .suffix(".png")
            .tempfile_in(dir)
            .map_err(|e| e.to_string())?;
        image
            .write_to(file.as_file_mut(), image::ImageFormat::Png)
            .map_err(|_| "无法保存截图")?;
        file.flush().map_err(|e| e.to_string())?;
        if file.as_file().metadata().map_err(|e| e.to_string())?.len() > ImageRef::MAX_IMAGE_BYTES {
            return Err("截图过大".into());
        }
        let image = ImageRef::for_path(file.path().to_path_buf()).ok_or("无效的图像")?;
        Ok((image, file, [w, h]))
    }
}

#[derive(Debug, Default)]
pub(super) struct Buffer {
    text: String,
    data: Vec<u8>,
    started: Option<Instant>,
    staged: Option<Result<Staged, String>>,
}

#[derive(Debug)]
struct Staged {
    digest: String,
    image: ImageRef,
    file: tempfile::NamedTempFile,
    dimensions: [u32; 2],
}
impl Buffer {
    pub(super) fn check(&self) -> Result<(), String> {
        if self
            .started
            .is_some_and(|start| start.elapsed() > Duration::from_secs(30))
        {
            return Err("设备结果传输已过期".into());
        }
        Ok(())
    }
    fn push(&mut self, offset: usize, encoded: &str) -> Result<(), String> {
        self.check()?;
        if self.staged.is_some()
            || self.data.len() != offset
            || encoded.is_empty()
            || encoded.len() > CHUNK.div_ceil(3) * 4
        {
            return Err("截图分块不匹配".into());
        }
        let bytes = STANDARD.decode(encoded).map_err(|_| "无效的截图分块")?;
        if bytes.len() > CHUNK || self.data.len() + bytes.len() > LIMIT {
            return Err("截图过大".into());
        }
        self.started.get_or_insert_with(Instant::now);
        self.data.extend(bytes);
        Ok(())
    }
    fn validate(&mut self, digest: &str, images: &Images) -> Result<bool, String> {
        if self.staged.is_some() {
            return Err("截图已确认".into());
        }
        let checked = self
            .finish(digest, images)
            .map(|(image, file, dimensions)| Staged {
                digest: digest.into(),
                image,
                file,
                dimensions,
            });
        let valid = checked.is_ok();
        self.data = Vec::new();
        self.staged = Some(checked);
        Ok(valid)
    }

    fn finish(
        &self,
        expected: &str,
        images: &Images,
    ) -> Result<(ImageRef, tempfile::NamedTempFile, [u32; 2]), String> {
        self.check()?;
        if hash(&self.data) != expected {
            return Err("截图校验失败".into());
        }
        images.stage(&self.data)
    }
}

// An attachment in either half requires the other. Status-only replies
// can still renew an ID without a new image or refer to a pending result.
fn staged_attachment_missing(
    result: &Result<ToolResult, String>,
    digest: Option<&str>,
    frame: &Option<chain::Frame>,
) -> bool {
    if digest.is_some() {
        return frame.is_none();
    }
    result
        .as_ref()
        .is_ok_and(|out| !matches!(chain::frame(&out.content), Ok(None)))
}

impl Link {
    pub(crate) fn chunk(&self, id: u64, offset: usize, data: &str) -> Result<(), String> {
        let mut pending = self.pending.lock().unwrap();
        let p = pending
            .as_mut()
            .filter(|p| p.claimed && p.request["request"] == id && !p.reply.is_closed())
            .ok_or("设备操作已过期")?;
        let can_capture = match p.request["name"].as_str() {
            Some("screenshot") => p
                .input
                .as_ref()
                .is_none_or(|g| g.permits_call("screenshot")),
            Some(WINDOW_UPDATE) => p.input.as_ref().is_some_and(|g| g.automatic && g.valid()),
            Some("browser_screenshot") => true,
            Some("computer") => p
                .input
                .as_ref()
                .is_some_and(|g| g.allows_image(&p.request["args"])),
            Some("browser_act") => p.request["args"]["observe"] == "screenshot",
            _ => false,
        };
        if !can_capture {
            return Err("该操作不允许提供截图".into());
        }
        p.buffer
            .as_mut()
            .ok_or("设备操作已过期")?
            .push(offset, data)?;
        p.last_seen = Instant::now();
        Ok(())
    }

    // The managed desktop waits for this response before submitting
    // the final receipt. PNG decode/re-encode cannot publish a binding.
    pub(crate) fn stage_image(&self, id: u64, digest: &str) -> Result<bool, String> {
        let mut buffer = {
            let mut pending = self.pending.lock().unwrap();
            let p = pending
                .as_mut()
                .filter(|p| p.claimed && p.request["request"] == id && !p.reply.is_closed())
                .ok_or("设备操作已过期")?;
            p.buffer.take().ok_or("设备操作已过期")?
        };
        let checked = buffer.validate(digest, &self.images);
        let mut pending = self.pending.lock().unwrap();
        let p = pending
            .as_mut()
            .filter(|p| p.request["request"] == id && p.buffer.is_none() && !p.reply.is_closed())
            .ok_or("设备操作已过期")?;
        p.buffer = Some(buffer);
        if p.input.as_ref().is_some_and(|g| !g.valid()) {
            return Err("Desktop permission changed before delivery".into());
        }
        checked
    }

    pub(crate) fn complete(
        &self,
        id: u64,
        result: Result<String, String>,
        digest: Option<&str>,
        offset: usize,
        more: bool,
    ) -> Result<(), String> {
        let mut pending = self.pending.lock().unwrap();
        let p = pending
            .as_mut()
            .filter(|p| p.claimed && p.request["request"] == id && !p.reply.is_closed())
            .ok_or("设备操作已过期")?;
        let buffer = p.buffer.as_mut().ok_or("设备操作已过期")?;
        if offset != buffer.text.len() {
            return Err("设备结果分块不匹配".into());
        }
        if more {
            let text = result.as_ref().map_err(|_| "无效的设备结果分块")?;
            if text.is_empty() || digest.is_some() {
                return Err("无效的设备结果分块".into());
            }
            if offset + text.len() >= TEXT_LIMIT {
                let _ = pending.take().unwrap().reply.send(Err(OVERSIZE.into()));
                return Err(OVERSIZE.into());
            }
            buffer.check()?;
            buffer.started.get_or_insert_with(Instant::now);
            buffer.text.push_str(text);
            p.last_seen = Instant::now();
            return Ok(());
        }
        let mut buffer = p.buffer.take().unwrap();
        drop(pending);
        let mut result = result.and_then(|mut text| {
            buffer.check()?;
            if offset + text.len() > TEXT_LIMIT {
                return Err(OVERSIZE.into());
            }
            if offset > 0 {
                buffer.text.push_str(&text);
                text = std::mem::take(&mut buffer.text);
            }
            Ok(ToolResult::text(text))
        });
        let mut staged = None;
        let mut descriptor = None;
        let mut rejected = None;
        if let Ok(out) = &mut result {
            let attachment = (|| -> Result<(), String> {
                if let Some(hash) = digest {
                    if buffer.staged.is_none() {
                        // Compatible one-phase clients and local diagnostics.
                        buffer.validate(hash, &self.images)?;
                    }
                    let Staged {
                        digest,
                        image,
                        file,
                        dimensions,
                    } = buffer.staged.take().unwrap()?;
                    if digest != hash {
                        return Err("截图校验失败".into());
                    }
                    let frame = chain::frame(&out.content)?;
                    if frame.as_ref().is_some_and(|f| !f.fits(dimensions)) {
                        return Err("截图与窗口坐标映射不符".into());
                    }
                    descriptor = frame;
                    out.images.push(image);
                    staged = Some(file);
                    out.ui_type = Some("screenshot");
                } else if buffer.staged.is_some() || !buffer.data.is_empty() {
                    return Err("截图未完整传输".into());
                }
                Ok(())
            })();
            rejected = attachment.err();
        }
        // A slow PNG decode or an existing preview read must not delay
        // revoke. Lock the cache first, then recheck the exact claim.
        let cache = staged.map(|file| (self.images.files.lock().unwrap(), file));
        let mut pending = self.pending.lock().unwrap();
        if !pending
            .as_ref()
            .is_some_and(|p| p.request["request"] == id && p.buffer.is_none())
        {
            return Err("设备操作已过期".into());
        }
        let p = pending.take().unwrap();
        if p.input.as_ref().is_some_and(|g| !g.valid()) {
            let message = "Desktop permission changed before delivery";
            let _ = p.reply.send(Err(message.into()));
            return Err(message.into());
        }
        let update = p.request["name"] == WINDOW_UPDATE;
        if update && p.reply.is_closed() {
            self.discard_refresh(&p);
            return Err("设备操作已过期".into());
        }
        let desktop =
            update || matches!(p.request["name"].as_str(), Some("computer" | "screenshot"));
        let scoped = desktop && p.request["args"]["app"].is_string();
        if scoped && rejected.is_none() && staged_attachment_missing(&result, digest, &descriptor) {
            rejected = Some("窗口画面或坐标映射缺失".into());
        }
        let delta = descriptor.as_ref().is_some_and(|frame| frame.delta);
        if let Some(frame) = descriptor.as_ref() {
            if !frame.matches_app(&p.request["args"]["app"]) {
                rejected = Some("截图与请求的应用不符".into());
            } else if frame.has_base()
                && (p.request["forceKeyframe"] == true
                    || (update
                        && (p.request["args"]["repair"] == true
                            || p.request["args"]["replace"] == true))
                    || !self
                        .delivered
                        .lock()
                        .unwrap()
                        .as_ref()
                        .is_some_and(|base| frame.follows(base)))
            {
                rejected = Some("增量图缺少对应底图，需要重新同步".into());
            }
        }
        if let Some(reason) = rejected {
            self.images.refresh.store(true, Ordering::Release);
            if desktop {
                self.discarded_delivery.store(id, Ordering::Release);
            }
            let receipt = result
                .as_ref()
                .ok()
                .filter(|_| p.request["name"] == "computer")
                .and_then(|out| husk_device::output::without_observation(&out.content, &reason))
                .map(ToolResult::text);
            let _ = p.reply.send(receipt.ok_or_else(|| reason.clone()));
            return Err(reason);
        }
        // Never accept a PNG with an invalid or truncated action receipt.
        if digest.is_some() && result.is_err() {
            self.images.refresh.store(true, Ordering::Release);
            if desktop {
                self.discarded_delivery.store(id, Ordering::Release);
            }
            let _ = p.reply.send(result);
            return Err("无效截图已丢弃".into());
        }
        if let Ok(out) = &result {
            self.projection.lock().unwrap().record(&p, out);
        }
        if p.reply.send(result).is_err() {
            if update {
                self.discarded_delivery.store(id, Ordering::Release);
            }
            return Err("设备任务已结束".into());
        }
        if let Some((mut files, file)) = cache {
            *self.delivered.lock().unwrap() = descriptor;
            files.push_back(file);
            if !delta {
                self.images.chain.store(1, Ordering::Release);
                self.images.refresh.store(false, Ordering::Release);
            } else {
                self.images.chain.fetch_add(1, Ordering::AcqRel);
            }
            // Evict in batches across links and turns. This queue, shared
            // with request projection, is the authoritative live frame set.
            if files.len() > PRUNE_TOOL_IMAGES_AT {
                let drop_count = files.len().saturating_sub(KEEP_TOOL_IMAGES.max(1));
                files.drain(..drop_count);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image_fixture() -> Vec<u8> {
        let mut png = std::io::Cursor::new(Vec::new());
        image::DynamicImage::new_rgb8(2, 2)
            .write_to(&mut png, image::ImageFormat::Png)
            .unwrap();
        png.into_inner()
    }

    async fn claim(
        link: &Arc<Link>,
        name: &'static str,
    ) -> (u64, tokio::task::JoinHandle<Result<ToolResult, ToolError>>) {
        let call = tokio::spawn({
            let link = link.clone();
            async move { link.call(name, json!({}), None).await }
        });
        tokio::task::yield_now().await;
        let id = link.poll(None).unwrap()["request"].as_u64().unwrap();
        link.poll(Some(id)).unwrap();
        (id, call)
    }

    #[tokio::test]
    async fn only_the_final_ack_can_publish_a_staged_image_or_advance_the_chain() {
        use agent_kernel::permissions::{PermissionGate, PermissionMode};
        for fault in [
            "revoke", "digest", "app", "window", "base", "size", "metadata", "lost",
        ] {
            let root = tempfile::tempdir().unwrap();
            let slot = Slot::default();
            clean_observations(root.path()).unwrap();
            slot.locate_images(root.path());
            let link = slot.prepare("/computer inspect").unwrap();
            let lease = Lease::new(link.clone());
            let gate = Arc::new(std::sync::RwLock::new(PermissionGate::from_mode_str(
                "bypassPermissions",
            )));
            for version in 1..=4 {
                let args = json!({"app":"Reader","snapshot_id":version,
                    "actions":[{"action":"scroll","element":1,"scroll_direction":"down"}]});
                let grant = InputGrant::new(gate.clone(), &args).unwrap();
                let call = tokio::spawn({
                    let link = link.clone();
                    async move { link.call("computer", args, Some(grant)).await }
                });
                tokio::task::yield_now().await;
                let id = lease.poll(None).unwrap()["request"].as_u64().unwrap();
                let claim = lease.poll(Some(id)).unwrap();
                let full = matches!(version, 1 | 4);
                assert_eq!(claim["forceKeyframe"] == true, full, "{fault} #{version}");
                let mut mapping = json!({"window_frame":1,"view":"full","window_id":17,
                    "app":"Reader","snapshot_id":version+1,"grid":[2,2]});
                let mut bytes = image_fixture();
                if !full {
                    mapping["view"] = json!("delta");
                    mapping["base_snapshot_id"] = json!(version);
                    mapping["changed_regions"] = json!([{"context":[0,1,2,1],"image_y":0}]);
                    let mut png = std::io::Cursor::new(Vec::new());
                    image::DynamicImage::new_rgb8(2, 1)
                        .write_to(&mut png, image::ImageFormat::Png)
                        .unwrap();
                    bytes = png.into_inner();
                }
                let mut digest = hash(&bytes);
                if version == 3 {
                    match fault {
                        "app" => mapping["app"] = json!("Wrong"),
                        "window" => mapping["window_id"] = json!(19),
                        "base" => mapping["base_snapshot_id"] = json!(1),
                        "size" => mapping["changed_regions"][0]["context"] = json!([0, 1, 1, 1]),
                        "digest" => digest = hash(&[]),
                        _ => {}
                    }
                }
                let note = if version == 3 && fault == "metadata" {
                    "[device screenshot]\nno mapping".to_owned()
                } else {
                    format!("[device screenshot]\nWindow\n{mapping}")
                };
                let text = json!({"status":"completed","steps":[{"status":"ok","delivery":"scroll"}],
                    "actionDispatched":true,"effect":"unverified","completedSteps":1,"observation":note}).to_string();
                let count = slot.1.files.lock().unwrap().len();
                let missing = version == 3 && fault == "lost";
                if !missing {
                    assert_eq!(lease.chunk(id, 0, &STANDARD.encode(&bytes)).unwrap(), true);
                    let staged = lease.stage_image(id, &digest).unwrap();
                    if version == 3 && fault == "digest" {
                        assert_eq!(staged["rejected"], true);
                    } else {
                        assert_eq!(staged, true);
                        let path = link
                            .pending
                            .lock()
                            .unwrap()
                            .as_ref()
                            .unwrap()
                            .buffer
                            .as_ref()
                            .unwrap()
                            .staged
                            .as_ref()
                            .unwrap()
                            .as_ref()
                            .unwrap()
                            .image
                            .path
                            .clone();
                        assert!(!slot.has_preview(path.file_name().unwrap().to_str().unwrap()));
                    }
                    assert!(!call.is_finished());
                    assert_eq!(slot.1.files.lock().unwrap().len(), count);
                }
                if version == 3 && fault == "revoke" {
                    gate.write().unwrap().set_mode(PermissionMode::Default);
                    assert!(lease.verify_input(id).is_err());
                    assert!(lease.reply(id, Ok(text), Some(&digest), 0, false).is_err());
                    assert!(call.await.unwrap().is_err());
                    assert_eq!(
                        std::fs::read_dir(directory(root.path())).unwrap().count(),
                        count
                    );
                    break;
                }
                let ack = lease
                    .reply(
                        id,
                        Ok(text),
                        (!missing).then_some(digest.as_str()),
                        0,
                        false,
                    )
                    .unwrap();
                let result = call.await.unwrap().unwrap();
                if version == 3 {
                    assert_eq!(ack["discard"], true, "{fault}");
                    assert!(result.images.is_empty());
                    let receipt: Value = serde_json::from_str(&result.content).unwrap();
                    assert_eq!(receipt["status"], "observation_failed");
                    assert_eq!(receipt["effect"], "unverified");
                    assert_eq!(receipt["completedSteps"], 1);
                    assert_eq!(receipt["actionDispatched"], true);
                    assert_eq!(receipt["steps"][0]["delivery"], "scroll");
                    assert!(receipt["observation"].is_null());
                    assert!(!result.content.contains("snapshot_id"));
                    assert_eq!(slot.1.chain.load(Ordering::Acquire), 2);
                    assert_eq!(
                        std::fs::read_dir(directory(root.path())).unwrap().count(),
                        count
                    );
                } else {
                    assert_eq!(ack, true);
                    assert_eq!(result.images.len(), 1);
                    assert!(slot
                        .has_preview(result.images[0].path.file_name().unwrap().to_str().unwrap()));
                    assert_eq!(
                        slot.1.chain.load(Ordering::Acquire),
                        if full { 1 } else { 2 }
                    );
                }
            }
        }
    }

    #[tokio::test]
    async fn approved_auto_scroll_accepts_a_single_png_and_rechecks_before_delivery() {
        use agent_kernel::permissions::{PermissionGate, PermissionMode};
        let root = tempfile::tempdir().unwrap();
        clean_observations(root.path()).unwrap();
        let slot = Slot::default();
        slot.locate_images(root.path());
        for (mode, revoke) in [
            (None, false),
            (Some("screenshot"), false),
            (Some(" Auto "), true),
            (Some("none"), false),
        ] {
            let link = slot.prepare("/computer inspect").unwrap();
            let gate = Arc::new(std::sync::RwLock::new(PermissionGate::from_mode_str(
                "bypassPermissions",
            )));
            let mut args = json!({"app":"Reader","snapshot_id":5,
                "actions":[{"action":"scroll","element":1,"scroll_direction":"down"}]});
            if let Some(m) = mode {
                args["observe"] = json!(m);
            }
            let grant = InputGrant::new(gate.clone(), &args).unwrap();
            let call = tokio::spawn({
                let link = link.clone();
                async move { link.call("computer", args, Some(grant)).await }
            });
            tokio::task::yield_now().await;
            let id = link.poll(None).unwrap()["request"].as_u64().unwrap();
            let claim = link.poll(Some(id)).unwrap();
            let bytes = image_fixture();
            let chunk = link.chunk(id, 0, &STANDARD.encode(&bytes));
            if mode == Some("none") {
                assert_eq!(claim["autoObserve"], false);
                assert!(chunk.is_err());
                link.reply(id, Ok("status".into())).unwrap();
                assert!(call.await.unwrap().unwrap().images.is_empty());
                continue;
            }
            assert_eq!(claim["autoObserve"], true);
            chunk.unwrap();
            if revoke {
                gate.write().unwrap().set_mode(PermissionMode::Default);
            }
            assert_eq!(
                link.complete(id, Ok(r#"[device screenshot]
window of "Reader", image: 2x2. Use app="Reader" and snapshot_id=2 with computer at window pixel coordinates.
{"view":"delta"}"#.into()), Some(&hash(&bytes)), 0, false)
                    .is_err(),
                revoke
            );
            let result = call.await.unwrap();
            if revoke {
                assert!(result.is_err());
            } else {
                assert_eq!(result.unwrap().images.len(), 1);
                if mode == Some("screenshot") {
                    assert_ne!(claim["forceKeyframe"], true);
                    assert_eq!(
                        link.images.chain.load(Ordering::Acquire),
                        2,
                        "a legacy screenshot batch can depend on the previous keyframe"
                    );
                }
            }
        }
    }

    #[tokio::test]
    async fn projection_without_the_reference_requires_a_full_view_next() {
        let root = tempfile::tempdir().unwrap();
        clean_observations(root.path()).unwrap();
        let slot = Slot::default();
        slot.locate_images(root.path());
        let link = slot.prepare("/computer inspect").unwrap();
        let bytes = image_fixture();
        let (id, result) = claim(&link, "screenshot").await;
        link.chunk(id, 0, &STANDARD.encode(&bytes)).unwrap();
        link.complete(id, Ok("view".into()), Some(&hash(&bytes)), 0, false)
            .unwrap();
        let capture = result.await.unwrap().unwrap();
        assert_eq!(capture.images.len(), 1);
        assert!(!link.images.needs_keyframe());
        slot.project_observations(&mut [ChatMessage::user("continue")]);
        assert!(link.images.needs_keyframe());
        let args = json!({"app":"Reader","action":"scroll","element":57,"scroll_direction":"down"});
        let gate = Arc::new(std::sync::RwLock::new(
            agent_kernel::permissions::PermissionGate::from_mode_str("bypassPermissions"),
        ));
        let grant = InputGrant::new(gate, &args).unwrap();
        let result = tokio::spawn({
            let link = link.clone();
            async move { link.call("computer", args, Some(grant)).await }
        });
        tokio::task::yield_now().await;
        let id = link.poll(None).unwrap()["request"].as_u64().unwrap();
        assert_eq!(link.poll(Some(id)).unwrap()["forceKeyframe"], true);
        link.chunk(id, 0, &STANDARD.encode(&bytes)).unwrap();
        link.complete(id, Ok("[device screenshot]\nwindow of \"Reader\", image: 2x2. Use app=\"Reader\" and snapshot_id=6 with computer.".into()), Some(&hash(&bytes)), 0, false)
            .unwrap();
        result.await.unwrap().unwrap();
        assert!(!link.images.needs_keyframe());
    }

    #[tokio::test(start_paused = true)]
    async fn polling_cannot_keep_a_half_transferred_result_alive() {
        for image in [false, true] {
            let link = Link::new("/computer capture").unwrap();
            let (id, call) = claim(&link, "screenshot").await;
            if image {
                link.chunk(id, 0, &STANDARD.encode(b"partial")).unwrap();
            } else {
                link.complete(id, Ok("partial".into()), None, 0, true)
                    .unwrap();
            }
            tokio::time::advance(Duration::from_secs(31)).await;
            assert!(link.poll(None).is_err());
            assert!(call.await.unwrap().is_err());
            assert!(link.reply(id, Ok("late".into())).is_err());
        }
    }

    #[tokio::test]
    async fn a_full_prefix_never_becomes_a_successful_result() {
        let link = Link::new("/computer inspect").unwrap();
        let (id, call) = claim(&link, "ui_snapshot").await;
        let part = "z".repeat(8192);
        for offset in (0..TEXT_LIMIT).step_by(part.len()) {
            let result = link.complete(id, Ok(part.clone()), None, offset, true);
            if offset + part.len() == TEXT_LIMIT {
                assert_eq!(result.unwrap_err(), OVERSIZE);
            } else {
                result.unwrap();
            }
        }
        assert!(matches!(call.await.unwrap(), Err(ToolError::Failed(error)) if error == OVERSIZE));
        assert!(link.reply(id, Ok("late".into())).is_err());
    }

    #[tokio::test]
    async fn device_observation_batches_preserve_prefixes_across_links() {
        let root = tempfile::tempdir().unwrap();
        clean_observations(root.path()).unwrap();
        let slot = Slot::default();
        slot.locate_images(root.path());
        let bytes = image_fixture();
        let mut history = vec![ChatMessage::system("host"), ChatMessage::user("inspect")];
        let mut previous = Vec::new();
        for (index, expected) in [1, 2, 3, 4, 5, 6, 2, 3, 4, 5, 6, 2, 3]
            .into_iter()
            .enumerate()
        {
            let (prompt, name) = if index % 2 == 0 {
                ("/computer inspect", "screenshot")
            } else {
                ("/browser inspect", "browser_screenshot")
            };
            let link = slot.prepare(prompt).unwrap();
            assert_eq!(link.images.needs_keyframe(), matches!(index, 0 | 6 | 11));
            let (id, call) = claim(&link, name).await;
            link.chunk(id, 0, &STANDARD.encode(&bytes)).unwrap();
            link.complete(id, Ok("capture".into()), Some(&hash(&bytes)), 0, false)
                .unwrap();
            let out = call.await.unwrap().unwrap();
            link.close();
            let mut ask = ChatMessage::assistant("");
            ask.tool_calls = Some(vec![husk_llm::ToolCall {
                id: id.to_string(),
                name: name.into(),
                arguments: "{}".into(),
            }]);
            history.push(ask);
            history.push(
                ChatMessage::tool_result(id.to_string(), out.content)
                    .tool_result_with_images(out.images),
            );
            let mut request = agent_kernel::compaction::model_history(&history);
            slot.project_observations(&mut request);
            agent_kernel::compaction::fit_request(&mut request, 256_000, true, |_| false).unwrap();
            assert_eq!(request.iter().flat_map(|m| &m.images).count(), expected);
            for (age, image) in request.iter().rev().flat_map(|m| &m.images).enumerate() {
                let name = image.path.file_name().unwrap().to_str().unwrap();
                assert_eq!(slot.has_preview(name), age < KEEP_TOOL_IMAGES);
                assert_eq!(slot.preview(name).is_ok(), age < KEEP_TOOL_IMAGES);
            }
            assert_eq!(
                std::fs::read_dir(directory(root.path())).unwrap().count(),
                expected
            );
            assert_eq!(request.starts_with(&previous), !matches!(index, 6 | 11));
            assert!(request
                .iter()
                .flat_map(|m| &m.images)
                .all(|image| image.path.is_file()));
            assert_eq!(history.iter().flat_map(|m| &m.images).count(), index + 1);
            previous = request;
        }

        // Even while these files are live, a recreated session cannot replay them.
        let reopened = Slot::default();
        reopened.locate_images(root.path());
        reopened.project_observations(&mut history);
        assert!(history.iter().all(|row| row.images.is_empty()));
        let once = history.clone();
        reopened.project_observations(&mut history);
        assert_eq!(once, history);
    }

    #[test]
    fn device_observation_expiry_preserves_receipts_and_unrelated_text() {
        const CAPTURE: &str =
            "screenshot saved: .husk/attachments/shot-abc123.png\nwindow_id=\"998\"";
        const EXPIRED: &str = "[device screenshot expired]\nwindow_id=\"998\"";
        let mut current = format!(
            "操作已接受\n\n{}\nwindow_id=\"998\"",
            agent_tools_computer::screenshot::ATTACHED
        );
        expire_capture(&mut current);
        assert_eq!(current, format!("操作已接受\n\n{EXPIRED}"));
        let mut standalone = CAPTURE.to_owned();
        expire_capture(&mut standalone);
        assert_eq!(standalone, EXPIRED);

        let action = "Computer action: effect=unverified\nRequested a click.";
        let mut single = format!("{action}\n\n{CAPTURE}");
        expire_capture(&mut single);
        assert_eq!(single, format!("{action}\n\n{EXPIRED}"));

        let receipt = json!({
            "effect": "unverified", "status": "interrupted",
            "steps": [{"status": "failed", "error": CAPTURE}],
            "observation": CAPTURE.replace('/', "\\"),
        });
        let mut text = receipt.to_string();
        expire_capture(&mut text);
        let result: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(result["observation"], EXPIRED);
        assert_eq!(result["steps"], receipt["steps"]);
        assert_eq!(result["status"], "interrupted");

        let mut other = json!({"steps": [], "observation": CAPTURE}).to_string();
        let before = other.clone();
        expire_capture(&mut other);
        assert_eq!(other, before);
        for original in [
            format!("File content\n\n{CAPTURE}"),
            CAPTURE.replace("shot-abc123", "shot-holiday"),
            CAPTURE.replace(".husk/attachments/", "project/"),
        ] {
            let mut text = original.clone();
            expire_capture(&mut text);
            assert!(text.starts_with(&original));
        }
    }

    #[tokio::test]
    async fn preview_uses_the_retained_descriptor_and_expires_on_eviction() {
        let root = tempfile::tempdir().unwrap();
        clean_observations(root.path()).unwrap();
        let slot = Slot::default();
        slot.locate_images(root.path());
        let link = slot.prepare("/computer capture").unwrap();
        let bytes = image_fixture();
        let mut first = None;
        for _ in 0..=KEEP_TOOL_IMAGES {
            let (id, call) = claim(&link, "screenshot").await;
            link.chunk(id, 0, &STANDARD.encode(&bytes)).unwrap();
            link.complete(id, Ok("capture".into()), Some(&hash(&bytes)), 0, false)
                .unwrap();
            let output = call.await.unwrap().unwrap();
            let file = &output.images[0].path;
            let name = file.file_name().unwrap().to_str().unwrap();
            assert!(slot.has_preview(name));
            assert!(!slot.has_preview(file.to_str().unwrap()));
            assert!(!Slot::default().has_preview(name));
            let encoded = slot.preview(name).unwrap();
            assert_eq!(
                STANDARD.decode(&encoded).unwrap(),
                std::fs::read(file).unwrap()
            );
            assert!(Slot::default().preview(name).is_err());
            if first.is_none() {
                first = Some(name.to_owned());
                #[cfg(unix)]
                {
                    std::fs::rename(file, root.path().join("moved.png")).unwrap();
                    assert!(!slot.has_preview(name));
                    std::fs::write(file, b"replacement").unwrap();
                    assert!(!slot.has_preview(name));
                    assert!(slot.preview(name).is_err());
                    let mut result = ChatMessage::tool_result("test", "capture")
                        .tool_result_with_images(output.images.clone());
                    slot.project_observations(std::slice::from_mut(&mut result));
                    assert!(result.images.is_empty());
                }
            }
        }
        let first = first.unwrap();
        assert!(!slot.has_preview(&first));
        assert!(slot.preview(&first).is_err());
    }

    #[tokio::test]
    async fn revocation_during_image_validation_cancels_delivery_and_preview() {
        let root = tempfile::tempdir().unwrap();
        clean_observations(root.path()).unwrap();
        let slot = Slot::default();
        slot.locate_images(root.path());
        let link = slot.prepare("/computer capture").unwrap();
        let (id, call) = claim(&link, "screenshot").await;
        let bytes = image_fixture();
        link.chunk(id, 0, &STANDARD.encode(&bytes)).unwrap();
        // Pause publication after validating the bytes. Revocation must
        // still drop the waiting sender and the unpublished attachment.
        {
            let held = slot.1.files.lock().unwrap();
            let other = link.clone();
            let finish = std::thread::spawn(move || {
                other.complete(id, Ok("capture".into()), Some(&hash(&bytes)), 0, false)
            });
            let start = Instant::now();
            let dir = directory(root.path());
            while std::fs::read_dir(&dir).unwrap().next().is_none() {
                assert!(start.elapsed() < Duration::from_secs(3));
                std::thread::sleep(Duration::from_millis(5));
            }
            link.close();
            drop(held);
            assert!(finish.join().unwrap().is_err());
            assert!(slot.1.files.lock().unwrap().is_empty());
            assert!(std::fs::read_dir(dir).unwrap().next().is_none());
        }
        assert!(call.await.unwrap().is_err());
    }
}

#[test]
fn stale_images_are_cleaned_only_in_private_cache() {
    let root = tempfile::tempdir().unwrap();
    let dir = directory(root.path());
    clean_observations(root.path()).unwrap();
    let old = dir.join("husk-observation-123.png");
    let keep = dir.join("user.png");
    let outside = root.path().join("husk-observation-456.png");
    for file in [&old, &keep, &outside] {
        std::fs::write(file, b"test").unwrap();
    }
    clean_observations(root.path()).unwrap();
    assert!(!old.exists() && keep.exists() && outside.exists());
    #[cfg(unix)]
    {
        std::fs::rename(&dir, root.path().join("save")).unwrap();
        std::os::unix::fs::symlink(root.path(), &dir).unwrap();
        assert!(clean_observations(root.path()).is_err());
        assert!(outside.exists());
    }
}

/// Run the real device chunk encoder and Core validator against the isolated
/// fixture's private pipe. Staged files expire before the next frame.
#[cfg(all(test, target_os = "macos"))]
#[test]
#[ignore = "scripts/check-window-observer.py --benchmark only"]
fn measure_observation_transfer() -> anyhow::Result<()> {
    assert_eq!(std::env::var("HUSK_TEST_PANEL_APP")?, "HuskTileFixture");
    let count: usize = std::env::var("HUSK_TEST_PNG_COUNT")?.parse()?;
    assert!(matches!(count, 20 | 21));
    let root = tempfile::tempdir()?;
    clean_observations(root.path())?;
    let slot = Slot::default();
    slot.locate_images(root.path());
    let mut input = std::io::stdin().lock();
    let (mut bytes, mut wire, mut chunks, mut staged) = (0, 0, 0, 0);
    let mut samples = Vec::with_capacity(count);
    for _ in 0..count {
        let mut header = [0; 4];
        input.read_exact(&mut header)?;
        let length = u32::from_be_bytes(header) as usize;
        anyhow::ensure!(length <= LIMIT);
        let mut png = vec![0; length];
        input.read_exact(&mut png)?;
        bytes += png.len();
        let start = std::time::Instant::now();
        let mut buffer = Buffer::default();
        let digest = husk_device::Output {
            text: String::new(),
            image: Some(png),
        }
        .transfer(|offset, payload| {
            wire += payload.len();
            chunks += 1;
            buffer.push(offset, &payload)
        })
        .map_err(anyhow::Error::msg)?
        .unwrap();
        let (_, file, _) = buffer
            .finish(&digest, &slot.1)
            .map_err(anyhow::Error::msg)?;
        staged += file.as_file().metadata()?.len();
        samples.push(start.elapsed().as_micros());
    }
    samples.sort_unstable();
    let p50 = samples[count.div_ceil(2) - 1];
    let p95 = samples[(count * 95).div_ceil(100) - 1];
    println!("Husk transfer n={count} png={bytes} base64={wire} chunks={chunks} core_encodes={} staged_png={staged} p50={p50}us p95={p95}us", samples.len());
    Ok(())
}
