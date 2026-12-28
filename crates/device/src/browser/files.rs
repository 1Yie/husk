use super::*;
use base64::{engine::general_purpose::STANDARD, Engine};
use std::io::Write;

fn stage(root: &Path, ext: &str) -> Result<(PathBuf, tempfile::NamedTempFile), String> {
    let ws = root
        .canonicalize()
        .map_err(|_| "Workspace directory is unavailable")?;
    let dir = ws
        .join(crate::profile::workspace_dir_name())
        .join("attachments");
    for p in [ws.join(crate::profile::workspace_dir_name()), dir.clone()] {
        if p.is_symlink() {
            return Err("Attachment directory cannot be a symlink".into());
        }
        if !p.exists() {
            std::fs::create_dir(&p).map_err(|_| "Could not create the attachment directory")?
        }
        #[cfg(windows)]
        husk_private_fs::windows::check_path(&p).map_err(|_| "Redirected attachment directory")?;
    }
    if !dir.canonicalize().is_ok_and(|d| d.starts_with(&ws)) {
        return Err("Attachment path is outside the workspace".into());
    }
    // Match Husk's attachment staging convention without following an
    // existing .gitignore link or overwriting workspace preferences.
    let gitignore = ws
        .join(crate::profile::workspace_dir_name())
        .join(".gitignore");
    if !gitignore.is_symlink() {
        if let Ok(mut ignore) = std::fs::File::create_new(&gitignore) {
            let _ = ignore.write_all(b"*\n");
        }
    }
    let file = tempfile::Builder::new()
        .prefix("browser-")
        .suffix(ext)
        .tempfile_in(dir)
        .map_err(|_| "Could not create the attachment")?;
    Ok((ws, file))
}
fn keep(file: tempfile::NamedTempFile) -> Result<PathBuf, String> {
    file.keep()
        .map(|(_, path)| path)
        .map_err(|_| "Could not save the attachment".into())
}
pub(super) fn image(root: &Path, item: &Value, rect: Option<&Value>) -> Result<PathBuf, String> {
    let data = item["data"]
        .as_str()
        .filter(|s| s.len() < 16 * 1024 * 1024)
        .ok_or("Screenshot too large")?;
    let bytes = STANDARD.decode(data).map_err(|_| "Invalid image data")?;
    if !bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Err("Expected a PNG screenshot".into());
    }
    let (_ws, mut file) = stage(root, ".png")?;
    if let Some(rect) = rect {
        let [x, y, right, bottom]: [f64; 4] =
            serde_json::from_value(rect.clone()).map_err(|_| "Invalid screenshot bounds")?;
        if x < 0. || y < 0. || right > 1. || bottom > 1. || x >= right || y >= bottom {
            return Err("Invalid screenshot bounds".into());
        }
        let image = image::load_from_memory_with_format(&bytes, image::ImageFormat::Png)
            .map_err(|_| "Could not read the screenshot")?;
        let w = image.width() as f64;
        let h = image.height() as f64;
        let left = (x * w).floor() as u32;
        let top = (y * h).floor() as u32;
        let crop = image.crop_imm(
            left,
            top,
            (right * w).ceil() as u32 - left,
            (bottom * h).ceil() as u32 - top,
        );
        crop.write_to(file.as_file_mut(), image::ImageFormat::Png)
            .map_err(|_| "Could not save the element screenshot")?;
    } else {
        file.write_all(&bytes)
            .map_err(|_| "Could not write the screenshot")?;
    }
    keep(file)
}
const MAX: usize = 4 * 1024 * 1024;
pub(super) fn download(root: &Path, encoded: &str) -> Result<ToolResult, String> {
    if encoded.len() > MAX.div_ceil(3) * 4 {
        return Err("Download exceeds 4 MiB".into());
    }
    let bytes = STANDARD
        .decode(encoded)
        .map_err(|_| "Invalid download data")?;
    if bytes.len() > MAX {
        return Err("Download exceeds 4 MiB".into());
    }
    let (ws, mut file) = stage(root, ".bin")?;
    file.write_all(&bytes)
        .map_err(|_| "Could not write the download")?;
    let saved = keep(file)?;
    let rel = saved
        .strip_prefix(&ws)
        .or_else(|_| saved.strip_prefix(root))
        .map_err(|_| "Workspace changed")?;
    Ok(ToolResult::text(
        json!({"path": rel, "size": bytes.len()}).to_string(),
    ))
}
pub(super) fn upload(root: &Path, name: &str) -> Result<String, String> {
    use std::io::Read;
    if name.is_empty()
        || name.starts_with('.')
        || name.len() > 255
        || name.contains(['/', '\\', ':'])
        || name.chars().any(char::is_control)
    {
        return Err("Invalid attachment name".into());
    }
    let ws = root
        .canonicalize()
        .map_err(|_| "Expected an attachment from the current workspace")?;
    let file = crate::profile::workspace_read_dirs(
        &ws,
        crate::profile::workspace_dir_name(),
        "attachments",
    )
    .into_iter()
    .map(|dir| dir.join(name))
    .find(|path| path.symlink_metadata().is_ok())
    .ok_or("Expected an attachment from the current workspace")?;
    if file.is_symlink() || !file.is_file() || file.canonicalize().ok().as_ref() != Some(&file) {
        return Err("Expected an attachment from the current workspace".into());
    }
    let mut bytes = Vec::new();
    husk_private_fs::read_file(&file)
        .map_err(|_| "Invalid or shared attachment")?
        .take(MAX as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "Could not read the attachment")?;
    if bytes.len() > MAX {
        return Err("Attachment exceeds 4 MiB".into());
    }
    Ok(STANDARD.encode(bytes))
}
