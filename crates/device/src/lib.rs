//! Foreground devices for an explicitly authorized turn. Neither the
//! session actor nor its storage is needed by the desktop process.
pub mod browser;
pub mod control;
pub mod desktop;
mod native;
pub mod output;

pub use husk_private_fs::profile;
pub use native::{DeliveryGuard, NativeTurn};
pub use output::Output;

/// A read-only claim from an existing live lease. Deliberately absent
/// from the tool allowlists, registry and diagnostic command surface.
pub const WINDOW_UPDATE: &str = "window_update";

pub fn allowed(browser: bool, name: &str) -> bool {
    if browser {
        matches!(
            name,
            "browser_open"
                | "browser_tabs"
                | "browser_navigate"
                | "browser_snapshot"
                | "browser_find"
                | "browser_wait"
                | "browser_extract"
                | "browser_act"
                | "browser_screenshot"
                | "browser_download"
                | "browser_upload"
        )
    } else {
        matches!(name, "computer" | "ui_snapshot" | "screenshot")
    }
}

/// The environment pinned by a literal slash command, if any.
pub fn target(text: &str) -> Option<bool> {
    use crate::control::Target;
    match crate::control::requested(text) {
        Target::Browser => Some(true),
        Target::Desktop => Some(false),
        _ => None,
    }
}
