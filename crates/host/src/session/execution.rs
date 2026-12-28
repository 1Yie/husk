//! Session capabilities, execution policy and Code Mode requests.
use super::*;

impl SessionActor {
    pub(crate) fn set_managed_plugins(
        &mut self,
        registry: Arc<crate::session_manager::Connectors>,
    ) {
        let binding = crate::session_manager::Binding::new(
            registry,
            self.lifecycle.instance(),
            self.checkpoint.clone(),
        );
        let router: agent_kernel::plugins::PluginHandle =
            Arc::new(std::sync::RwLock::new(Some(binding.clone())));
        let chain = HookChain::new();
        chain.replace(vec![binding.clone()]);
        self.set_hooks(chain);
        self.managed_binding = Some(binding);
        self.engine.set_plugins(router.clone());
        self.managed_plugins = Some(router);
    }

    /// Keep the stored preference compatible with existing sessions. The engine
    /// always runs its ordinary turn loop, with an optional extra tool.
    pub(crate) fn apply_workspace_execution(&mut self) {
        self.engine.enable_script_tool(
            self.engine.agent_mode() != "office"
                && self.requested_strategy == crate::code_mode::ExecutionStrategy::CodeMode,
        );
    }

    /// Restore pending private views even when the script tool is disabled.
    /// Availability belongs to session status, not the chat error stream.
    pub(crate) fn initialize_code_mode(&mut self, config: crate::code_mode::HostCodeModeConfig) {
        if let Err(error) = self.install_code_mode(config) {
            self.runtime_path_conflict = error.is::<crate::code_mode::RuntimePathConflict>();
            tracing::debug!(%error, "Code Mode unavailable for this session");
        }
    }

    /// Install trusted runtime grants before starting the actor.
    pub fn install_code_mode(
        &mut self,
        config: crate::code_mode::HostCodeModeConfig,
    ) -> anyhow::Result<Arc<crate::code_mode::HostCodeModeHandler>> {
        if self
            .code_mode
            .as_ref()
            .is_some_and(|h| h.has_unresolved_view())
        {
            anyhow::bail!("resolve the current private view before replacing its runtime");
        }
        let store = self
            .store
            .clone()
            .ok_or_else(|| anyhow::anyhow!("Code Mode requires durable session storage"))?;
        let local: Vec<Arc<dyn agent_kernel::hooks::AgentHook>> = vec![self.repeat_guard.clone()];
        let layered = HookChain::layered(local, &self.hooks);
        let hooks = self.checkpoint.as_ref().map_or_else(
            || layered.clone(),
            |checkpoint| checkpoint.hooks(layered.clone()),
        );
        let handler = Arc::new(crate::code_mode::HostCodeModeHandler::new(
            config,
            store,
            self.session_id,
            &self.ctx,
            hooks,
            self.managed_plugins
                .clone()
                .or_else(|| self.plugins.clone().map(crate::plugins::router_handle)),
        )?);
        self.runtime_path_conflict = false;
        self.engine.set_code_mode_handler(handler.clone());
        self.code_mode = Some(handler.clone());
        self.apply_workspace_execution();
        Ok(handler)
    }

    /// Toggle `officecli` availability dynamically (updates the `office` mode
    /// tool registry and live contract prompt for subsequent requests).
    pub fn set_office_cli_available(&mut self, available: bool) {
        self.live_context.set_office_cli_available(available);
        self.engine.add_mode(agent_kernel::engine::ModeEntry {
            id: "office".into(),
            registry: Arc::new(office_registry(&self.base_registry, available)),
            allow_plugins: true,
        });
    }

    pub fn code_mode_handler(&self) -> Option<Arc<crate::code_mode::HostCodeModeHandler>> {
        self.code_mode.clone()
    }

    pub async fn set_execution_strategy(
        &mut self,
        strategy: crate::code_mode::ExecutionStrategy,
    ) -> anyhow::Result<()> {
        use crate::code_mode::ExecutionStrategy;
        if self
            .code_mode
            .as_ref()
            .is_some_and(|h| h.has_unresolved_view())
        {
            anyhow::bail!("resolve the private view before switching execution_strategy");
        }
        if strategy == ExecutionStrategy::CodeMode && self.code_mode.is_none() {
            anyhow::bail!("Code Mode runtime has not been installed");
        }
        self.requested_strategy = strategy;
        self.apply_workspace_execution();
        self.persist_settings();
        Ok(())
    }

    pub(super) async fn execution_status(&self) -> anyhow::Result<serde_json::Value> {
        let mut status = match &self.code_mode {
            Some(handler) => handler.recovery_status(&self.ctx).await?,
            None => serde_json::json!({"root":self.workspace_root,"session_id":self.session_id,
                "view_id":null,"revision":0,"view":{"publication":"none"},"drain_pending":false}),
        };
        // The legacy wire values encode a tool preference, never a loop switch.
        let enabled = self.engine.script_tool_enabled();
        status["script_tool_enabled"] = serde_json::json!(enabled);
        status["execution_strategy"] =
            serde_json::json!(if enabled { "code_mode" } else { "react" });
        use agent_capabilities::SandboxCtx;
        status["requested_strategy"] = serde_json::json!(self.requested_strategy);
        status["command_backend"] = serde_json::json!(self.ctx.sandbox().ok().map(|s| s.id()));
        status["fallback_reason"] = serde_json::json!(if self.requested_strategy
            == crate::code_mode::ExecutionStrategy::React
        {
            None
        } else if self.engine.agent_mode() == "office" {
            Some("office")
        } else if self.runtime_path_conflict {
            Some("runtime_path_conflict")
        } else if self.code_mode.is_none() {
            Some("runtime_unavailable")
        } else {
            None
        });
        status["runtime_available"] = serde_json::json!(self.code_mode.is_some());
        Ok(status)
    }

    pub(super) async fn handle_execution_request(
        &mut self,
        request: &crate::code_mode::HostExecutionRequest,
    ) -> anyhow::Result<serde_json::Value> {
        use crate::code_mode::HostExecutionAction;
        if request.session_id != self.session_id
            || std::path::Path::new(&request.root).canonicalize()?
                != self.workspace_root.canonicalize()?
        {
            anyhow::bail!("execution request does not match the owning workspace and session");
        }
        let mut resolution = None;
        match &request.action {
            // The desktop reads status while mounting history. Echoing this read
            // as a publication would advance the session cursor past that page.
            HostExecutionAction::Status => return self.execution_status().await,
            HostExecutionAction::InstallRuntime(config) => {
                self.install_code_mode(config.clone())?;
            }
            HostExecutionAction::SetStrategy(strategy) => {
                self.set_execution_strategy(*strategy).await?
            }
            HostExecutionAction::Resolve {
                view_id,
                revision,
                decision,
            } => {
                let handler = self
                    .code_mode
                    .as_ref()
                    .ok_or_else(|| anyhow::anyhow!("Code Mode runtime unavailable"))?;
                resolution = Some(
                    handler
                        .resolve(&self.ctx, view_id, *revision, *decision)
                        .await?,
                );
            }
        }
        let mut status = self.execution_status().await?;
        if let Some(result) = resolution {
            status["resolution"] = result;
        }
        let kind = match &request.action {
            HostExecutionAction::SetStrategy(_) => "execution_strategy.changed",
            _ => "code_mode.publication",
        };
        let _ = self.io.ui_tx.send(UiEvent::Custom {
            kind: kind.into(),
            payload: status.clone(),
        });
        Ok(status)
    }
}
