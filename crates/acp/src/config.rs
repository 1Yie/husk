use super::*;
use agent_paths::AppPaths;
use husk_llm::AppConfig;
use serde_json::{json, Value};
use std::path::PathBuf;

pub struct Config {
    pub paths: AppPaths,
    pub root: PathBuf,
    pub llm: AppConfig,
    pub models: Vec<(String, String)>,
    pub follow_defaults: bool,
}

impl Config {
    pub(super) fn from_paths(root: PathBuf, paths: AppPaths, custom: bool) -> anyhow::Result<Self> {
        let mut llm = AppConfig::load(husk_host::profile::model_dir(&paths.config_dir), None)
            .map_err(|_| anyhow::anyhow!("Cannot load Husk model configuration"))?;
        if !custom {
            if let Ok(p) = husk_host::prefs::checked_defaults() {
                if let Some(active) = p
                    .active_provider
                    .filter(|id| llm.providers.contains_key(id))
                {
                    llm.active_provider = Some(active);
                    llm.active_model = p.active_model;
                }
            }
        }
        let mut models = vec![];
        for (id, p) in &llm.providers {
            for model in p
                .model_ids()
                .into_iter()
                .chain(p.default_model.clone())
                .filter(|m| !m.is_empty())
            {
                models.push((id.clone(), model));
            }
        }
        if let (Some(p), Some(m)) = (&llm.active_provider, &llm.active_model) {
            if llm.providers.contains_key(p) && !m.is_empty() {
                models.push((p.clone(), m.clone()));
            }
        }
        models.sort();
        models.dedup();
        models.sort_by_key(|(id, m)| {
            (
                Some(id) != llm.active_provider.as_ref(),
                Some(m) != llm.active_model.as_ref(),
                Some(m) != llm.providers[id].default_model.as_ref(),
            )
        });
        Ok(Self {
            paths,
            root,
            llm,
            models,
            follow_defaults: !custom,
        })
    }
    pub fn validate(
        &self,
        r: NewSessionRequest,
        grants: &HashMap<String, Value>,
    ) -> acp::Result<Vec<(String, Value)>> {
        if !r.cwd.is_absolute()
            || r.cwd.canonicalize().ok().as_ref() != Some(&self.root)
            || !r.additional_directories.is_empty()
            || r.system_prompt.is_some()
            || !r.config_options.is_empty()
        {
            return Err(invalid("Use the launch workspace (--workspace DIR) without extra roots or system overrides"));
        }
        let mut entries = vec![];
        for server in r.mcp_servers {
            let McpServer::Stdio(m) = server else {
                return Err(invalid("Only stdio MCP is supported"));
            };
            let entry = json!({"command":m.command,"args":m.args});
            if m.name.is_empty()
                || !m
                    .name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
                || !m.env.is_empty()
                || !m.command.is_absolute()
                || grants.get(&m.name) != Some(&entry)
                || entries.iter().any(|(id, _)| id == &m.name)
            {
                return Err(invalid(
                    "MCP server requires an exact --mcp-config grant and empty env",
                ));
            }
            entries.push((m.name, entry));
        }
        Ok(entries)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> Config {
        Config {
            root: std::env::current_dir().unwrap().canonicalize().unwrap(),
            paths: AppPaths::for_tests("acp"),
            llm: AppConfig::default(),
            models: vec![],
            follow_defaults: false,
        }
    }

    #[test]
    fn only_the_launch_root_is_accepted() {
        let cfg = fixture();
        let request = NewSessionRequest::new(&cfg.root);
        assert!(cfg.validate(request.clone(), &HashMap::new()).is_ok());
        assert!(cfg
            .validate(NewSessionRequest::new("."), &HashMap::new())
            .is_err());
        let parent = cfg.root.parent().unwrap().to_owned();
        assert!(cfg
            .validate(NewSessionRequest::new(&parent), &HashMap::new())
            .is_err());
        assert!(cfg
            .validate(
                request.additional_directories(vec![parent]),
                &HashMap::new()
            )
            .is_err());
    }

    #[test]
    fn mcp_grants_bind_the_command_arguments_and_environment() {
        let cfg = fixture();
        let mut grants = HashMap::new();
        let command = std::env::current_exe().unwrap();
        let server = McpServerStdio::new("fixture", &command);
        let request =
            |server| NewSessionRequest::new(&cfg.root).mcp_servers(vec![McpServer::Stdio(server)]);
        assert!(cfg.validate(request(server.clone()), &grants).is_err());
        grants.insert("fixture".into(), json!({"command":command,"args":[]}));
        assert!(cfg.validate(request(server.clone()), &grants).is_ok());
        assert!(cfg
            .validate(
                request(server.clone().args(vec!["--extra".into()])),
                &grants
            )
            .is_err());
        assert!(cfg
            .validate(
                request(server.env(vec![EnvVariable::new("X", "1")])),
                &grants
            )
            .is_err());
    }
}
