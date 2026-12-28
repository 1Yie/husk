//! Embedded browser bindings and the Core's foreground-only tool catalog.
use agent_kernel::tools::{registry::ToolSpec, ToolCtx, ToolRegistry};
use husk_device::browser::bind;
pub(crate) use husk_device::browser::{agent_enabled, begin_page_task, deactivate};
pub use husk_device::browser::{
    allowed_web_url, apply, current, enabled, hide_page, init, peek_slot, remove, shutdown, slot,
    Config, PageReply, Slot, CURSOR_SCRIPT, SCRIPT,
};
use std::sync::Arc;

pub(crate) fn install(registry: &mut ToolRegistry, ctx: &mut ToolCtx, id: i64) {
    if let Some(available) = bind(ctx, id) {
        ctx.ext
            .insert(Arc::new(husk_coding::policy::BrowserAvailable(Box::new(
                available,
            ))));
        specs(|spec| registry.register(crate::tool_text::builtin(crate::control::guarded(spec))));
    }
}

pub(crate) fn specs(register: impl FnMut(ToolSpec)) {
    husk_device::browser::specs(|ctx: &ToolCtx| ctx.depth == 0, register)
}

#[cfg(test)]
mod tests;
