//! husk-host — the host layer that assembles `agent-kernel` into a running
//! product: session actors, command surface, agent modes and sandbox
//! preferences. Kernel stays a pure engine; everything with product semantics
//! lives here.

pub mod admission;
pub mod automations;
pub mod browser;
mod capabilities;
mod checkpoint;
pub mod child_route;
pub mod code_mode;
pub mod command;
pub mod commands;
mod context_breakdown;
mod control;
pub mod desktop;
pub mod device;
pub mod execution_view;
pub mod external;
pub mod link_policy;
pub mod links;
mod live_context;
pub mod mode;
pub mod office;
pub mod orch;
pub mod plugins;
pub mod prefs;
pub mod profile;
pub mod repeat_guard;
mod request_inspector;
pub mod rules;
pub mod runtime;
pub mod sandbox_prefs;
pub mod session;
pub mod session_manager;
pub mod subagents;
pub mod todo_store;
mod tool_loading;
mod tool_text;

pub use husk_coding::skill;

#[cfg(test)]
husk_store::isolate_test_storage!();
