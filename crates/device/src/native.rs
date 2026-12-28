use crate::{allowed, Output};
use agent_tool::{Extensions, ToolContext, ToolSpec};
use serde_json::Value;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};

/// Local tools receive only the workspace and native capabilities of this
/// window. There is no model, child delegation, session or persistent grant.
struct NativeContext {
    ext: Extensions,
    cancel: Arc<AtomicBool>,
}
impl ToolContext for NativeContext {
    fn extensions(&self) -> &Extensions {
        &self.ext
    }
    fn extensions_mut(&mut self) -> &mut Extensions {
        &mut self.ext
    }
    fn cancel_flag(&self) -> Option<Arc<AtomicBool>> {
        Some(self.cancel.clone())
    }
}

/// Core applies the session permission policy. The window still needs
/// per-operation confirmation, and cancellation invalidates the current
/// grant between preview and dispatch and between every pair of steps.
#[derive(Clone)]
struct WindowLease(Arc<AtomicBool>);
impl crate::desktop::InputControl for WindowLease {
    type Permission = ();
    fn input_permission(&self, _: &str, _: Option<(&str, bool)>) -> Option<()> {
        (!self.0.load(Ordering::Acquire)).then_some(())
    }
    fn stop(self) {
        self.0.store(true, Ordering::Release);
    }
}

/// Owned by one GUI window. A live main-window session can borrow its
/// current tab. Diagnostic calls can address only a temporary negative key.
pub struct NativeTurn {
    root: std::path::PathBuf,
    cancel: Arc<AtomicBool>,
    page: Option<(std::path::PathBuf, i64, crate::browser::PageTask)>,
    _desktop: Option<crate::desktop::DesktopTurn<WindowLease>>,
    tools: std::collections::HashMap<&'static str, ToolSpec<NativeContext>>,
    ctx: Arc<NativeContext>,
}
impl NativeTurn {
    pub fn new(root: &std::path::Path, key: i64, browser: bool) -> Result<Self, String> {
        if key >= 0 {
            return Err("无效的临时设备窗口".into());
        }
        Self::build(root, key, browser)
    }
    /// Call only after the Core has accepted a device lease for this
    /// (workspace, session, window). Keep the user's page after the turn.
    pub fn for_browser_session(root: &std::path::Path, id: i64) -> Result<Self, String> {
        if id <= 0 {
            return Err("无效的浏览器会话".into());
        }
        Self::build(root, id, true)
    }
    fn build(root: &std::path::Path, key: i64, browser: bool) -> Result<Self, String> {
        use agent_capabilities::{DesktopCtx, UiCtx, WorkspaceCtx, WorkspacePaths};
        if crate::profile::headless() {
            return Err("无效的设备窗口".into());
        }
        let cancel = Arc::new(AtomicBool::new(false));
        let mut ctx = NativeContext {
            ext: Extensions::default(),
            cancel: cancel.clone(),
        }
        .with_workspace(root);
        ctx.install_paths(agent_paths::AppPaths::new(
            root.to_owned(),
            root.to_owned(),
            crate::profile::workspace_dir_name(),
        ));
        ctx.ext.insert(Arc::new(
            agent_tools_computer::screenshot::ScreenshotFiles::default(),
        ));
        let mut tools = std::collections::HashMap::new();
        let mut register = |spec: ToolSpec<NativeContext>| {
            tools.insert(spec.name, spec);
        };
        crate::control::install(&mut ctx);
        let mut page = None;
        let mut desktop = None;
        if browser {
            let task = crate::browser::managed_page(&mut ctx, root, key)
                .ok_or("浏览器未启用或禁止智能体操作")?;
            crate::browser::specs(|_| true, |spec| register(crate::control::guarded(spec)));
            page = Some((root.to_owned(), key, task));
        } else {
            if !crate::desktop::settings().enabled {
                return Err("电脑控制已关闭".into());
            }
            ctx = ctx
                .with_desktop(agent_computer::detect_backend())
                .with_ui_backend(agent_computer::ui::detect_backend());
            let control = WindowLease(cancel.clone());
            desktop = Some(crate::desktop::DesktopSession::install(&mut register, control).turn());
            register(crate::control::guarded(agent_tools_computer::ui::spec()));
            register(crate::desktop::screenshot_spec());
        }
        Ok(Self {
            root: root.to_owned(),
            cancel,
            page,
            _desktop: desktop,
            tools,
            ctx: Arc::new(ctx),
        })
    }
    pub fn stopped(&self) -> bool {
        self.cancel.load(Ordering::Acquire)
            || if let Some((_, _, task)) = &self.page {
                !crate::browser::agent_enabled() || !task.active()
            } else {
                !crate::desktop::settings().enabled
            }
    }
    pub fn stop(&self) {
        self.cancel.store(true, Ordering::Release)
    }
    pub async fn execute(&self, name: &str, args: Value) -> Result<Output, String> {
        if self.stopped() || !allowed(self.page.is_some(), name) {
            return Err("设备操作不可用".into());
        }
        let spec = self.tools.get(name).ok_or("未知设备操作")?;
        // Core validates and approves the operation before handing it off.
        // Only this window can check its OS input permission. Recheck stop
        // after a platform prompt before delivering any native action.
        if let Some(review) = &spec.review {
            let check = review(&args, &self.ctx);
            if let Some(reason) = check.deny {
                return Err(reason);
            }
            if let Some(prepare) = check.prepare {
                prepare.await?;
                if self.stopped() {
                    return Err("设备操作已停止".into());
                }
            }
        }
        let output = (spec.exec)(args, self.ctx.clone())
            .await
            .map_err(|e| e.to_string())?;
        if self.stopped() {
            return Err("设备操作已停止".into());
        }
        Output::from_tool(&self.root, output)
    }
}
impl Drop for NativeTurn {
    fn drop(&mut self) {
        self.stop();
        if let Some((root, key, _)) = &self.page {
            if *key < 0 {
                crate::browser::remove(root, Some(*key));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop::InputControl;

    #[test]
    fn native_stop_revokes_input_and_observation_in_the_bound_tool_context() {
        let lease = WindowLease(Arc::new(AtomicBool::new(false)));
        let ctx = NativeContext {
            ext: Extensions::default(),
            cancel: lease.0.clone(),
        };
        let observation = Some(("ui_snapshot", true));
        assert!(lease.input_permission("type", observation).is_some());
        lease.clone().stop();
        assert!(lease.input_permission("type", observation).is_none());
        assert!(lease.input_permission("launch", None).is_none());
        assert!(ctx.cancel_flag().unwrap().load(Ordering::Acquire));
    }
}
