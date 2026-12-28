//! Opt-in desktop observation configuration.

use serde::{Deserialize, Serialize};

/// Configuration for the read-only `desktop_use` tool. Disabled by default
/// because it reads other applications' windows and captures screenshots.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DesktopConfig {
    /// Register the `desktop_use` tool when true.
    #[serde(default)]
    pub enabled: bool,
}
