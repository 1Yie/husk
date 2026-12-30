//! Import a self-contained manifest. Installation never starts a runtime or grants consent.
use super::{
    connectors::{valid_name, validate_manifest},
    WorkspaceCore,
};
use agent_plugin::PluginManifest;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::io::Write;
use std::path::Path;

impl WorkspaceCore {
    pub fn install_plugin(
        paths: &agent_paths::AppPaths,
        workspace: Option<&Path>,
        source: Option<&str>,
        value: Value,
    ) -> Result<(), String> {
        let data = serde_json::to_vec(&value).map_err(|_| "无效插件清单")?;
        if data.len() > 65536 {
            return Err("清单过大".into());
        }
        let mut m: PluginManifest =
            serde_json::from_value(value.clone()).map_err(|_| "无效插件清单")?;
        if matches!(m.kind, Some(agent_plugin::PluginKind::Mcp))
            || m.entry.is_some() && !matches!(m.kind, Some(agent_plugin::PluginKind::Wasm))
        {
            return Err("请在设置的连接器页面添加 MCP 服务".into());
        }
        if !valid_name(&m.id)
            || m.id.bytes().any(|b| b.is_ascii_uppercase())
            || m.name.trim().is_empty()
        {
            return Err("插件 ID 或名称无效".into());
        }
        let root = workspace
            .map(|root| paths.workspace_dir(root))
            .unwrap_or_else(|| paths.config_dir.clone());
        let base = root.join("plugins");
        let dir = base.join(&m.id);
        let dest = dir.join("manifest.json");
        if [&root, &base, &dir, &dest].iter().any(|p| p.is_symlink()) {
            return Err("无法写入链接指向的插件".into());
        }
        if let Some(source) = source {
            if Path::new(source) != dir || !dest.is_file() {
                return Err("插件状态或清单已更改，请刷新后重试".into());
            }
        } else if dest.try_exists().map_err(|_| "无法检查插件目录")? {
            return Err("插件已存在，请选择更新".into());
        }
        m.dir = dir.clone();
        super::plugin_package::expand(&value, &mut m)?;
        validate_manifest(&mut m, &mut Sha256::new(), workspace.is_some())?;
        for path in [&root, &base, &dir] {
            if workspace.is_some() {
                if !path.is_dir() {
                    std::fs::create_dir(path).map_err(|_| "无法创建插件目录")?;
                }
            } else {
                husk_private_fs::private_dir(path).map_err(|_| "无法创建私有插件目录")?;
            }
        }
        let mut file = tempfile::NamedTempFile::new_in(&dir).map_err(|_| "无法写入插件清单")?;
        file.write_all(&data)
            .and_then(|_| file.as_file().sync_all())
            .map_err(|_| "无法写入插件清单")?;
        if source.is_some() {
            file.persist(&dest)
        } else {
            file.persist_noclobber(&dest)
        }
        .map_err(|_| "无法写入插件清单")?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn plugin_import_is_scoped_validated_and_never_grants() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().canonicalize().unwrap();
        let paths = agent_paths::AppPaths::new(home.join("config"), home.join("data"), ".husk");
        let mut m = json!({"id":"brief","name":"Brief","capabilities":{"commands":[{"name":"brief","description":"Brief","action":"prompt:Summarize"}]}});
        let install = |root: Option<&Path>, source: Option<&str>, m: &Value| {
            WorkspaceCore::install_plugin(&paths, root, source, m.clone())
        };
        let bridge = json!({"id":"bridge","name":"Bridge","entry":{"url":"https://example.org/mcp"},"capabilities":m["capabilities"]});
        assert!(install(None, None, &bridge).is_err());
        assert!(!paths.config_file("plugins/bridge").exists());
        install(None, None, &m).unwrap();
        assert!(install(None, None, &m).is_err());
        let rows = WorkspaceCore::global_plugins(&paths);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["enabled"], false);
        assert_eq!(rows[0]["package"], true);
        let source = rows[0]["dir"].as_str();
        m["version"] = json!("2.0.0");
        assert!(install(Some(&home), source, &m).is_err());
        install(None, source, &m).unwrap();
        install(Some(&home), None, &m).unwrap();
        assert_eq!(WorkspaceCore::global_plugins(&paths).len(), 1);
        m["capabilities"]["commands"][0]["action"] = json!("bogus");
        assert!(install(None, source, &m).is_err());
        assert_eq!(WorkspaceCore::global_plugins(&paths)[0]["version"], "2.0.0");
        m["id"] = json!("../oops");
        assert!(install(None, None, &m).is_err());
    }
}
