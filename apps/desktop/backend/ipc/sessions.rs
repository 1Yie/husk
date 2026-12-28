//! Native file pickers, clipboard, notifications and shell integration.
//! Stateful session operations are addressed to the current daemon window.
use base64::Engine as _;
use tauri::{Manager, State};

use crate::kernel::KernelState;
pub(super) use husk_ipc::command::workspace_paths_match;
#[tauri::command]
pub async fn agent_session(
    window: tauri::Webview,
    app: tauri::AppHandle,
    state: State<'_, KernelState>,
    op: String,
    id: Option<i64>,
    path: Option<String>,
    payload: Option<serde_json::Value>,
) -> Result<serde_json::Value, String> {
    super::local_application(&window)?;
    if op.starts_with("upgrade_") {
        return Err("Only the native installer can drain the core".into());
    }
    let kernel = state.inner().0.clone();
    #[cfg(target_os = "macos")]
    if op == "notification_permission" {
        return Ok(serde_json::json!(
            super::macos_notifications::permission().await
        ));
    }
    #[cfg(target_os = "macos")]
    if op == "dismiss_notification" {
        let key = payload
            .as_ref()
            .and_then(|v| v["key"].as_str())
            .ok_or("missing notification key")?;
        super::macos_notifications::dismiss(key);
        return Ok(serde_json::Value::Null);
    }
    tauri::async_runtime::spawn_blocking(move || {
        agent_session_inner(app, kernel, op, id, path, payload)
    })
    .await
    .map_err(|e| e.to_string())?
}

fn agent_session_inner(
    app: tauri::AppHandle,
    state: std::sync::Arc<husk_ipc::window::Window>,
    op: String,
    id: Option<i64>,
    path: Option<String>,
    payload: Option<serde_json::Value>,
) -> Result<serde_json::Value, String> {
    if op == "resume_core" {
        state.set_stopped(false);
        return Ok(serde_json::Value::Null);
    }
    if op == "save_download" {
        return save_download(&app, payload);
    }
    if op == "pick_attachments" {
        let kind = payload
            .as_ref()
            .and_then(|p| p.get("kind"))
            .and_then(|v| v.as_str())
            .unwrap_or("any")
            .to_string();
        let picked = dialog_on_main(&app, move || {
            let mut dlg = rfd::FileDialog::new().set_title("添加附件");
            dlg = match kind.as_str() {
                "image" => dlg.add_filter("图片", &["png", "jpg", "jpeg", "gif", "webp", "bmp"]),
                "text" => dlg.add_filter(
                    "文本",
                    &[
                        "txt", "md", "markdown", "json", "yaml", "yml", "toml", "xml", "svg",
                        "csv", "log", "rs", "ts", "tsx", "js", "jsx", "py", "go", "java", "c",
                        "cc", "cpp", "h", "hpp", "css", "html", "sh", "sql", "ini", "conf", "env",
                    ],
                ),
                _ => dlg,
            };
            dlg.pick_files().unwrap_or_default()
        })
        .unwrap_or_default();
        return Ok(serde_json::json!(picked
            .iter()
            .map(|p: &std::path::PathBuf| p.to_string_lossy().to_string())
            .collect::<Vec<_>>()));
    }
    // Desktop notifications are an OS/D-Bus round-trip with nothing to do with
    // kernel state — deliver them without waiting on the manager lock.
    if op == "notify" {
        return notify_desktop(&app, payload);
    }
    // Cue tones are played by the shell for the same reason, and one more: the
    // webview's audio goes quiet exactly when the window is hidden, which is
    // when the cue matters most. `play` hands off to its own thread, so the
    // reply never waits for the tone.
    if op == "play_cue" {
        if let Some(cue) = payload
            .as_ref()
            .and_then(|p| p.get("cue"))
            .and_then(|v| v.as_str())
            .and_then(super::cue::Cue::parse)
        {
            super::cue::play(cue);
        }
        return Ok(serde_json::json!({ "ok": true }));
    }
    if op == "peek_notification_click" {
        let clicks = NOTIFICATION_CLICKS.lock().map_err(|e| e.to_string())?;
        return serde_json::to_value(clicks.front()).map_err(|e| e.to_string());
    }
    if op == "ack_notification_click" {
        let id = payload
            .as_ref()
            .and_then(|p| p.get("id"))
            .and_then(|id| id.as_u64())
            .ok_or("ack_notification_click needs an id")?;
        let mut clicks = NOTIFICATION_CLICKS.lock().map_err(|e| e.to_string())?;
        if clicks.front().is_some_and(|click| click.id == id) {
            clicks.pop_front();
        }
        return Ok(serde_json::Value::Null);
    }
    if op == "open_workspace_share" {
        let address = payload
            .as_ref()
            .and_then(|p| p.get("address")?.as_str())
            .ok_or("请填写共享地址")?;
        super::workspace_source::open_share(address)?;
        return Ok(serde_json::Value::Null);
    }
    // Choosing a directory must not activate it before the form is submitted.
    if matches!(op.as_str(), "pick_workspace_dir" | "prepare_workspace_dir") {
        let source: super::workspace_source::Source = match payload {
            Some(data) => serde_json::from_value(data).map_err(|e| e.to_string())?,
            None => Default::default(),
        };
        let path = if op == "prepare_workspace_dir" {
            let target = std::path::PathBuf::from(path.ok_or("请选择本地文件夹")?);
            source.prepare(&target)?
        } else {
            let picker = source.picker();
            let Some(target) = dialog_on_main(&app, move || picker.pick_folder()).flatten() else {
                return Ok(serde_json::Value::Null);
            };
            if let Some(destination) = source.select(target.clone())? {
                return Ok(serde_json::json!(destination));
            }
            target
        };
        return state.session("workspace_setup", None, path.to_str(), None);
    }
    // Artifact actions for the office dock — open / reveal / save-as on a
    // workspace-relative path (or an absolute path inside a granted linked
    // root) the session produced. `..` and ungranted escapes are refused.
    if op == "open_path" || op == "reveal_path" {
        let target: std::path::PathBuf = serde_json::from_value(state.session(
            "artifact_source",
            id,
            path.as_deref(),
            payload,
        )?)
        .map_err(|e| e.to_string())?;
        if op == "reveal_path" {
            // macOS has a real "reveal" — elsewhere the parent dir opens.
            #[cfg(target_os = "macos")]
            std::process::Command::new("open")
                .args(["-R"])
                .arg(&target)
                .spawn()
                .map_err(|e| format!("无法打开文件夹：{e}"))?;
            #[cfg(target_os = "linux")]
            {
                let dir = target.parent().unwrap_or(target.as_path()).to_path_buf();
                std::process::Command::new("xdg-open")
                    .arg(&dir)
                    .spawn()
                    .map_err(|e| format!("无法打开文件夹：{e}"))?;
            }
            #[cfg(target_os = "windows")]
            std::process::Command::new("explorer")
                .arg("/select,")
                .arg(&target)
                .spawn()
                .map_err(|e| format!("无法打开文件夹：{e}"))?;
        } else {
            #[cfg(target_os = "macos")]
            std::process::Command::new("open")
                .arg(&target)
                .spawn()
                .map_err(|e| format!("无法打开文件：{e}"))?;
            #[cfg(target_os = "linux")]
            std::process::Command::new("xdg-open")
                .arg(&target)
                .spawn()
                .map_err(|e| format!("无法打开文件：{e}"))?;
            #[cfg(target_os = "windows")]
            // Never pass paths through `cmd /C start`: shell metacharacters
            // (`&`, `|`, `^`, `%`) in document filenames would be interpreted.
            std::process::Command::new("explorer")
                .arg(&target)
                .spawn()
                .map_err(|e| format!("无法打开文件：{e}"))?;
        }
        return Ok(serde_json::json!({ "success": true }));
    }
    // Save-as is a modal dialog → runs through `dialog_on_main`, kernel
    // mutex dropped between the root read and the copy (see the header).
    //「导出记录」— render the transcript under the lock, then release it
    // before the save dialog (same rule as `save_artifact`: never hold the
    // kernel mutex across a main-thread dialog).
    if op == "export" {
        let data = state.session("export", id, path.as_deref(), None)?;
        let title = data["title"].as_str().ok_or("Missing title")?.to_owned();
        let markdown = data["markdown"].as_str().ok_or("Missing transcript")?;
        let name = format!("{}.md", export_file_stem(&title));
        let Some(target) = dialog_on_main(&app, move || {
            rfd::FileDialog::new()
                .set_title("导出会话记录")
                .set_file_name(&name)
                .add_filter("Markdown", &["md"])
                .save_file()
        })
        .flatten() else {
            return Ok(serde_json::json!({ "saved": false }));
        };
        std::fs::write(&target, markdown).map_err(|e| format!("export: {e}"))?;
        return Ok(serde_json::json!({
            "saved": true,
            "path": target.to_string_lossy(),
        }));
    }
    if op == "save_artifact" {
        let src: std::path::PathBuf = serde_json::from_value(state.session(
            "artifact_source",
            id,
            path.as_deref(),
            payload,
        )?)
        .map_err(|e| e.to_string())?;
        let name = src
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| "artifact".into());
        let Some(target) = dialog_on_main(&app, move || {
            rfd::FileDialog::new()
                .set_title("另存为")
                .set_file_name(&name)
                .save_file()
        })
        .flatten() else {
            return Ok(serde_json::json!({ "saved": false }));
        };
        std::fs::copy(&src, &target).map_err(|e| format!("save_artifact: {e}"))?;
        return Ok(serde_json::json!({
            "saved": true,
            "path": target.to_string_lossy(),
        }));
    }
    if op == "pick_link_dir" {
        let picked = dialog_on_main(&app, || {
            rfd::FileDialog::new()
                .set_title("关联工作区目录")
                .pick_folder()
        })
        .flatten();
        return Ok(picked
            .map(|p| serde_json::json!(p.to_string_lossy()))
            .unwrap_or(serde_json::Value::Null));
    }
    match op.as_str() {
        "read_attachment" => {
            let root = state.root()?;
            let p = payload
                .as_ref()
                .and_then(|p| p.get("path"))
                .and_then(|v| v.as_str())
                .ok_or("read_attachment needs path")?;
            let read_only = payload
                .as_ref()
                .and_then(|p| p.get("read_only"))
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            return read_attachment_payload(p, &root, read_only);
        }
        "attach_bytes" => {
            let root = state.root()?;
            return stage_clipboard_payload(payload.as_ref(), &root);
        }
        "open_url" => {
            // Open an external link in the system browser — used by the
            // settings About pane (repo / issues / releases). http(s) only.
            let url = payload
                .and_then(|p| p.get("url").and_then(|v| v.as_str()).map(|s| s.to_string()))
                .ok_or("open_url needs a url")?;
            let url = http_endpoint(&url)?.to_string();
            #[cfg(target_os = "macos")]
            let _ = std::process::Command::new("open").arg(&url).spawn();
            #[cfg(target_os = "linux")]
            let _ = std::process::Command::new("xdg-open").arg(&url).spawn();
            #[cfg(target_os = "windows")]
            let _ = std::process::Command::new("rundll32.exe")
                .args(["url.dll,FileProtocolHandler", &url])
                .spawn();
            Ok(serde_json::json!({ "success": true }))
        }
        "open_config" => {
            // The core chooses TOML vs legacy JSON and the actual profile,
            // including when this development client is attached to stable.
            let path: std::path::PathBuf =
                serde_json::from_value(state.session("config_path", None, None, None)?)
                    .map_err(|e| e.to_string())?;
            if !path.is_absolute()
                || !matches!(
                    path.file_name().and_then(|n| n.to_str()),
                    Some("config.toml" | "config.json")
                )
            {
                return Err("无效的模型配置路径".into());
            }
            if !path.symlink_metadata().is_ok_and(|m| m.is_file()) {
                return Err("尚未创建模型配置文件，或配置路径不可用".into());
            }
            #[cfg(target_os = "macos")]
            let opener = "open";
            #[cfg(target_os = "linux")]
            let opener = "xdg-open";
            #[cfg(target_os = "windows")]
            let opener = "explorer";
            std::process::Command::new(opener)
                .arg(&path)
                .spawn()
                .map_err(|e| format!("无法打开模型配置文件：{e}"))?;
            Ok(serde_json::json!({"path":path}))
        }
        "get_dev_config" => {
            let dev = crate::dev_config::DevConfig::load(&crate::kernel::app_paths().config_dir)
                .map_err(|e| format!("load dev config: {e}"))?;
            Ok(serde_json::to_value(&dev).map_err(|e| e.to_string())?)
        }
        "save_dev_config" => {
            let Some(val) = payload else {
                return Err("save_dev_config requires payload".into());
            };
            let dev: crate::dev_config::DevConfig =
                serde_json::from_value(val).map_err(|e| format!("dev config: {e}"))?;
            // Validate enum-ish fields so a typo'd renderer can't silently
            // fall back to the default.
            if let Some(r) = dev.renderer.as_deref() {
                if !matches!(r, "x11" | "wayland") {
                    return Err(format!(
                        "dev.renderer must be \"x11\" or \"wayland\", got {r:?}"
                    ));
                }
            }
            crate::dev_config::DevConfig::save(&crate::kernel::app_paths().config_dir, &dev)
                .map_err(|e| format!("save dev config: {e}"))?;
            Ok(serde_json::json!({ "success": true }))
        }
        _ => state.session(&op, id, path.as_deref(), payload),
    }
}
/// Hard size cap for staged attachments and images (20 MiB — matches
/// `ImageRef::MAX_IMAGE_BYTES` so staging and wire framing never disagree).
const MAX_ATTACHMENT_BYTES: usize = 20 * 1024 * 1024;
/// Target PNG byte budget (~3.43 MiB raw → ~4.58 MiB base64) so oversized
/// screenshots fit comfortably under Anthropic's 5 MiB base64 image limit.
const TARGET_PNG_BYTES: usize = 3_600_000;
/// Maximum edge length for auto-downscaled clipboard / oversized PNG images.
const MAX_PNG_DIM: u32 = 2048;

/// Create the selected profile's attachment directory without following
/// links at either directory or at its ignore file.
fn ensure_attachments_dir(workspace_root: &std::path::Path) -> Result<std::path::PathBuf, String> {
    use std::io::Write as _;
    let ws_canon = workspace_root
        .canonicalize()
        .map_err(|_| "工作区目录不可用".to_string())?;
    let husk_dir = ws_canon.join(husk_device::profile::workspace_dir_name());
    let dir = husk_dir.join("attachments");
    for p in [&husk_dir, &dir] {
        if p.symlink_metadata()
            .map(|m| m.file_type().is_symlink())
            .unwrap_or(false)
        {
            return Err("附件目录不能是符号链接".into());
        }
        if !p.exists() {
            std::fs::create_dir(p).map_err(|e| format!("无法创建附件目录：{e}"))?;
        }
        #[cfg(windows)]
        husk_ipc::windows::check_path(p).map_err(|_| "附件目录不可重定向".to_string())?;
    }
    let dir_canon = dir
        .canonicalize()
        .map_err(|e| format!("附件目录不可用：{e}"))?;
    if !dir_canon.starts_with(&ws_canon) {
        return Err("附件目录超出工作区范围".into());
    }
    let gitignore = husk_dir.join(".gitignore");
    if !gitignore
        .symlink_metadata()
        .map(|m| m.file_type().is_symlink())
        .unwrap_or(false)
    {
        if let Ok(mut f) = std::fs::File::create_new(&gitignore) {
            let _ = f.write_all(b"*\n");
        }
    }
    Ok(dir_canon)
}

/// Sanitize an untrusted attachment filename into safe `(stem, dot_ext)` pieces:
/// strips path separators, quotes, control chars and caps lengths so staged
/// filenames never break filesystem limits or `<attached-* path="…">` markers.
fn sanitize_attachment_filename(name: &str) -> (String, String) {
    let as_path = std::path::Path::new(name);
    let raw_stem = as_path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let stem: String = raw_stem
        .chars()
        .map(|c| {
            if c.is_control() || "/\\:*?\"<>|".contains(c) {
                '_'
            } else {
                c
            }
        })
        .take(64)
        .collect();
    let stem = stem.trim().trim_matches('.').to_string();
    let stem = if stem.is_empty() { "file".into() } else { stem };
    let ext = as_path
        .extension()
        .map(|e| {
            e.to_string_lossy()
                .chars()
                .filter(|c| c.is_ascii_alphanumeric())
                .take(16)
                .collect::<String>()
        })
        .filter(|e| !e.is_empty())
        .map(|e| format!(".{e}"))
        .unwrap_or_default();
    (stem, ext)
}

/// Downscale an oversized PNG so it fits within [`TARGET_PNG_BYTES`] (keeping
/// base64 under Anthropic's 5 MiB wire cap). Non-PNG or small inputs pass
/// through unchanged.
fn shrink_png_if_needed(bytes: &[u8]) -> std::borrow::Cow<'_, [u8]> {
    if bytes.len() <= TARGET_PNG_BYTES || !bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return std::borrow::Cow::Borrowed(bytes);
    }
    let Ok(mut img) = image::load_from_memory_with_format(bytes, image::ImageFormat::Png) else {
        return std::borrow::Cow::Borrowed(bytes);
    };
    let mut best: Option<Vec<u8>> = None;
    for max_dim in [MAX_PNG_DIM, 1536, 1280, 1024, 768] {
        if img.width() > max_dim || img.height() > max_dim {
            img = img.resize(max_dim, max_dim, image::imageops::FilterType::Triangle);
        } else if best.is_some() {
            let nw = (img.width() * 3 / 4).max(1);
            let nh = (img.height() * 3 / 4).max(1);
            img = img.resize(nw, nh, image::imageops::FilterType::Triangle);
        }
        let mut buf = Vec::new();
        if img
            .write_to(&mut std::io::Cursor::new(&mut buf), image::ImageFormat::Png)
            .is_ok()
        {
            let fits = buf.len() <= TARGET_PNG_BYTES;
            if best.as_ref().is_none_or(|prev| buf.len() < prev.len()) {
                best = Some(buf);
            }
            if fits {
                break;
            }
        }
    }
    match best {
        Some(smaller) if smaller.len() < bytes.len() => std::borrow::Cow::Owned(smaller),
        _ => std::borrow::Cow::Borrowed(bytes),
    }
}

/// Read one attachment path. When `read_only` is true (e.g. historical message
/// thumbnail replay), external paths are strictly refused and nothing is ever
/// staged into the workspace.
fn read_attachment_payload(
    p: &str,
    workspace_root: &std::path::Path,
    read_only: bool,
) -> Result<serde_json::Value, String> {
    let source = std::path::PathBuf::from(p);
    let name = source
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| p.to_string());
    let path = if read_only {
        let ws_canon = workspace_root
            .canonicalize()
            .map_err(|_| "工作区目录不可用".to_string())?;
        let canon = source
            .canonicalize()
            .map_err(|e| format!("无法读取附件：{e}"))?;
        if !canon.starts_with(&ws_canon) || !canon.is_file() {
            return Err("附件不在当前工作区内".into());
        }
        canon
    } else {
        stage_attachment(&source, workspace_root)?
    };
    describe_attachment(&path, name)
}

/// Stage a user-picked attachment into the profile's attachment directory —
/// the sandbox's rw mounts are the workspace + a per-run tmp dir, so a
/// path outside the workspace is invisible to `read`/`bash`. The staged
/// copy lands inside the mount AND survives restart (session replay and
/// later turns can still resolve it). In-workspace files pass through
/// unchanged (checked via canonicalized paths, never lexical `starts_with`).
fn stage_attachment(
    source: &std::path::Path,
    workspace_root: &std::path::Path,
) -> Result<std::path::PathBuf, String> {
    use std::io::Read as _;
    let canon_src = source
        .canonicalize()
        .map_err(|e| format!("无法读取文件 {}：{e}", source.display()))?;
    let meta = std::fs::metadata(&canon_src)
        .map_err(|e| format!("无法读取文件 {}：{e}", source.display()))?;
    if !meta.is_file() {
        return Err("只能附加普通文件".into());
    }
    let ws_canon = workspace_root
        .canonicalize()
        .map_err(|_| "工作区目录不可用".to_string())?;
    if canon_src.starts_with(&ws_canon) {
        return Ok(canon_src);
    }
    if meta.len() as usize > MAX_ATTACHMENT_BYTES {
        return Err(format!(
            "文件过大（{} MB，上限 {} MB）",
            meta.len().div_ceil(1024 * 1024),
            MAX_ATTACHMENT_BYTES / (1024 * 1024)
        ));
    }
    let mut bytes = Vec::with_capacity((meta.len() as usize).min(MAX_ATTACHMENT_BYTES));
    std::fs::File::open(&canon_src)
        .map_err(|e| format!("无法打开文件：{e}"))?
        .take((MAX_ATTACHMENT_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("无法读取文件：{e}"))?;
    if bytes.len() > MAX_ATTACHMENT_BYTES {
        return Err(format!(
            "文件过大（上限 {} MB）",
            MAX_ATTACHMENT_BYTES / (1024 * 1024)
        ));
    }
    let name = source
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "file".into());
    stage_bytes(&bytes, &name, workspace_root)
}

/// Stage raw bytes (a picked file's contents, or a clipboard paste) under
/// the profile's attachment directory and return the staged path.
///
/// Content-hash name — re-pasting the same image is idempotent, and two
/// different files sharing a filename never collide.
fn stage_bytes(
    bytes: &[u8],
    name: &str,
    workspace_root: &std::path::Path,
) -> Result<std::path::PathBuf, String> {
    if bytes.len() > MAX_ATTACHMENT_BYTES {
        return Err(format!(
            "附件过大（{} MB，上限 {} MB）",
            bytes.len().div_ceil(1024 * 1024),
            MAX_ATTACHMENT_BYTES / (1024 * 1024)
        ));
    }
    let dir = ensure_attachments_dir(workspace_root)?;
    let normalized = shrink_png_if_needed(bytes);
    let data = normalized.as_ref();
    if data.len() > MAX_ATTACHMENT_BYTES {
        return Err(format!(
            "附件过大（{} MB，上限 {} MB）",
            data.len().div_ceil(1024 * 1024),
            MAX_ATTACHMENT_BYTES / (1024 * 1024)
        ));
    }
    let hash = xxhash_rust::xxh3::xxh3_64(data);
    let (stem, ext) = sanitize_attachment_filename(name);
    let staged = dir.join(husk_device::profile::staged_name(&stem, hash, &ext));
    // A pre-existing project can contain a matching filename or a dangling
    // link. Publish only a complete new file and never overwrite either.
    use std::io::{Read as _, Write as _};
    if !staged.exists() {
        let mut tmp =
            tempfile::NamedTempFile::new_in(&dir).map_err(|e| format!("无法保存附件：{e}"))?;
        tmp.write_all(data)
            .map_err(|e| format!("无法保存附件：{e}"))?;
        match tmp.persist_noclobber(&staged) {
            Ok(_) => return Ok(staged),
            Err(e) if e.error.kind() == std::io::ErrorKind::AlreadyExists => (),
            Err(e) => return Err(format!("无法保存附件：{e}")),
        }
    }
    let mut existing = Vec::new();
    husk_ipc::managed::read_file(&staged)
        .map_err(|_| "无法安全读取同名附件")?
        .take(data.len() as u64 + 1)
        .read_to_end(&mut existing)
        .map_err(|e| format!("无法读取同名附件：{e}"))?;
    if existing != data {
        return Err("同名附件已存在且内容不同".into());
    }
    Ok(staged)
}

/// Stage a PNG read from the *system* clipboard (see `paste_clipboard`) and
/// describe it as a chip — the Rust-side twin of the `attach_bytes` op, so a
/// Ctrl+V image and a pasted blob land in the same list.
pub(crate) fn stage_clipboard_image(
    png: &[u8],
    workspace_root: &std::path::Path,
) -> Result<serde_json::Value, String> {
    if png.is_empty() {
        return Err("剪贴板图片为空".into());
    }
    let path = stage_bytes(png, "clipboard.png", workspace_root)?;
    describe_attachment(&path, "clipboard.png".into())
}

/// Stage raw bytes received from a native macOS image drag (e.g. Chrome/Safari
/// `<img>`, Preview, WeChat, or transcoded TIFF/HEIC promise) using the exact
/// same attachment pipeline, size cap, and thumbnail format as clipboard paste.
#[cfg(target_os = "macos")]
pub(crate) fn stage_dropped_bytes(
    bytes: &[u8],
    name: &str,
    workspace_root: &std::path::Path,
) -> Result<serde_json::Value, String> {
    if bytes.is_empty() {
        return Err("拖入的图片为空".into());
    }
    let path = stage_bytes(bytes, name, workspace_root)?;
    describe_attachment(&path, name.to_string())
}

/// Stage a local file delivered asynchronously by an `NSFilePromiseReceiver`
/// (e.g. macOS Screenshot HUD or Photos) into the profile's attachment directory.
#[cfg(target_os = "macos")]
pub(crate) fn stage_dropped_file(
    source: &std::path::Path,
    workspace_root: &std::path::Path,
) -> Result<serde_json::Value, String> {
    let p = source.to_string_lossy();
    read_attachment_payload(&p, workspace_root, false)
}

/// RGBA8 → PNG. Needed because the clipboard hands over raw pixels while every
/// provider (and `ImageRef`) speaks a real image format. Downscales oversized
/// screenshots (> [`MAX_PNG_DIM`]) before encoding so Retina captures fit
/// comfortably within provider size caps.
pub(crate) fn encode_png(rgba: &[u8], width: u32, height: u32) -> Result<Vec<u8>, String> {
    let expected = (width as usize)
        .checked_mul(height as usize)
        .and_then(|n| n.checked_mul(4))
        .ok_or_else(|| "png encode: dimensions overflow".to_string())?;
    if rgba.len() != expected {
        return Err(format!(
            "png encode: rgba buffer length {} != expected {}",
            rgba.len(),
            expected
        ));
    }
    if width > MAX_PNG_DIM || height > MAX_PNG_DIM {
        if let Some(buf) = image::RgbaImage::from_raw(width, height, rgba.to_vec()) {
            let resized = image::DynamicImage::ImageRgba8(buf).resize(
                MAX_PNG_DIM,
                MAX_PNG_DIM,
                image::imageops::FilterType::Triangle,
            );
            let mut out = Vec::new();
            resized
                .write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
                .map_err(|e| format!("png encode: {e}"))?;
            return Ok(shrink_png_if_needed(&out).into_owned());
        }
    }
    let mut out = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut out, width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder
            .write_header()
            .map_err(|e| format!("png encode: {e}"))?;
        writer
            .write_image_data(rgba)
            .map_err(|e| format!("png encode: {e}"))?;
    }
    Ok(shrink_png_if_needed(&out).into_owned())
}

/// The chip payload for one staged file — the single shape both
/// `read_attachment` (picked path) and `attach_bytes` (clipboard paste)
/// return, so the frontend keeps one `Attachment` list.
/// `attach_bytes` body — split out of the command match so the wire contract
/// (`name` / `mime` / base64 `data`) stays unit-testable without Tauri state.
fn stage_clipboard_payload(
    payload: Option<&serde_json::Value>,
    workspace_root: &std::path::Path,
) -> Result<serde_json::Value, String> {
    let p = payload.ok_or("attach_bytes needs a payload")?;
    let mut name = p
        .get("name")
        .and_then(|v| v.as_str())
        .unwrap_or("clipboard")
        .to_string();
    // A nameless clipboard blob (WebKit hands over `image/png` with an empty
    // name in some paste paths) must still land with an extension — the image
    // detection downstream is extension-based, and a bare `clipboard` file
    // would be treated as opaque binary instead of an image.
    if std::path::Path::new(&name).extension().is_none() {
        if let Some(ext) = p.get("mime").and_then(|v| v.as_str()).and_then(mime_ext) {
            name = format!("{name}.{ext}");
        }
    }
    let data = p
        .get("data")
        .and_then(|v| v.as_str())
        .ok_or("attach_bytes needs data")?;
    // Pre-check encoded length before allocating decode buffer.
    if data.len() > MAX_ATTACHMENT_BYTES.div_ceil(3) * 4 + 16 {
        return Err(format!(
            "粘贴内容过大（上限 {} MB）",
            MAX_ATTACHMENT_BYTES / (1024 * 1024)
        ));
    }
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(data)
        .map_err(|e| format!("attach_bytes: bad base64: {e}"))?;
    if bytes.is_empty() {
        return Err("attach_bytes: empty payload".into());
    }
    if bytes.len() > MAX_ATTACHMENT_BYTES {
        return Err(format!(
            "粘贴内容过大（{} MB，上限 {} MB）",
            bytes.len().div_ceil(1024 * 1024),
            MAX_ATTACHMENT_BYTES / (1024 * 1024)
        ));
    }
    let path = stage_bytes(&bytes, &name, workspace_root)?;
    describe_attachment(&path, name)
}

/// Base64 bytes → an `rfd` save dialog → `std::fs::write`. The webview's own
/// `<a download>` never reaches the filesystem (Tauri wires no handler); `data` is
/// the envelope `attach_bytes` takes.
/// Run a blocking `rfd` dialog on the MAIN thread and wait on a channel for
/// the answer. AppKit panels are main-thread-only, and — per the header of
/// `agent_session_inner` — must never run while the kernel mutex is held.
/// Dispatch failure or a closed app both read as "cancelled" (None).
fn dialog_on_main<T: Send + 'static>(
    app: &tauri::AppHandle,
    f: impl FnOnce() -> T + Send + 'static,
) -> Option<T> {
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    app.run_on_main_thread(move || {
        let _ = tx.send(f());
    })
    .ok()?;
    rx.recv().ok()
}

/// Deliver a desktop (OS) notification. The frontend owns WHEN — it alone
/// knows whether the window is in front of the user; this only delivers.
///
/// `attention` asks the window manager to draw attention to the window as
/// well, and is sent only for a hidden one (close-to-tray, minimized), which
/// has no visible surface at all.
fn notify_desktop(
    app: &tauri::AppHandle,
    payload: Option<serde_json::Value>,
) -> Result<serde_json::Value, String> {
    let p = payload.unwrap_or(serde_json::Value::Null);
    let title = p
        .get("title")
        .and_then(|v| v.as_str())
        .ok_or("notify needs a title")?
        .to_string();
    let body = p.get("body").and_then(|v| v.as_str()).map(String::from);
    // Where a click on the toast leads — echoed back verbatim on
    // `NOTIFICATION_CLICK_EVENT`; the frontend owns the navigation.
    let target = p.get("target").filter(|t| t.is_object()).cloned();
    #[cfg(target_os = "macos")]
    let key = super::macos_notifications::show(title, body, target)?;
    #[cfg(not(target_os = "macos"))]
    let key: Option<String> = {
        show_notification(app, title, body, target)?;
        None
    };
    if p.get("attention")
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
    {
        if let Some(win) = app.get_window("main") {
            let _ = win.request_user_attention(Some(tauri::UserAttentionType::Informational));
        }
    }
    Ok(serde_json::json!({ "success": true, "key": key }))
}

/// Emitted when the user clicks a desktop notification; the payload is the
/// `target` the frontend attached when it asked for the toast.
const NOTIFICATION_CLICK_EVENT: &str = "husk://notification-click";
// A notification can launch macOS before the webview has a listener. Keep
// clicks in order until the frontend acknowledges successful navigation.
#[derive(Clone, serde::Serialize)]
struct NotificationClick {
    id: u64,
    target: serde_json::Value,
}
static NEXT_NOTIFICATION_CLICK: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
static NOTIFICATION_CLICKS: std::sync::Mutex<std::collections::VecDeque<NotificationClick>> =
    std::sync::Mutex::new(std::collections::VecDeque::new());

/// Linux/Windows: notify-rust on a plain thread, which
/// then waits for the user. A click on the toast body (or its「打开会话」
/// button) raises the window and hands `target` back to the frontend; the
/// wait ends when the toast is clicked, dismissed or expires.
///
/// Not `tauri-plugin-notification`: its desktop `show()` is fire-and-forget
/// with no click callback, and on Linux it runs notify-rust inside a tokio
/// task — with zbus's `tokio` feature on (ksni/ashpd turn it on) the D-Bus
/// call is a `block_on` on zbus's own runtime, a nested-runtime panic.
#[cfg(not(target_os = "macos"))]
fn show_notification(
    app: &tauri::AppHandle,
    title: String,
    body: Option<String>,
    target: Option<serde_json::Value>,
) -> Result<(), String> {
    let app = app.clone();
    std::thread::Builder::new()
        .name("desktop-notify".into())
        .spawn(move || {
            let mut n = notify_rust::Notification::new();
            n.summary(&title);
            if let Some(body) = &body {
                n.body(body);
            }
            brand_notification(&app, &mut n);
            if target.is_some() {
                // A body click is the platform's default activation; the
                // button is for shells that only offer explicit actions.
                n.action("default", "打开会话");
            }
            let handle = match n.show() {
                Ok(h) => h,
                Err(e) => {
                    eprintln!("[notify] desktop notification failed: {e}");
                    return;
                }
            };
            let Some(target) = target else { return };
            // `wait_for_response`, not `wait_for_action`: the latter reports a
            // Windows body click as `__closed`.
            let waited = handle.wait_for_response(|r: &notify_rust::NotificationResponse| {
                let clicked = match r {
                    notify_rust::NotificationResponse::Default => true,
                    notify_rust::NotificationResponse::Action(a) => a == "default",
                    _ => false,
                };
                if clicked {
                    open_from_notification(&app, target);
                }
            });
            if let Err(e) = waited {
                eprintln!("[notify] waiting for a notification click failed: {e}");
            }
        })
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// Linux: the shell picks the toast's icon by name — the binary's.
#[cfg(target_os = "linux")]
fn brand_notification(_app: &tauri::AppHandle, n: &mut notify_rust::Notification) {
    n.auto_icon();
}

/// Windows: a toast is attributed to an AppUserModelID. The installer
/// registers the bundle identifier as ours; a `target/{debug,release}` run
/// has no registration and keeps notify-rust's default (PowerShell's), which
/// still shows — and still reports clicks to this process.
#[cfg(target_os = "windows")]
fn brand_notification(app: &tauri::AppHandle, n: &mut notify_rust::Notification) {
    let installed = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|d| d.to_path_buf()))
        .is_some_and(|dir| !(dir.ends_with("target/debug") || dir.ends_with("target/release")));
    if installed {
        n.app_id(&app.config().identifier);
    }
}

/// Bring the main window back (close-to-tray hid it, or it is minimized) and
/// tell the frontend which conversation the clicked toast was about.
pub(crate) fn open_from_notification(app: &tauri::AppHandle, target: serde_json::Value) {
    use tauri::Emitter as _;
    let app2 = app.clone();
    let _ = app.run_on_main_thread(move || {
        crate::lifecycle::focus_main_window(&app2);
        NOTIFICATION_CLICKS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push_back(NotificationClick {
                id: NEXT_NOTIFICATION_CLICK.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
                target: target.clone(),
            });
        let _ = app2.emit(NOTIFICATION_CLICK_EVENT, target);
    });
}

/// A session title as a file name: path separators and control characters
/// out, length capped, never empty.
fn export_file_stem(title: &str) -> String {
    let stem: String = title
        .chars()
        .map(|c| {
            if c.is_control() || "/\\:*?\"<>|".contains(c) {
                '_'
            } else {
                c
            }
        })
        .take(60)
        .collect();
    let stem = stem.trim().trim_matches('.').to_string();
    if stem.is_empty() {
        "会话记录".into()
    } else {
        stem
    }
}

fn save_download(
    app: &tauri::AppHandle,
    payload: Option<serde_json::Value>,
) -> Result<serde_json::Value, String> {
    let p = payload.ok_or("save_download needs a payload")?;
    let name = p
        .get("name")
        .and_then(|v| v.as_str())
        .filter(|n| !n.trim().is_empty())
        .unwrap_or("download");
    let data = p
        .get("data")
        .and_then(|v| v.as_str())
        .ok_or("save_download needs payload.data")?;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(data)
        .map_err(|e| format!("save_download: bad base64: {e}"))?;
    if bytes.is_empty() {
        return Err("save_download: empty payload".into());
    }
    // The extension comes from the caller; the dialog decides the real path.
    // AppKit panels are main-thread-only → hop over via the channel helper.
    let name = name.to_string();
    let Some(target) = dialog_on_main(app, move || {
        rfd::FileDialog::new()
            .set_title("保存文件")
            .set_file_name(&name)
            .save_file()
    })
    .flatten() else {
        // Cancelled — not an error, nothing written.
        return Ok(serde_json::json!({ "saved": false }));
    };
    std::fs::write(&target, &bytes).map_err(|e| e.to_string())?;
    Ok(serde_json::json!({
        "saved": true,
        "path": target.to_string_lossy(),
        "bytes": bytes.len(),
    }))
}

/// Extension for a clipboard MIME type — only used when the pasted name
/// carries none, so the staged file is still classifiable (image vs text vs
/// binary) and vision providers accept it.
fn mime_ext(mime: &str) -> Option<&'static str> {
    match mime {
        "image/png" => Some("png"),
        "image/jpeg" | "image/jpg" => Some("jpg"),
        "image/gif" => Some("gif"),
        "image/webp" => Some("webp"),
        "image/bmp" => Some("bmp"),
        "image/svg+xml" => Some("svg"),
        "text/plain" => Some("txt"),
        "application/json" => Some("json"),
        _ => None,
    }
}

/// Cut `bytes` to at most `max_bytes` without splitting a multi-byte UTF-8 char.
fn utf8_safe_prefix(bytes: &[u8], max_bytes: usize) -> &[u8] {
    if bytes.len() <= max_bytes {
        return bytes;
    }
    let mut n = max_bytes;
    while n > 0 && (bytes[n] & 0b1100_0000) == 0b1000_0000 {
        n -= 1;
    }
    &bytes[..n]
}

fn describe_attachment(path: &std::path::Path, name: String) -> Result<serde_json::Value, String> {
    use std::io::Read as _;
    let meta =
        std::fs::metadata(path).map_err(|e| format!("无法读取附件 {}：{e}", path.display()))?;
    if !meta.is_file() {
        return Err("附件不是普通文件".into());
    }
    let size = meta.len();
    let staged = path.to_string_lossy().to_string();
    if let Some(img) = agent_llm_core::types::ImageRef::for_path(path.to_path_buf()) {
        if size == 0 {
            return Err("图片文件为空".into());
        }
        if size as usize > MAX_ATTACHMENT_BYTES {
            return Err(format!(
                "图片过大（{} MB，上限 {} MB）",
                size.div_ceil(1024 * 1024),
                MAX_ATTACHMENT_BYTES / (1024 * 1024)
            ));
        }
        let data_url = img
            .data_url()
            .ok_or_else(|| format!("无法读取图片：{}", path.display()))?;
        return Ok(serde_json::json!({
            "path": staged, "name": name, "kind": "image",
            "data_url": data_url,
            "size": size,
        }));
    }
    const MAX_BYTES: usize = 32 * 1024;
    let mut bytes = Vec::with_capacity((size as usize).min(MAX_BYTES + 1));
    std::fs::File::open(path)
        .map_err(|e| format!("read {}: {e}", path.display()))?
        .take((MAX_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("read {}: {e}", path.display()))?;
    if bytes.contains(&0) {
        return Ok(serde_json::json!({
            "path": staged, "name": name, "kind": "binary", "size": size,
        }));
    }
    let truncated = bytes.len() > MAX_BYTES || size as usize > MAX_BYTES;
    let capped = utf8_safe_prefix(&bytes, MAX_BYTES);
    Ok(serde_json::json!({
        "path": staged,
        "name": name,
        "kind": "text",
        "content": String::from_utf8_lossy(capped),
        "truncated": truncated,
        "size": size,
    }))
}

fn http_endpoint(raw: &str) -> Result<reqwest::Url, String> {
    reqwest::Url::parse(raw)
        .ok()
        .filter(|u| matches!(u.scheme(), "https" | "http") && u.host().is_some())
        .ok_or_else(|| "需要有效的 HTTP(S) 地址".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Minimal 1x1 PNG — enough for `ImageRef` (which is extension-based).
    const PNG: &[u8] = &[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0, 0, 0, 0];

    #[test]
    fn historical_attachments_keep_their_paths_and_new_staging_never_replaces_files() {
        let ws = tempfile::tempdir().unwrap();
        let root = ws.path().canonicalize().unwrap();
        for old in [".husk-core", ".husk-core-dev"] {
            let dir = root.join(old).join("attachments");
            std::fs::create_dir_all(&dir).unwrap();
            let file = dir.join("note.txt");
            std::fs::write(&file, b"old").unwrap();
            let chip = read_attachment_payload(file.to_str().unwrap(), &root, true).unwrap();
            assert_eq!(chip["content"], "old");
            assert_eq!(chip["path"], file.to_str().unwrap());
        }
        assert!(!root.join(".husk").exists());
        let new = stage_bytes(b"new", "note.txt", &root).unwrap();
        assert!(new.starts_with(root.join(".husk/attachments")));
        std::fs::write(&new, b"private").unwrap();
        assert!(stage_bytes(b"new", "note.txt", &root).is_err());
        assert_eq!(std::fs::read(&new).unwrap(), b"private");
        #[cfg(unix)]
        {
            let outside = tempfile::tempdir().unwrap();
            let missing = outside.path().join("missing");
            std::fs::remove_file(&new).unwrap();
            std::os::unix::fs::symlink(&missing, &new).unwrap();
            assert!(stage_bytes(b"new", "note.txt", &root).is_err());
            assert!(!missing.exists());
        }
    }

    #[test]
    fn staged_bytes_are_idempotent_and_content_addressed() {
        let ws = tempfile::tempdir().unwrap();
        let a = stage_bytes(PNG, "clipboard.png", ws.path()).unwrap();
        let b = stage_bytes(PNG, "clipboard.png", ws.path()).unwrap();
        assert_eq!(a, b, "same bytes + name must reuse one staged file");
        assert!(a.exists());
        assert!(a.starts_with(ws.path().canonicalize().unwrap().join(".husk/attachments")));

        let other = stage_bytes(b"different", "clipboard.png", ws.path()).unwrap();
        assert_ne!(a, other, "different content must not collide");
        // Uploads never pollute `git status`.
        assert!(ws.path().join(".husk/.gitignore").exists());
    }

    #[test]
    fn describe_classifies_image_text_and_binary() {
        let ws = tempfile::tempdir().unwrap();

        let img = stage_bytes(PNG, "clipboard.png", ws.path()).unwrap();
        let chip = describe_attachment(&img, "clipboard.png".into()).unwrap();
        assert_eq!(chip["kind"], "image");
        assert_eq!(chip["size"], PNG.len());
        assert!(chip["data_url"]
            .as_str()
            .unwrap()
            .starts_with("data:image/png;base64,"));

        let txt = stage_bytes(b"hello\n", "note.md", ws.path()).unwrap();
        let chip = describe_attachment(&txt, "note.md".into()).unwrap();
        assert_eq!(chip["kind"], "text");
        assert_eq!(chip["content"], "hello\n");
        assert_eq!(chip["size"], 6);

        let bin = stage_bytes(b"a\0b", "blob.bin", ws.path()).unwrap();
        let chip = describe_attachment(&bin, "blob.bin".into()).unwrap();
        assert_eq!(chip["kind"], "binary");
        assert_eq!(chip["size"], 3);
    }

    #[test]
    fn missing_image_and_symlink_attachments_dir_are_rejected() {
        let ws = tempfile::tempdir().unwrap();
        assert!(describe_attachment(&ws.path().join("missing.png"), "missing.png".into()).is_err());
        assert!(read_attachment_payload("/nonexistent/file.png", ws.path(), false).is_err());

        // UTF-8 safe truncation never emits replacement characters at the 32 KiB cut.
        let chinese = "中".repeat(12_000); // 36,000 bytes (> 32 KiB)
        let staged = stage_bytes(chinese.as_bytes(), "cn.txt", ws.path()).unwrap();
        let chip = describe_attachment(&staged, "cn.txt".into()).unwrap();
        assert_eq!(chip["truncated"], true);
        let content = chip["content"].as_str().unwrap();
        assert!(!content.contains('\u{FFFD}'));
        assert!(content.chars().all(|c| c == '中'));

        // Sanitized filenames cannot inject quotes or path separators.
        let (stem, ext) = sanitize_attachment_filename("a/b\"c\n.png");
        assert!(!stem.contains(['/', '"', '\n']));
        assert_eq!(ext, ".png");

        // Symlinked `.husk/attachments` is refused.
        #[cfg(unix)]
        {
            let ws2 = tempfile::tempdir().unwrap();
            let outside = tempfile::tempdir().unwrap();
            std::fs::create_dir(ws2.path().join(".husk")).unwrap();
            std::os::unix::fs::symlink(outside.path(), ws2.path().join(".husk/attachments"))
                .unwrap();
            assert!(stage_bytes(PNG, "x.png", ws2.path()).is_err());
        }
    }

    #[test]
    fn nameless_pastes_get_an_extension_from_their_mime() {
        assert_eq!(mime_ext("image/png"), Some("png"));
        assert_eq!(mime_ext("image/jpeg"), Some("jpg"));
        assert_eq!(mime_ext("application/pdf"), None);
    }

    /// Locks the frontend contract: op `attach_bytes` with
    /// `{ name, mime, data }`, and a chip shaped exactly like the picked-file
    /// path so both flows feed one `Attachment` list.
    #[test]
    fn clipboard_payload_round_trips_to_an_image_chip() {
        let ws = tempfile::tempdir().unwrap();
        let payload = serde_json::json!({
            "name": "clipboard",
            "mime": "image/png",
            "data": base64::engine::general_purpose::STANDARD.encode(PNG),
        });
        let chip = stage_clipboard_payload(Some(&payload), ws.path()).unwrap();
        assert_eq!(chip["kind"], "image");
        assert_eq!(chip["name"], "clipboard.png");
        // The staged filename carries the content hash and the original extension.
        let staged = chip["path"].as_str().unwrap();
        assert!(
            staged.ends_with(".png"),
            "extension from `mime` must reach the file: {staged}"
        );
        assert!(staged.contains("clipboard"), "stem survives: {staged}");
        assert!(chip["data_url"]
            .as_str()
            .unwrap()
            .starts_with("data:image/png;base64,"));
    }

    /// The system-clipboard path hands over raw RGBA; this is the only place
    /// the pixels become an image a provider will accept.
    #[test]
    fn clipboard_pixels_encode_to_a_real_png() {
        let rgba = vec![255u8, 0, 0, 255, 0, 255, 0, 255]; // 2x1: red, green
        let png = encode_png(&rgba, 2, 1).unwrap();
        assert_eq!(&png[..8], &[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]);

        let mut reader = png::Decoder::new(std::io::Cursor::new(&png))
            .read_info()
            .unwrap();
        let mut buf = vec![0; reader.output_buffer_size().unwrap()];
        let info = reader.next_frame(&mut buf).unwrap();
        assert_eq!((info.width, info.height), (2, 1));
        assert_eq!(
            &buf[..4],
            &[255, 0, 0, 255],
            "pixels survive the round trip"
        );

        // …and it lands as an image chip, not opaque binary.
        let ws = tempfile::tempdir().unwrap();
        let chip = stage_clipboard_image(&png, ws.path()).unwrap();
        assert_eq!(chip["kind"], "image");
        assert!(chip["data_url"]
            .as_str()
            .unwrap()
            .starts_with("data:image/png;base64,"));
    }

    #[test]
    fn clipboard_payload_rejects_missing_and_corrupt_input() {
        let ws = tempfile::tempdir().unwrap();
        assert!(stage_clipboard_payload(None, ws.path()).is_err());
        let no_data = serde_json::json!({ "name": "x.png" });
        assert!(stage_clipboard_payload(Some(&no_data), ws.path()).is_err());
        let bad_b64 = serde_json::json!({ "name": "x.png", "data": "not base64!!" });
        assert!(stage_clipboard_payload(Some(&bad_b64), ws.path()).is_err());
        let empty = serde_json::json!({ "name": "x.png", "data": "" });
        assert!(stage_clipboard_payload(Some(&empty), ws.path()).is_err());
    }
}
/// Reconnect the selected server and return its newly published router status.
#[tauri::command]
pub async fn mcp_probe(
    webview: tauri::Webview,
    revision: String,
    epoch: u64,
    grant_target: String,
    state: State<'_, KernelState>,
    id: String,
    source: String,
) -> Result<serde_json::Value, String> {
    super::local_application(&webview)?;
    let window = state.0.clone();
    tauri::async_runtime::spawn_blocking(move || window.session("mcp_probe", None, None,
        Some(serde_json::json!({"id":id,"source":source,"revision":revision,"epoch":epoch,"grantTarget":grant_target}))))
        .await.map_err(|e| e.to_string())?
}
