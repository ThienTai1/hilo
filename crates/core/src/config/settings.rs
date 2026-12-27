//! Presentation preferences and local storage configuration.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use super::defaults::default_true;
use super::keybindings::KeyBindingsConfig;
use super::theme::{CustomTheme, Theme};

/// User-facing presentation preferences stored under `[settings]`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SettingsConfig {
    #[serde(default)]
    pub theme: Theme,
    /// Overrides used when `theme` is `custom`; omitted tokens inherit `base`.
    #[serde(default)]
    pub custom_theme: CustomTheme,
    /// Start sessions with the reasoning view visible. Runtime toggling via
    /// Ctrl+T or `/reasoning` does not rewrite the file.
    #[serde(default)]
    pub show_reasoning: bool,
    /// Show the context-window usage next to endpoint/model in the TUI header.
    #[serde(default = "default_true")]
    pub show_context_usage: bool,
    /// Keep the transcript pinned to the newest output as it streams.
    #[serde(default = "default_true")]
    pub auto_scroll: bool,
    /// Configurable TUI shortcuts.
    #[serde(default)]
    pub keybindings: KeyBindingsConfig,
}

impl Default for SettingsConfig {
    fn default() -> Self {
        Self {
            theme: Theme::Dark,
            custom_theme: CustomTheme::default(),
            show_reasoning: false,
            show_context_usage: true,
            auto_scroll: true,
            keybindings: KeyBindingsConfig::default(),
        }
    }
}

/// Where local session data lives.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct StorageConfig {
    /// Override the default `~/.local/share/hilo/sessions` location.
    #[serde(default)]
    pub sessions_dir: Option<PathBuf>,
}
