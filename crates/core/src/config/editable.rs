//! Presentation-neutral settings snapshot editable from the TUI.

use crate::error::{HiloError, Result};

use super::Config;
use super::defaults::{
    default_approval_timeout_secs, default_max_tool_iterations, default_max_tool_output_bytes,
    default_max_turn_secs, default_program_max_output_bytes, default_program_max_tool_calls,
    default_program_timeout_secs, default_read_limit_lines, default_tool_timeout_secs,
};
use super::endpoint::normalize_endpoint_base_url;
use super::keybindings::KeyBindingsConfig;
use super::runtime::ToolMode;
use super::theme::{CustomTheme, Theme};

/// The configuration values the TUI settings screen can edit. This is a
/// presentation-neutral snapshot: Agent Core still owns validation and
/// persistence through [`Config`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditableSettings {
    /// Base URL of the active endpoint; editable to point Ollama at another device.
    pub base_url: String,
    pub thinking: bool,
    /// Thinking effort (`low`/`high`/`max`) for providers that support one.
    pub thinking_effort: Option<String>,
    pub tool_mode: ToolMode,
    pub theme: Theme,
    pub custom_theme: Box<CustomTheme>,
    pub show_reasoning: bool,
    pub show_context_usage: bool,
    pub auto_scroll: bool,
    pub keybindings: Box<KeyBindingsConfig>,
    pub max_tool_iterations: usize,
    pub max_turn_secs: u64,
    pub tool_timeout_secs: u64,
    pub max_tool_output_bytes: usize,
    pub read_limit_lines: usize,
    pub approval_timeout_secs: u64,
    pub program_timeout_secs: u64,
    pub program_max_tool_calls: usize,
    pub program_max_output_bytes: usize,
    pub allow_repo_reads: bool,
    pub allow_repo_writes: bool,
    pub allow_outside_repo: bool,
    pub auto_approve_shell: bool,
    pub auto_approve_destructive: bool,
}

impl Default for EditableSettings {
    fn default() -> Self {
        Self {
            base_url: "http://localhost:11434".to_string(),
            thinking: false,
            thinking_effort: None,
            tool_mode: ToolMode::Direct,
            theme: Theme::Dark,
            custom_theme: Box::default(),
            show_reasoning: false,
            show_context_usage: true,
            auto_scroll: true,
            keybindings: Box::new(KeyBindingsConfig::default()),
            max_tool_iterations: default_max_tool_iterations(),
            max_turn_secs: default_max_turn_secs(),
            tool_timeout_secs: default_tool_timeout_secs(),
            max_tool_output_bytes: default_max_tool_output_bytes(),
            read_limit_lines: default_read_limit_lines(),
            approval_timeout_secs: default_approval_timeout_secs(),
            program_timeout_secs: default_program_timeout_secs(),
            program_max_tool_calls: default_program_max_tool_calls(),
            program_max_output_bytes: default_program_max_output_bytes(),
            allow_repo_reads: true,
            allow_repo_writes: true,
            allow_outside_repo: false,
            auto_approve_shell: false,
            auto_approve_destructive: false,
        }
    }
}

impl EditableSettings {
    pub fn from_config(config: &Config, endpoint: &str) -> Self {
        let endpoint = config.endpoint(endpoint);
        Self {
            base_url: endpoint
                .map(|endpoint| endpoint.base_url.clone())
                .unwrap_or_else(|| "http://localhost:11434".to_string()),
            thinking: endpoint.map(|endpoint| endpoint.thinking).unwrap_or(false),
            thinking_effort: endpoint.and_then(|endpoint| endpoint.thinking_effort.clone()),
            tool_mode: config.runtime.tool_mode,
            theme: config.settings.theme,
            custom_theme: Box::new(config.settings.custom_theme.clone()),
            show_reasoning: config.settings.show_reasoning,
            show_context_usage: config.settings.show_context_usage,
            auto_scroll: config.settings.auto_scroll,
            keybindings: Box::new(config.settings.keybindings.clone()),
            max_tool_iterations: config.runtime.max_tool_iterations,
            max_turn_secs: config.runtime.max_turn_secs,
            tool_timeout_secs: config.runtime.tool_timeout_secs,
            max_tool_output_bytes: config.runtime.max_tool_output_bytes,
            read_limit_lines: config.runtime.read_limit_lines,
            approval_timeout_secs: config.runtime.approval_timeout_secs,
            program_timeout_secs: config.runtime.program_timeout_secs,
            program_max_tool_calls: config.runtime.program_max_tool_calls,
            program_max_output_bytes: config.runtime.program_max_output_bytes,
            allow_repo_reads: config.permissions.allow_repo_reads,
            allow_repo_writes: config.permissions.allow_repo_writes,
            allow_outside_repo: config.permissions.allow_outside_repo,
            auto_approve_shell: config.permissions.auto_approve_shell,
            auto_approve_destructive: config.permissions.auto_approve_destructive,
        }
    }

    /// Apply this snapshot to a config, validating bounds and the endpoint.
    pub fn apply(&self, config: &mut Config, endpoint: &str) -> Result<()> {
        let positive: [(&str, usize); 7] = [
            (
                "tool_timeout_secs",
                usize::try_from(self.tool_timeout_secs).unwrap_or(usize::MAX),
            ),
            ("max_tool_output_bytes", self.max_tool_output_bytes),
            ("read_limit_lines", self.read_limit_lines),
            (
                "approval_timeout_secs",
                usize::try_from(self.approval_timeout_secs).unwrap_or(usize::MAX),
            ),
            (
                "program_timeout_secs",
                usize::try_from(self.program_timeout_secs).unwrap_or(usize::MAX),
            ),
            ("program_max_tool_calls", self.program_max_tool_calls),
            ("program_max_output_bytes", self.program_max_output_bytes),
        ];
        for (name, value) in positive {
            if value == 0 {
                return Err(HiloError::Config(format!("{name} must be at least 1")));
            }
        }

        let runtime = &mut config.runtime;
        runtime.max_tool_iterations = self.max_tool_iterations;
        runtime.max_turn_secs = self.max_turn_secs;
        runtime.tool_timeout_secs = self.tool_timeout_secs;
        runtime.max_tool_output_bytes = self.max_tool_output_bytes;
        runtime.read_limit_lines = self.read_limit_lines;
        runtime.approval_timeout_secs = self.approval_timeout_secs;
        runtime.program_timeout_secs = self.program_timeout_secs;
        runtime.program_max_tool_calls = self.program_max_tool_calls;
        runtime.program_max_output_bytes = self.program_max_output_bytes;
        runtime.tool_mode = self.tool_mode;

        config.settings.theme = self.theme;
        config.settings.custom_theme = (*self.custom_theme).clone();
        config.settings.show_reasoning = self.show_reasoning;
        config.settings.show_context_usage = self.show_context_usage;
        config.settings.auto_scroll = self.auto_scroll;
        self.keybindings.validate()?;
        config.settings.keybindings = (*self.keybindings).clone();

        config.permissions.allow_repo_reads = self.allow_repo_reads;
        config.permissions.allow_repo_writes = self.allow_repo_writes;
        config.permissions.allow_outside_repo = self.allow_outside_repo;
        config.permissions.auto_approve_shell = self.auto_approve_shell;
        config.permissions.auto_approve_destructive = self.auto_approve_destructive;

        let endpoint_config = config.endpoints.iter_mut().find(|e| e.name == endpoint);
        let Some(endpoint_config) = endpoint_config else {
            return Err(HiloError::Config(format!("unknown endpoint '{endpoint}'")));
        };
        endpoint_config.base_url =
            normalize_endpoint_base_url(endpoint_config.provider, &self.base_url);
        endpoint_config.thinking = self.thinking;
        endpoint_config.thinking_effort = self
            .thinking_effort
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string);

        config.validate()
    }
}
