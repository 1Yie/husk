//! Private bearer credentials are scoped to the profile, exact HTTPS endpoint
//! and server id. Never evaluate a manifest-supplied keychain service/account.
use super::*;
pub(super) fn validate(entry: &serde_json::Map<String, Value>, local: bool) -> Result<(), String> {
    if local
        || entry["oauth"] != "keyring"
        || !entry["url"]
            .as_str()
            .is_some_and(|u| u.starts_with("https://"))
        || entry
            .get("headers")
            .and_then(Value::as_object)
            .is_some_and(|h| h.keys().any(|k| k.eq_ignore_ascii_case("authorization")))
    {
        return Err("OAuth 仅支持私有 HTTPS 配置的独立钥匙串授权".into());
    }
    Ok(())
}
/// The managed config directory is directly under the private home. The process
/// identity and the *actual pair* of directories must agree before a credential
/// lookup. Never look in a legacy, pilot or custom profile's keychain.
fn namespace(paths: &agent_paths::AppPaths, root: &Path) -> Option<String> {
    let name = crate::profile::CORE_ID;
    if paths.workspace_dir_name != crate::profile::workspace_dir_name()
        || [root, &paths.config_dir, &paths.data_dir]
            .into_iter()
            .any(|p| husk_private_fs::check_dir(p).is_err())
    {
        return None;
    }
    let root = root.canonicalize().ok()?;
    if paths.config_dir != root.join("config") || paths.data_dir != root.join("data") {
        return None;
    }
    // A temporary HOME or redirected profile must not reuse the user's
    // macOS / Windows system keychain, which is independent of HOME.
    Some(format!(
        "{name}.mcp.oauth.{}",
        hex(Sha256::digest(root.as_os_str().as_encoded_bytes()))
    ))
}

pub(super) fn resolve(m: &mut PluginManifest, paths: &agent_paths::AppPaths) -> Result<(), String> {
    let Some(entry) = m.entry.as_mut().and_then(Value::as_object_mut) else {
        return Ok(());
    };
    if entry.remove("oauth").is_none() {
        return Ok(());
    }
    let url = entry["url"].as_str().ok_or("无效 OAuth 地址")?;
    let account = format!("{}:{}", m.id, hex(Sha256::digest(url.as_bytes())));
    let service = husk_private_fs::home_root()
        .ok()
        .filter(|_| crate::profile::headless())
        .and_then(|base| namespace(paths, &base))
        .ok_or("当前资料不允许读取系统 MCP 凭据")?;
    let token = keyring::Entry::new(&service, &account)
        .and_then(|e| e.get_password())
        .map_err(|_| "无法读取 MCP OAuth 令牌，请重新授权")?;
    if token.is_empty() || token.chars().any(char::is_control) {
        return Err("无效 OAuth 令牌".into());
    }
    entry.entry("headers").or_insert(json!({}))["Authorization"] = json!(format!("Bearer {token}"));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn credentials_cannot_cross_home_or_custom_root() {
        let a = tempfile::tempdir().unwrap();
        let b = tempfile::tempdir().unwrap();
        let home_a = a.path().join(".husk");
        let home_b = b.path().join(".husk");
        husk_private_fs::private_dir(&home_a).unwrap();
        husk_private_fs::private_dir(&home_b).unwrap();
        let profile = |base: &Path, name: &str| {
            let root = base.canonicalize().unwrap();
            let paths = agent_paths::AppPaths::new(
                root.join("config"),
                root.join("data"),
                format!(".{name}"),
            );
            for p in [&root, &paths.config_dir, &paths.data_dir] {
                husk_private_fs::private_dir(p).unwrap();
            }
            paths
        };
        let managed = profile(&home_a, "husk");
        let other = profile(&home_b, "husk");
        let id = namespace(&managed, &home_a).unwrap();
        assert!(id.starts_with("husk-core.mcp.oauth."));
        for legacy in ["husk-core", "husk-core-dev"] {
            assert!(namespace(&profile(&home_a, legacy), &home_a).is_none());
        }
        assert_ne!(id, namespace(&other, &home_b).unwrap());
        assert!(namespace(&other, &home_a).is_none());
        let nested = home_a.join("husk-core");
        husk_private_fs::private_dir(&nested).unwrap();
        assert!(namespace(&profile(&nested, "husk"), &home_a).is_none());
        let mut custom = managed.clone();
        custom.data_dir = custom.config_dir.join("data");
        husk_private_fs::private_dir(&custom.data_dir).unwrap();
        assert!(namespace(&custom, &home_a).is_none());
    }
}
