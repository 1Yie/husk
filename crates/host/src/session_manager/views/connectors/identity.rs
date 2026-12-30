//! Bind a grant to one workspace, source, manifest, executable and script
//! contents. Do not resolve environment references from repository manifests.
use super::*;
use std::{
    fs,
    io::{BufReader, Read},
};

pub(super) const MAX_ENTRY_BYTES: u64 = 256 * 1024 * 1024;

pub(super) struct Candidate {
    pub manifest: PluginManifest,
    pub package: super::super::plugin_package::Contributions,
    // Safe, pre-resolution presentation for the editor. Never used to execute.
    pub edit_entry: Option<Value>,
    pub revision: String,
    pub error: Option<String>,
}

#[test]
fn home_workspace_distinguishes_private_and_legacy_project_manifests() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().canonicalize().unwrap();
    let profile = home.join(".husk");
    let paths = agent_paths::AppPaths::new(profile.join("config"), profile.join("data"), ".husk");
    let registry = Connectors::new(home.clone(), paths.clone());
    let private = paths.config_file("mcp/private");
    let current = profile.join("mcp/local");
    let legacy = home.join(".husk-core/mcp/local");
    let old = home.join(".husk-core-dev/plugins/old");
    for dir in [&private, &current, &legacy, &old] {
        fs::create_dir_all(dir).unwrap();
        let id = dir.file_name().unwrap().to_str().unwrap();
        let manifest = json!({"id": id, "name": id, "kind": "mcp",
            "entry": {"url": "https://example.org", "oauth": "keyring"}});
        fs::write(dir.join("manifest.json"), manifest.to_string()).unwrap();
    }
    let found = registry.discover();
    assert_eq!(found.len(), 3);
    assert!(found[private.to_str().unwrap()].error.is_none());
    assert!(found[current.to_str().unwrap()].error.is_some());
    assert!(found[old.to_str().unwrap()].error.is_some());
    assert!(!found.contains_key(legacy.to_str().unwrap()));
    fs::remove_file(current.join("manifest.json")).unwrap();
    assert!(registry.discover()[legacy.to_str().unwrap()]
        .error
        .is_some());
}

fn absorb(hash: &mut Sha256, value: &[u8]) {
    hash.update(value.len().to_le_bytes());
    hash.update(value);
}

fn bind_file(hash: &mut Sha256, file: &Path, executable: bool) -> Result<PathBuf, String> {
    let real = file.canonicalize().map_err(|_| "找不到插件入口或脚本")?;
    let meta = real.symlink_metadata().map_err(|_| "无法读取入口")?;
    if !meta.is_file() || meta.len() > MAX_ENTRY_BYTES {
        return Err("无效或超大的插件文件".into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.mode() & 0o022 != 0 || (executable && meta.mode() & 0o111 == 0) {
            return Err("入口权限不安全".into());
        }
    }
    #[cfg(not(unix))]
    let _ = executable;
    absorb(hash, real.as_os_str().as_encoded_bytes());
    hash.update(meta.len().to_le_bytes());
    let mut reader = BufReader::new(fs::File::open(&real).map_err(|_| "无法读取插件文件")?);
    let mut buf = [0u8; 32768];
    let mut size = 0;
    loop {
        let n = reader.read(&mut buf).map_err(|_| "无法校验入口")?;
        if n == 0 {
            break;
        }
        size += n as u64;
        if size > meta.len() {
            return Err("插件校验期间发生变化".into());
        }
        hash.update(&buf[..n]);
    }
    if size != meta.len() {
        return Err("插件校验期间发生变化".into());
    }
    Ok(real)
}

fn command(
    hash: &mut Sha256,
    dir: &Path,
    program: &mut String,
    args: &mut [String],
) -> Result<(), String> {
    if program.is_empty() || program.chars().any(char::is_control) {
        return Err("缺少可执行入口".into());
    }
    let requested = Path::new(program);
    let executable = if requested.is_absolute() {
        requested.to_path_buf()
    } else if requested.components().count() > 1 {
        dir.join(requested)
    } else {
        let entries = std::env::var_os("PATH").unwrap_or_default();
        std::env::split_paths(&entries)
            .filter(|d| d.is_absolute())
            .map(|p| {
                let file = p.join(requested);
                if cfg!(windows) && file.extension().is_none() {
                    file.with_extension("exe")
                } else {
                    file
                }
            })
            .find(|p| p.is_file())
            .ok_or("未找到可执行文件，请使用绝对路径")?
    };
    let executable = bind_file(hash, &executable, true)?;
    if !requested.is_absolute()
        && requested.components().count() > 1
        && !executable.starts_with(dir)
    {
        return Err("插件入口越界".into());
    }
    *program = executable.to_str().ok_or("无法编码插件入口")?.to_owned();
    for arg in args {
        if arg.chars().any(|c| c == '\0') {
            return Err("无效的启动参数".into());
        }
        if arg.starts_with('-') || arg.len() > 4096 || arg.contains('\n') {
            continue;
        }
        let file = dir.join(&*arg);
        if file.is_file() {
            let real = bind_file(hash, &file, false)?;
            if Path::new(arg).is_relative() && !real.starts_with(dir) {
                return Err("插件脚本越界".into());
            }
            *arg = real.to_str().ok_or("无法编码插件脚本路径")?.to_owned();
        }
    }
    Ok(())
}

fn check_env(env: &serde_json::Map<String, Value>, local: bool) -> Result<(), String> {
    for (name, v) in env {
        let value = v.as_str().ok_or("无效环境变量")?;
        if local
            || !agent_sandbox::env_sanitize::is_safe_env(name, value)
            || value.starts_with("env:")
            || !agent_sandbox::env_sanitize::is_allowed(name)
        {
            return Err("不允许仓库环境变量、凭据或宿主环境引用".into());
        }
    }
    Ok(())
}

pub(in crate::session_manager::views) fn validate(
    m: &mut PluginManifest,
    hash: &mut Sha256,
    local: bool,
) -> Result<(), String> {
    m.validate()?;
    if !valid_name(&m.id) || m.id.contains("__") || m.id.ends_with('_') {
        return Err("无效插件标识".into());
    }
    let dir = &m.dir;
    if m.permissions
        .as_ref()
        .is_some_and(|p| !p.filesystem.is_empty())
    {
        return Err("托管插件不能扩展文件系统挂载".into());
    }
    for hook in &mut m.capabilities.hooks {
        let run = hook.run.as_mut().ok_or("缺少 Hook 入口")?;
        if !run.env.is_empty() {
            return Err("Hook 不可导入宿主环境".into());
        }
        command(hash, dir, &mut run.command, &mut run.args)?;
    }
    for cmd in &m.capabilities.commands {
        if !valid_name(&cmd.name)
            || !(cmd.action.starts_with("prompt:")
                || cmd.action.strip_prefix("tool:").is_some_and(valid_name))
        {
            return Err("无效的插件命令".into());
        }
    }
    if let Some(ref mut value) = m.entry {
        if matches!(m.kind, Some(agent_plugin::PluginKind::Wasm)) {
            if !cfg!(feature = "wasm") {
                return Err("此构建未启用 WASM".into());
            }
            let module = dir.join(value.as_str().ok_or("缺少 WASM 文件")?);
            let real = bind_file(hash, &module, false)?;
            if !real.starts_with(dir) || module.is_symlink() {
                return Err("WASM 必须位于插件目录".into());
            }
            *value = json!(real);
        } else {
            let entry = value.as_object_mut().ok_or("无效 MCP 入口")?;
            if entry.contains_key("url") {
                crate::plugins::http_entry(entry, local)?;
                if entry.contains_key("oauth") {
                    super::oauth::validate(entry, local)?;
                }
                return Ok(());
            }
            if !entry
                .keys()
                .all(|k| matches!(k.as_str(), "command" | "args" | "env"))
            {
                return Err("无效的 stdio MCP 配置".into());
            }
            if let Some(env) = entry.get("env") {
                check_env(env.as_object().ok_or("无效环境变量")?, local)?;
            }
            let mut exe = entry
                .get("command")
                .and_then(Value::as_str)
                .ok_or("缺少命令")?
                .to_owned();
            let mut args: Vec<String> =
                serde_json::from_value(entry.get("args").cloned().unwrap_or_else(|| json!([])))
                    .map_err(|_| "无效参数")?;
            command(hash, dir, &mut exe, &mut args)?;
            entry.insert("command".into(), json!(exe));
            entry.insert("args".into(), json!(args));
        }
    }
    if m.permissions
        .as_ref()
        .is_some_and(|p| !p.network.is_empty())
    {
        return Err("本地插件不可扩展网络授权".into());
    }
    m.sandboxed = true;
    m.permissions = Some(Default::default());
    Ok(())
}

impl Connectors {
    pub(super) fn discover(&self) -> BTreeMap<String, Candidate> {
        self.discover_if(|_| true)
    }

    /// Revalidate all bytes for the selected grants, without hashing the
    /// executables of unrelated or disabled plugins on every tool call.
    pub(super) fn discover_if(
        &self,
        include: impl Fn(&Path) -> bool,
    ) -> BTreeMap<String, Candidate> {
        crate::plugins::discover_manifests(&self.root, &self.paths)
            .into_iter()
            .filter_map(|path| {
                if path.ancestors().take(4).any(Path::is_symlink) || !path.is_file() {
                    return None;
                }
                let dir = path.parent()?.canonicalize().ok()?;
                if !include(&dir) {
                    return None;
                }
                let mut raw = Vec::new();
                husk_private_fs::read_file(&path)
                    .ok()?
                    .take(65537)
                    .read_to_end(&mut raw)
                    .ok()?;
                if raw.len() > 65536 {
                    return None;
                }
                let value: Value = serde_json::from_slice(&raw).ok()?;
                let mut m: PluginManifest = serde_json::from_value(value.clone()).ok()?;
                m.dir = dir;
                let local = !crate::plugins::private_manifest(&m.dir, &self.paths);
                if local && !m.dir.starts_with(&self.root) {
                    return None;
                }
                let source = m.dir.to_str()?.to_owned();
                let mut hash = Sha256::new();
                absorb(&mut hash, self.root.as_os_str().as_encoded_bytes());
                absorb(&mut hash, source.as_bytes());
                absorb(&mut hash, &raw);
                let edit_entry = m
                    .entry
                    .as_ref()
                    .filter(|v| v.get("command").is_some())
                    .map(super::listing::stdio_entry);
                let mut package = Default::default();
                let error = if super::is_package(&m) {
                    super::super::plugin_package::expand(&value, &mut m).map(|v| package = v)
                } else {
                    Ok(())
                }
                .and_then(|_| validate(&mut m, &mut hash, local))
                .err();
                let revision = hex(hash.finalize());
                Some((
                    source,
                    Candidate {
                        manifest: m,
                        package,
                        edit_entry: edit_entry.filter(|_| error.is_none()),
                        revision,
                        error,
                    },
                ))
            })
            .collect()
    }
}
