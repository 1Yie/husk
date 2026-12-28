//! Process-only actor messages carry live capabilities and never cross IPC.
pub use husk_ipc::command::{workspace_paths_match, SessionTarget};
pub type UiCommand = husk_ipc::command::SessionCommand<Internal>;

#[derive(Debug, Clone)]
pub enum Internal {
    /// Internal two-phase shutdown barrier. The sender is never accepted over IPC.
    Freeze(std::sync::mpsc::SyncSender<Result<tokio::sync::oneshot::Sender<()>, String>>),
    HostExecution(std::sync::Arc<crate::code_mode::HostExecutionRequest>),
    DevicePrompt {
        text: String,
        link: std::sync::Arc<crate::device::Link>,
    },
    /// Only created after the acceptance record is synced by the core.
    Admitted {
        caller: Option<String>,
        request: husk_store::Receipt,
        lease: std::sync::Arc<husk_store::RequestLease>,
        link: Option<std::sync::Arc<crate::device::Link>>,
    },
    /// Wake the actor to apply the latest durable preference between turns.
    SetFastMode,
    /// A draft must see the effects of earlier queued settings before its first turn.
    SettingsApplied(std::sync::mpsc::SyncSender<()>),
    /// Persist the gate already changed by the live dispatch path.
    PersistPermissionMode,
    /// Wake the actor after the manager commits an enqueue during a turn.
    DrainQueue,
}
