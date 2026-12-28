//! Screenshot frames are attached to one claimed operation. No wire path,
//! pathname lookup by the client, or data URL in a journal. Incomplete frames
//! are memory-only and die on timeout, disconnect or revocation.
use super::*;
use base64::{engine::general_purpose::STANDARD, Engine as _};
use husk_device::output::{hash, CHUNK, LIMIT, OVERSIZE, TEXT_LIMIT};
use husk_llm::types::ImageRef;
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
}

fn directory(data: &Path) -> std::path::PathBuf {
    data.join("device-observations")
}

/// Call only after obtaining exclusive profile ownership. Old frames have no
/// live consumer after restart. Never follow a link or remove arbitrary files.
pub fn clean_observations(data: &Path) -> anyhow::Result<()> {
    let dir = directory(data);
    husk_private_fs::private_dir(&dir)?;
    for item in std::fs::read_dir(&dir)? {
        let item = item?;
        if item
            .file_name()
            .to_str()
            .is_some_and(|s| s.starts_with("husk-observation-") && s.ends_with(".png"))
            && item.file_type()?.is_file()
        {
            std::fs::remove_file(item.path())?;
        }
    }
    Ok(())
}

impl Slot {
    // Only the already-open descriptor retained by this session can supply
    // bytes. Never interpret a webview argument as a filesystem path.
    pub(crate) fn preview(&self, name: &str) -> Result<String, String> {
        const EXPIRED: &str = "截图已过期或不属于当前会话";
        let mut bytes = Vec::new();
        {
            let mut files = self.1.files.lock().map_err(|_| EXPIRED)?;
            let file = files
                .iter_mut()
                .find(|f| f.path().file_name().and_then(|s| s.to_str()) == Some(name))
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
}

impl Images {
    fn stage(&self, data: &[u8]) -> Result<(ImageRef, tempfile::NamedTempFile), String> {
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
        Ok((image, file))
    }
}

#[derive(Debug, Default)]
pub(super) struct Buffer {
    text: String,
    data: Vec<u8>,
    started: Option<Instant>,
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
        if self.data.len() != offset || encoded.is_empty() || encoded.len() > CHUNK.div_ceil(3) * 4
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
    fn finish(
        &self,
        expected: &str,
        images: &Images,
    ) -> Result<(ImageRef, tempfile::NamedTempFile), String> {
        self.check()?;
        if hash(&self.data) != expected {
            return Err("截图校验失败".into());
        }
        images.stage(&self.data)
    }
}

impl Link {
    pub(crate) fn chunk(&self, id: u64, offset: usize, data: &str) -> Result<(), String> {
        let mut pending = self.pending.lock().unwrap();
        let p = pending
            .as_mut()
            .filter(|p| p.claimed && p.request["request"] == id && !p.reply.is_closed())
            .ok_or("设备操作已过期")?;
        let can_capture = match p.request["name"].as_str() {
            Some("screenshot" | "browser_screenshot") => true,
            Some("computer" | "browser_act") => p.request["args"]["observe"] == "screenshot",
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
        let mut staged = None;
        let result = result.and_then(|mut text| {
            buffer.check()?;
            if offset + text.len() > TEXT_LIMIT {
                return Err(OVERSIZE.into());
            }
            if offset > 0 {
                buffer.text.push_str(&text);
                text = std::mem::take(&mut buffer.text);
            }
            let mut out = ToolResult::text(text);
            if let Some(hash) = digest {
                let (image, file) = buffer.finish(hash, &self.images)?;
                out.images.push(image);
                staged = Some(file);
                out.ui_type = Some("screenshot");
            } else if !buffer.data.is_empty() {
                return Err("截图未完整传输".into());
            }
            Ok(out)
        });
        let invalid = digest.is_some() && result.is_err();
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
        p.reply.send(result).map_err(|_| "设备任务已结束")?;
        if let Some((mut files, file)) = cache {
            files.push_back(file);
            while files.len() > agent_kernel::compaction::KEEP_TOOL_IMAGES.max(1) {
                files.pop_front();
            }
        }
        if invalid {
            return Err("无效截图已丢弃".into());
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
    async fn preview_uses_the_retained_descriptor_and_expires_on_eviction() {
        let root = tempfile::tempdir().unwrap();
        clean_observations(root.path()).unwrap();
        let slot = Slot::default();
        slot.locate_images(root.path());
        let link = slot.prepare("/computer capture").unwrap();
        let bytes = image_fixture();
        let mut first = None;
        for _ in 0..=agent_kernel::compaction::KEEP_TOOL_IMAGES.max(1) {
            let (id, call) = claim(&link, "screenshot").await;
            link.chunk(id, 0, &STANDARD.encode(&bytes)).unwrap();
            link.complete(id, Ok("capture".into()), Some(&hash(&bytes)), 0, false)
                .unwrap();
            let output = call.await.unwrap().unwrap();
            let file = &output.images[0].path;
            let name = file.file_name().unwrap().to_str().unwrap();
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
                    std::fs::write(file, b"replacement").unwrap();
                    assert_eq!(slot.preview(name).unwrap(), encoded);
                }
            }
        }
        assert!(slot.preview(&first.unwrap()).is_err());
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
