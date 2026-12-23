//! husk-host — the host layer that assembles `agent-kernel` into a running
//! product: session actors, command surface, agent modes and sandbox
//! preferences. Kernel stays a pure engine; everything with product semantics
//! lives here.

pub mod browser;
mod checkpoint;
pub mod child_route;
pub mod code_mode;
pub mod command;
pub mod commands;
mod context_breakdown;
mod control;
pub mod desktop;
pub mod execution_view;
pub mod link_policy;
pub mod links;
mod live_context;
pub mod mode;
pub mod office;
pub mod orch;
pub mod plugins;
pub mod prefs;
pub mod repeat_guard;
pub mod rules;
pub mod sandbox_prefs;
pub mod session;
pub mod session_manager;
pub mod subagents;
pub mod todo_store;
