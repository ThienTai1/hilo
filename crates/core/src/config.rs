use std::{
    env, fs,
    path::{Path, PathBuf},
    time::Duration,
};

use serde::{Deserialize, Serialize};

use crate::error::{HiloError, Result};
use crate::permission::PermissionRule;

/// Provider/protocol compatibility mode for an endpoint.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ProviderKind {
    #[serde(rename = "ollama")]
    Ollama,
    #[serde(rename = "openai", alias = "openai-compatible")]
    OpenAi,
    #[serde(rename = "openrouter")]
    OpenRouter,
    #[serde(rename = "anthropic")]
    Anthropic,
    #[serde(rename = "openai-codex", alias = "codex", alias = "chatgpt")]
    OpenAiCodex,
    #[serde(rename = "google", alias = "gemini")]
    Google,
    #[serde(rename = "github-copilot", alias = "copilot")]
    GitHubCopilot,
}

impl ProviderKind {
    pub fn as_str(self) -> &'static str {
        match self {
            ProviderKind::Ollama => "ollama",
            ProviderKind::OpenAi => "openai",
            ProviderKind::OpenRouter => "openrouter",
            ProviderKind::Anthropic => "anthropic",
            ProviderKind::OpenAiCodex => "openai-codex",
            ProviderKind::Google => "google",
            ProviderKind::GitHubCopilot => "github-copilot",
        }
    }

    /// Base URL used when an endpoint omits `base_url`.
    pub fn default_base_url(self) -> &'static str {
        match self {
            ProviderKind::Ollama => "http://localhost:11434",
            ProviderKind::OpenAi => "https://api.openai.com/v1",
            ProviderKind::OpenRouter => "https://openrouter.ai/api/v1",
            ProviderKind::Anthropic => "https://api.anthropic.com",
            ProviderKind::OpenAiCodex => "https://chatgpt.com/backend-api",
            ProviderKind::Google => "https://generativelanguage.googleapis.com",
            ProviderKind::GitHubCopilot => "https://api.individual.githubcopilot.com",
        }
    }

    /// Provider id used by `auth.json` and login/logout commands, if this
    /// endpoint needs credentials.
    pub fn auth_provider_id(self) -> Option<&'static str> {
        match self {
            ProviderKind::Ollama => None,
            ProviderKind::OpenAi => Some("openai"),
            ProviderKind::OpenRouter => Some("openrouter"),
            ProviderKind::Anthropic => Some("anthropic"),
            ProviderKind::OpenAiCodex => Some("openai-codex"),
            ProviderKind::Google => Some("google"),
            ProviderKind::GitHubCopilot => Some("github-copilot"),
        }
    }
}

/// A single configured model endpoint.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EndpointConfig {
    pub name: String,
    pub provider: ProviderKind,
    /// API root. May be omitted; each provider fills in its public default.
    #[serde(default)]
    pub base_url: String,
    pub model: String,
    /// Name of the environment variable holding the credential, if any.
    #[serde(default)]
    pub api_key_env: Option<String>,
    #[serde(default = "default_timeout_secs")]
    pub timeout_secs: u64,
    #[serde(default = "default_max_tokens")]
    pub max_tokens: u32,
    /// Request and surface model reasoning where the provider supports it.
    /// For Ollama this sends `think: true`; reasoning-capable OpenAI-compatible
    /// servers stream `reasoning_content` on their own.
    #[serde(default)]
    pub thinking: bool,
    /// Optional model context-window size for the TUI usage display.
    #[serde(default)]
    pub context_window: Option<usize>,
    /// Optional input price in USD per million tokens. When either price is
    /// set, it overrides the built-in estimate table for hosted providers.
    #[serde(default)]
    pub input_cost_per_million: Option<f64>,
    /// Optional output price in USD per million tokens.
    #[serde(default)]
    pub output_cost_per_million: Option<f64>,
}

/// Per-token pricing used to estimate spend for hosted providers.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TokenPricing {
    pub input_per_million: f64,
    pub output_per_million: f64,
}

impl TokenPricing {
    pub fn estimate(&self, input_tokens: u64, output_tokens: u64) -> f64 {
        input_tokens as f64 / 1_000_000.0 * self.input_per_million
            + output_tokens as f64 / 1_000_000.0 * self.output_per_million
    }
}

impl EndpointConfig {
    /// Resolve pricing for cost estimates. Explicit per-endpoint prices win;
    /// otherwise a small built-in table covers common hosted models. Local
    /// Ollama endpoints have no cost estimate.
    pub fn pricing(&self) -> Option<TokenPricing> {
        if self.input_cost_per_million.is_some() || self.output_cost_per_million.is_some() {
            let input = self.input_cost_per_million.unwrap_or(0.0);
            let output = self.output_cost_per_million.unwrap_or(0.0);
            if input.is_finite() && output.is_finite() && input >= 0.0 && output >= 0.0 {
                return Some(TokenPricing {
                    input_per_million: input,
                    output_per_million: output,
                });
            }
            return None;
        }
        if self.provider == ProviderKind::Ollama {
            return None;
        }
        default_model_pricing(&self.model)
    }

    pub fn timeout(&self) -> Duration {
        Duration::from_secs(self.timeout_secs)
    }

    /// Resolve the credential from the configured environment variable.
    pub fn api_key(&self) -> Option<String> {
        self.api_key_env
            .as_ref()
            .and_then(|name| env::var(name).ok())
            .filter(|value| !value.trim().is_empty())
    }
}

/// Approximate list prices (USD per million tokens) for common hosted models.
/// Values are estimates only and can always be overridden per endpoint.
fn default_model_pricing(model: &str) -> Option<TokenPricing> {
    let lower = model.trim().to_ascii_lowercase();
    let name = lower.rsplit('/').next().unwrap_or(&lower);
    let table: &[(&str, f64, f64)] = &[
        ("gpt-4o-mini", 0.15, 0.60),
        ("gpt-4o", 2.50, 10.0),
        ("gpt-4.1-mini", 0.40, 1.60),
        ("gpt-4.1-nano", 0.10, 0.40),
        ("gpt-4.1", 2.00, 8.00),
        ("gpt-5-mini", 0.25, 2.00),
        ("gpt-5", 1.25, 10.0),
        ("o4-mini", 1.10, 4.40),
        ("o3-mini", 1.10, 4.40),
        ("o3", 2.00, 8.00),
        ("claude-opus", 15.0, 75.0),
        ("claude-sonnet", 3.0, 15.0),
        ("claude-haiku", 0.80, 4.0),
        ("gemini-2.5-pro", 1.25, 10.0),
        ("gemini-2.5-flash", 0.30, 2.50),
        ("gemini-2.0-flash", 0.10, 0.40),
        ("gemini-1.5-pro", 1.25, 5.0),
        ("gemini-1.5-flash", 0.075, 0.30),
    ];
    table
        .iter()
        .find(|(needle, _, _)| name.contains(needle))
        .map(|(_, input, output)| TokenPricing {
            input_per_million: *input,
            output_per_million: *output,
        })
}

/// How the model reaches the tools.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ToolMode {
    /// Advertise every tool and execute one call per turn.
    #[default]
    Direct,
    /// Advertise a single `execute` tool that runs a script calling the other
    /// tools as functions (Code Mode).
    Code,
}

impl ToolMode {
    pub fn as_str(self) -> &'static str {
        match self {
            ToolMode::Direct => "direct",
            ToolMode::Code => "code",
        }
    }

    pub fn next(self) -> Self {
        match self {
            ToolMode::Direct => ToolMode::Code,
            ToolMode::Code => ToolMode::Direct,
        }
    }

    pub fn previous(self) -> Self {
        self.next()
    }
}

/// Limits that keep a single agent run from running away.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RuntimeConfig {
    #[serde(default = "default_max_tool_iterations")]
    pub max_tool_iterations: usize,
    #[serde(default = "default_max_turn_secs")]
    pub max_turn_secs: u64,
    #[serde(default = "default_tool_timeout_secs")]
    pub tool_timeout_secs: u64,
    #[serde(default = "default_max_tool_output_bytes")]
    pub max_tool_output_bytes: usize,
    /// Never send the whole repository; cap how much a single read can return.
    #[serde(default = "default_read_limit_lines")]
    pub read_limit_lines: usize,
    /// How long an approval prompt may wait before it is rejected.
    #[serde(default = "default_approval_timeout_secs")]
    pub approval_timeout_secs: u64,
    /// Advertise the tools directly, or behind a single scripted `execute` tool.
    #[serde(default)]
    pub tool_mode: ToolMode,
    /// Wall-clock budget for one script, excluding time spent inside tool calls.
    #[serde(default = "default_program_timeout_secs")]
    pub program_timeout_secs: u64,
    /// Maximum number of tool calls one script may make.
    #[serde(default = "default_program_max_tool_calls")]
    pub program_max_tool_calls: usize,
    /// Cap on the text a script can return to the model.
    #[serde(default = "default_program_max_output_bytes")]
    pub program_max_output_bytes: usize,
    /// Output-token budget for a compaction summary. On an empty-summary
    /// result compaction retries once with the larger of this value and the
    /// endpoint's configured `max_tokens`, so the retry never shrinks the
    /// provider default. Set to 0 to disable the retry override.
    #[serde(default = "default_compaction_max_tokens")]
    pub compaction_max_tokens: u32,
    /// Base delay before retrying a transient provider failure. Doubles on
    /// each retry (2s, 4s, 8s by default; at most 3 retries). Set to 0 in
    /// tests to disable the backoff sleep.
    #[serde(default = "default_provider_retry_delay_ms")]
    pub provider_retry_delay_ms: u64,
    /// Opt-in OS sandbox for `bash`. Defaults to off (commands run with your
    /// normal user permissions).
    #[serde(default)]
    pub shell_sandbox: ShellSandboxMode,
}

/// How shell commands are confined by the optional OS sandbox.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShellSandboxMode {
    /// Run shell commands directly, as before.
    #[default]
    Off,
    /// Restrict shell writes to the repository root and temp directories.
    Repo,
}

impl ShellSandboxMode {
    pub fn as_str(self) -> &'static str {
        match self {
            ShellSandboxMode::Off => "off",
            ShellSandboxMode::Repo => "repo",
        }
    }

    pub fn is_repo(self) -> bool {
        matches!(self, ShellSandboxMode::Repo)
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "off" | "none" | "disabled" | "0" | "false" | "no" => Some(ShellSandboxMode::Off),
            "repo" | "repo-only" | "repo_only" | "on" | "enabled" | "1" | "true" | "yes" => {
                Some(ShellSandboxMode::Repo)
            }
            _ => None,
        }
    }
}

/// Centralised, risk-based approval settings.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PermissionConfig {
    #[serde(default = "default_true")]
    pub allow_repo_reads: bool,
    #[serde(default = "default_true")]
    pub allow_repo_writes: bool,
    #[serde(default)]
    pub allow_outside_repo: bool,
    #[serde(default)]
    pub auto_approve_shell: bool,
    #[serde(default)]
    pub auto_approve_destructive: bool,
    /// Persistent tool/risk rules saved from approval prompts or the
    /// permissions modal. Rules only upgrade `Ask` to `Allow`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rules: Vec<PermissionRule>,
}

/// Terminal color palette selected in the TUI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Theme {
    #[default]
    Dark,
    Light,
    HighContrast,
    /// Preset selected by [`CustomTheme::base`] with per-token overrides.
    Custom,
}

impl Theme {
    pub fn as_str(self) -> &'static str {
        match self {
            Theme::Dark => "dark",
            Theme::Light => "light",
            Theme::HighContrast => "high_contrast",
            Theme::Custom => "custom",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Theme::Dark => "dark",
            Theme::Light => "light",
            Theme::HighContrast => "high contrast",
            Theme::Custom => "custom",
        }
    }

    pub fn next(self) -> Self {
        match self {
            Theme::Dark => Theme::Light,
            Theme::Light => Theme::HighContrast,
            Theme::HighContrast => Theme::Custom,
            Theme::Custom => Theme::Dark,
        }
    }

    pub fn previous(self) -> Self {
        match self {
            Theme::Dark => Theme::Custom,
            Theme::Light => Theme::Dark,
            Theme::HighContrast => Theme::Light,
            Theme::Custom => Theme::HighContrast,
        }
    }
}

/// Parsed representation of a theme color string from the configuration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ThemeColorValue {
    /// A named ANSI/basic color, normalized to lowercase snake_case.
    Named(String),
    /// A 256-color palette index.
    Indexed(u8),
    /// A 24-bit RGB color.
    Rgb(u8, u8, u8),
}

/// Parse a configured color: a supported color name, `indexed:N`, or
/// `#RGB` / `#RRGGBB` hex. Returns `None` when the value is invalid.
pub fn parse_theme_color(raw: &str) -> Option<ThemeColorValue> {
    let value = raw.trim();
    if value.is_empty() {
        return None;
    }
    if let Some(hex) = value.strip_prefix('#') {
        return parse_hex_color(hex).map(|(r, g, b)| ThemeColorValue::Rgb(r, g, b));
    }
    if let Some(index) = value
        .strip_prefix("indexed:")
        .or_else(|| value.strip_prefix("indexed_"))
    {
        return index.parse::<u8>().ok().map(ThemeColorValue::Indexed);
    }
    let name = value.to_ascii_lowercase().replace(['-', ' '], "_");
    let normalized = match name.as_str() {
        "grey" | "gray" => "gray",
        "darkgrey" | "dark_gray" | "darkgray" => "dark_gray",
        "lightred" | "light_red" => "light_red",
        "lightgreen" | "light_green" => "light_green",
        "lightyellow" | "light_yellow" => "light_yellow",
        "lightblue" | "light_blue" => "light_blue",
        "lightmagenta" | "light_magenta" => "light_magenta",
        "lightcyan" | "light_cyan" => "light_cyan",
        "black" | "red" | "green" | "yellow" | "blue" | "magenta" | "cyan" | "white" => {
            name.as_str()
        }
        _ => return None,
    };
    Some(ThemeColorValue::Named(normalized.to_string()))
}

fn parse_hex_color(hex: &str) -> Option<(u8, u8, u8)> {
    if !hex.is_ascii() {
        return None;
    }
    if hex.len() == 3 {
        let mut values = [0u8; 3];
        for (index, character) in hex.chars().enumerate() {
            let digit = character.to_digit(16)? as u8;
            values[index] = digit * 17;
        }
        return Some((values[0], values[1], values[2]));
    }
    if hex.len() != 6 {
        return None;
    }
    let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
    let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
    let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
    Some((r, g, b))
}

/// The semantic color tokens a custom theme can override.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThemeColorKey {
    Accent,
    User,
    Assistant,
    Reasoning,
    Warning,
    Error,
    Body,
    Muted,
    Strong,
    Link,
    Code,
    OnAccent,
    UserBackground,
    ReasoningBackground,
    SelectionBackground,
    CodeBackground,
    DiffBackground,
    ToolDoneBackground,
    ToolRunningBackground,
    ToolErrorBackground,
    ToolCancelledBackground,
}

impl ThemeColorKey {
    pub const ALL: [ThemeColorKey; 21] = [
        ThemeColorKey::Accent,
        ThemeColorKey::User,
        ThemeColorKey::Assistant,
        ThemeColorKey::Reasoning,
        ThemeColorKey::Warning,
        ThemeColorKey::Error,
        ThemeColorKey::Body,
        ThemeColorKey::Muted,
        ThemeColorKey::Strong,
        ThemeColorKey::Link,
        ThemeColorKey::Code,
        ThemeColorKey::OnAccent,
        ThemeColorKey::UserBackground,
        ThemeColorKey::ReasoningBackground,
        ThemeColorKey::SelectionBackground,
        ThemeColorKey::CodeBackground,
        ThemeColorKey::DiffBackground,
        ThemeColorKey::ToolDoneBackground,
        ThemeColorKey::ToolRunningBackground,
        ThemeColorKey::ToolErrorBackground,
        ThemeColorKey::ToolCancelledBackground,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            ThemeColorKey::Accent => "accent",
            ThemeColorKey::User => "user",
            ThemeColorKey::Assistant => "assistant",
            ThemeColorKey::Reasoning => "reasoning",
            ThemeColorKey::Warning => "warning",
            ThemeColorKey::Error => "error",
            ThemeColorKey::Body => "body",
            ThemeColorKey::Muted => "muted",
            ThemeColorKey::Strong => "strong",
            ThemeColorKey::Link => "link",
            ThemeColorKey::Code => "code",
            ThemeColorKey::OnAccent => "on_accent",
            ThemeColorKey::UserBackground => "user_background",
            ThemeColorKey::ReasoningBackground => "reasoning_background",
            ThemeColorKey::SelectionBackground => "selection_background",
            ThemeColorKey::CodeBackground => "code_background",
            ThemeColorKey::DiffBackground => "diff_background",
            ThemeColorKey::ToolDoneBackground => "tool_done_background",
            ThemeColorKey::ToolRunningBackground => "tool_running_background",
            ThemeColorKey::ToolErrorBackground => "tool_error_background",
            ThemeColorKey::ToolCancelledBackground => "tool_cancelled_background",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            ThemeColorKey::Accent => "accent",
            ThemeColorKey::User => "user",
            ThemeColorKey::Assistant => "assistant",
            ThemeColorKey::Reasoning => "reasoning",
            ThemeColorKey::Warning => "warning",
            ThemeColorKey::Error => "error",
            ThemeColorKey::Body => "body text",
            ThemeColorKey::Muted => "muted text",
            ThemeColorKey::Strong => "strong text",
            ThemeColorKey::Link => "links",
            ThemeColorKey::Code => "code text",
            ThemeColorKey::OnAccent => "text on accent",
            ThemeColorKey::UserBackground => "user message background",
            ThemeColorKey::ReasoningBackground => "reasoning background",
            ThemeColorKey::SelectionBackground => "selected line background",
            ThemeColorKey::CodeBackground => "code block background",
            ThemeColorKey::DiffBackground => "diff background",
            ThemeColorKey::ToolDoneBackground => "tool done background",
            ThemeColorKey::ToolRunningBackground => "tool running background",
            ThemeColorKey::ToolErrorBackground => "tool error background",
            ThemeColorKey::ToolCancelledBackground => "tool cancelled background",
        }
    }
}

/// Per-token overrides on top of a preset palette, enabled by
/// `theme = "custom"`. Omitted colors inherit from `base`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CustomTheme {
    #[serde(default)]
    pub base: Theme,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accent: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assistant: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub muted: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub strong: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on_accent: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_background: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_background: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selection_background: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code_background: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diff_background: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_done_background: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_running_background: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_error_background: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_cancelled_background: Option<String>,
}

impl Default for CustomTheme {
    fn default() -> Self {
        Self {
            base: Theme::Dark,
            accent: None,
            user: None,
            assistant: None,
            reasoning: None,
            warning: None,
            error: None,
            body: None,
            muted: None,
            strong: None,
            link: None,
            code: None,
            on_accent: None,
            user_background: None,
            reasoning_background: None,
            selection_background: None,
            code_background: None,
            diff_background: None,
            tool_done_background: None,
            tool_running_background: None,
            tool_error_background: None,
            tool_cancelled_background: None,
        }
    }
}

impl CustomTheme {
    pub fn get(&self, key: ThemeColorKey) -> Option<&str> {
        match key {
            ThemeColorKey::Accent => self.accent.as_deref(),
            ThemeColorKey::User => self.user.as_deref(),
            ThemeColorKey::Assistant => self.assistant.as_deref(),
            ThemeColorKey::Reasoning => self.reasoning.as_deref(),
            ThemeColorKey::Warning => self.warning.as_deref(),
            ThemeColorKey::Error => self.error.as_deref(),
            ThemeColorKey::Body => self.body.as_deref(),
            ThemeColorKey::Muted => self.muted.as_deref(),
            ThemeColorKey::Strong => self.strong.as_deref(),
            ThemeColorKey::Link => self.link.as_deref(),
            ThemeColorKey::Code => self.code.as_deref(),
            ThemeColorKey::OnAccent => self.on_accent.as_deref(),
            ThemeColorKey::UserBackground => self.user_background.as_deref(),
            ThemeColorKey::ReasoningBackground => self.reasoning_background.as_deref(),
            ThemeColorKey::SelectionBackground => self.selection_background.as_deref(),
            ThemeColorKey::CodeBackground => self.code_background.as_deref(),
            ThemeColorKey::DiffBackground => self.diff_background.as_deref(),
            ThemeColorKey::ToolDoneBackground => self.tool_done_background.as_deref(),
            ThemeColorKey::ToolRunningBackground => self.tool_running_background.as_deref(),
            ThemeColorKey::ToolErrorBackground => self.tool_error_background.as_deref(),
            ThemeColorKey::ToolCancelledBackground => self.tool_cancelled_background.as_deref(),
        }
    }

    pub fn set(&mut self, key: ThemeColorKey, value: Option<String>) {
        let slot = match key {
            ThemeColorKey::Accent => &mut self.accent,
            ThemeColorKey::User => &mut self.user,
            ThemeColorKey::Assistant => &mut self.assistant,
            ThemeColorKey::Reasoning => &mut self.reasoning,
            ThemeColorKey::Warning => &mut self.warning,
            ThemeColorKey::Error => &mut self.error,
            ThemeColorKey::Body => &mut self.body,
            ThemeColorKey::Muted => &mut self.muted,
            ThemeColorKey::Strong => &mut self.strong,
            ThemeColorKey::Link => &mut self.link,
            ThemeColorKey::Code => &mut self.code,
            ThemeColorKey::OnAccent => &mut self.on_accent,
            ThemeColorKey::UserBackground => &mut self.user_background,
            ThemeColorKey::ReasoningBackground => &mut self.reasoning_background,
            ThemeColorKey::SelectionBackground => &mut self.selection_background,
            ThemeColorKey::CodeBackground => &mut self.code_background,
            ThemeColorKey::DiffBackground => &mut self.diff_background,
            ThemeColorKey::ToolDoneBackground => &mut self.tool_done_background,
            ThemeColorKey::ToolRunningBackground => &mut self.tool_running_background,
            ThemeColorKey::ToolErrorBackground => &mut self.tool_error_background,
            ThemeColorKey::ToolCancelledBackground => &mut self.tool_cancelled_background,
        };
        *slot = value;
    }

    pub fn validate(&self) -> Result<()> {
        if self.base == Theme::Custom {
            return Err(HiloError::Config(
                "settings.custom_theme.base must be dark, light, or high_contrast".to_string(),
            ));
        }
        for key in ThemeColorKey::ALL {
            if let Some(raw) = self.get(key)
                && parse_theme_color(raw).is_none()
            {
                return Err(HiloError::Config(format!(
                    "invalid theme color for '{}': '{raw}' (use a color name, indexed:N, or #RRGGBB)",
                    key.as_str()
                )));
            }
        }
        Ok(())
    }
}

/// A parsed key shortcut stored as a normalized `modifier+key` string.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyChord {
    pub control: bool,
    pub alt: bool,
    pub shift: bool,
    pub key: String,
}

impl KeyChord {
    /// Parse a shortcut such as `ctrl+f`, `alt+shift+left`, or `f2`. Plain
    /// typing keys are rejected so a binding cannot steal normal input.
    pub fn parse(raw: &str) -> Option<Self> {
        let raw = raw.trim();
        if raw.is_empty() {
            return None;
        }
        let mut control = false;
        let mut alt = false;
        let mut shift = false;
        let parts: Vec<&str> = raw.split('+').map(str::trim).collect();
        if parts.iter().any(|part| part.is_empty()) {
            return None;
        }
        let key_raw = *parts.last()?;
        for modifier in &parts[..parts.len() - 1] {
            match modifier.to_ascii_lowercase().as_str() {
                "ctrl" | "control" => {
                    if control {
                        return None;
                    }
                    control = true;
                }
                "alt" | "option" | "opt" => {
                    if alt {
                        return None;
                    }
                    alt = true;
                }
                "shift" => {
                    if shift {
                        return None;
                    }
                    shift = true;
                }
                _ => return None,
            }
        }
        let key = key_raw.to_ascii_lowercase();
        let valid_key = key.chars().count() == 1 && key.chars().all(|c| c.is_ascii_alphanumeric())
            || matches!(
                key.as_str(),
                "enter"
                    | "esc"
                    | "tab"
                    | "space"
                    | "backspace"
                    | "delete"
                    | "up"
                    | "down"
                    | "left"
                    | "right"
                    | "home"
                    | "end"
                    | "pageup"
                    | "pagedown"
                    | "f1"
                    | "f2"
                    | "f3"
                    | "f4"
                    | "f5"
                    | "f6"
                    | "f7"
                    | "f8"
                    | "f9"
                    | "f10"
                    | "f11"
                    | "f12"
            );
        if !valid_key {
            return None;
        }
        let is_function_key =
            key.starts_with('f') && key.len() > 1 && key[1..].chars().all(|c| c.is_ascii_digit());
        if !control && !alt && !is_function_key {
            return None;
        }
        Some(Self {
            control,
            alt,
            shift,
            key,
        })
    }
}

impl std::fmt::Display for KeyChord {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.control {
            write!(f, "ctrl+")?;
        }
        if self.alt {
            write!(f, "alt+")?;
        }
        if self.shift {
            write!(f, "shift+")?;
        }
        write!(f, "{}", self.key)
    }
}

impl Serialize for KeyChord {
    fn serialize<S>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        serializer.serialize_str(&self.to_string())
    }
}

impl<'de> Deserialize<'de> for KeyChord {
    fn deserialize<D>(deserializer: D) -> std::result::Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let raw = String::deserialize(deserializer)?;
        Self::parse(&raw).ok_or_else(|| {
            serde::de::Error::custom(format!(
                "invalid key binding '{raw}' (use modifier+key, e.g. ctrl+f)"
            ))
        })
    }
}

/// User-configurable TUI key bindings stored under `[settings.keybindings]`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyBindingsConfig {
    #[serde(default = "default_key_search")]
    pub search: KeyChord,
    #[serde(default = "default_key_copy_latest")]
    pub copy_latest: KeyChord,
    #[serde(default = "default_key_copy_code_block")]
    pub copy_code_block: KeyChord,
    #[serde(default = "default_key_toggle_reasoning")]
    pub toggle_reasoning: KeyChord,
    #[serde(default = "default_key_refresh")]
    pub refresh: KeyChord,
    #[serde(default = "default_key_interrupt")]
    pub interrupt: KeyChord,
    #[serde(default = "default_key_toggle_sidebar")]
    pub toggle_sidebar: KeyChord,
}

impl Default for KeyBindingsConfig {
    fn default() -> Self {
        Self {
            search: default_key_search(),
            copy_latest: default_key_copy_latest(),
            copy_code_block: default_key_copy_code_block(),
            toggle_reasoning: default_key_toggle_reasoning(),
            refresh: default_key_refresh(),
            interrupt: default_key_interrupt(),
            toggle_sidebar: default_key_toggle_sidebar(),
        }
    }
}

impl KeyBindingsConfig {
    pub fn entries(&self) -> [(&'static str, &KeyChord); 7] {
        [
            ("search", &self.search),
            ("copy_latest", &self.copy_latest),
            ("copy_code_block", &self.copy_code_block),
            ("toggle_reasoning", &self.toggle_reasoning),
            ("refresh", &self.refresh),
            ("interrupt", &self.interrupt),
            ("toggle_sidebar", &self.toggle_sidebar),
        ]
    }

    pub fn validate(&self) -> Result<()> {
        for (index, (name, chord)) in self.entries().iter().enumerate() {
            for (other_name, other) in self.entries().iter().skip(index + 1) {
                if chord == other {
                    return Err(HiloError::Config(format!(
                        "keybindings '{name}' and '{other_name}' both use '{chord}'"
                    )));
                }
            }
        }
        Ok(())
    }
}

fn default_key_search() -> KeyChord {
    KeyChord::parse("ctrl+f").expect("valid default key binding")
}

fn default_key_copy_latest() -> KeyChord {
    KeyChord::parse("ctrl+y").expect("valid default key binding")
}

fn default_key_copy_code_block() -> KeyChord {
    KeyChord::parse("ctrl+g").expect("valid default key binding")
}

fn default_key_toggle_reasoning() -> KeyChord {
    KeyChord::parse("ctrl+t").expect("valid default key binding")
}

fn default_key_refresh() -> KeyChord {
    KeyChord::parse("ctrl+l").expect("valid default key binding")
}

fn default_key_interrupt() -> KeyChord {
    KeyChord::parse("ctrl+c").expect("valid default key binding")
}

fn default_key_toggle_sidebar() -> KeyChord {
    KeyChord::parse("ctrl+b").expect("valid default key binding")
}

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

/// Root configuration document.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Config {
    #[serde(default)]
    pub default_endpoint: Option<String>,
    #[serde(default)]
    pub endpoints: Vec<EndpointConfig>,
    #[serde(default)]
    pub runtime: RuntimeConfig,
    #[serde(default)]
    pub permissions: PermissionConfig,
    #[serde(default)]
    pub storage: StorageConfig,
    #[serde(default)]
    pub settings: SettingsConfig,
    #[serde(default)]
    pub mcp: McpConfig,
    #[serde(default)]
    pub web_v2: WebV2Config,
    #[serde(default)]
    pub trace: TraceConfig,
}

/// Opt-in diagnostic trace written as JSON Lines. Disabled by default because
/// trace files can contain short excerpts of conversation and tool output.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TraceConfig {
    /// Write trace events for turns, model calls, compaction, and tools.
    #[serde(default)]
    pub enabled: bool,
    /// Trace file path. Defaults to `<data_dir>/traces/trace.jsonl`.
    #[serde(default)]
    pub path: Option<PathBuf>,
    /// Maximum characters included in text/reasoning previews. Set to 0 to
    /// record only lengths and metadata.
    #[serde(default = "default_trace_preview_chars")]
    pub preview_chars: usize,
}

impl Default for TraceConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            path: None,
            preview_chars: default_trace_preview_chars(),
        }
    }
}

/// Opt-in configuration for the Chrome DevTools Protocol web search
/// (`web_search_v2`). Disabled by default because it launches a real browser;
/// enable it to give the agent keyless, JavaScript-rendered web search.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WebV2Config {
    /// Register the `web_search_v2` tool when true.
    #[serde(default)]
    pub enabled: bool,
    /// Explicit Chrome/Chromium executable; discovered automatically when None.
    #[serde(default)]
    pub chrome_path: Option<String>,
    /// Search engine to drive: "duckduckgo" (default), "google", or "bing".
    #[serde(default = "default_web_v2_engine")]
    pub search_engine: String,
    /// Run Chrome headless (recommended for agents).
    #[serde(default = "default_true")]
    pub headless: bool,
    /// Pass `--no-sandbox` to Chrome; only for containers/CI.
    #[serde(default)]
    pub no_sandbox: bool,
    /// Per-command and per-page timeout in seconds.
    #[serde(default = "default_web_v2_timeout")]
    pub timeout_secs: u64,
}

impl Default for WebV2Config {
    fn default() -> Self {
        Self {
            enabled: false,
            chrome_path: None,
            search_engine: default_web_v2_engine(),
            headless: true,
            no_sandbox: false,
            timeout_secs: default_web_v2_timeout(),
        }
    }
}

/// Configured MCP servers. Servers stay connected only when the user opens
/// the MCP picker; their tools remain disabled until explicitly enabled.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct McpConfig {
    #[serde(default)]
    pub servers: Vec<hilo_mcp::ServerConfig>,
}

impl Config {
    /// Load configuration, applying environment overrides and sensible defaults.
    pub fn load(explicit: Option<&Path>) -> Result<Self> {
        let mut config = match explicit {
            Some(path) if path.exists() => Self::from_file(path)?,
            Some(_) => Self::default(),
            None => match Self::default_path() {
                Some(path) if path.exists() => Self::from_file(&path)?,
                _ => Self::default(),
            },
        };

        config.apply_env_overrides();
        config.ensure_defaults();
        config.validate()?;
        Ok(config)
    }

    pub fn from_file(path: &Path) -> Result<Self> {
        let raw = fs::read_to_string(path).map_err(|e| {
            HiloError::Config(format!("cannot read config {}: {e}", path.display()))
        })?;
        let config: Config = toml::from_str(&raw)?;
        Ok(config)
    }

    /// Persist the configuration as TOML, creating parent directories and
    /// replacing the file atomically.
    pub fn save(&self, path: &Path) -> Result<()> {
        self.validate()?;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let raw = toml::to_string_pretty(self)?;
        let tmp = path.with_extension("toml.tmp");
        fs::write(&tmp, raw)?;
        fs::rename(&tmp, path)?;
        Ok(())
    }

    fn apply_env_overrides(&mut self) {
        // A single Ollama endpoint is a convenient zero-config default.
        let ollama_base = env::var("OLLAMA_BASE_URL").ok();
        let ollama_model = env::var("OLLAMA_MODEL").ok();
        let ollama_timeout = env::var("OLLAMA_TIMEOUT_SECS")
            .ok()
            .and_then(|v| v.parse::<u64>().ok());
        let ollama_thinking = env::var("OLLAMA_THINK").ok().map(|v| {
            matches!(
                v.trim().to_ascii_lowercase().as_str(),
                "1" | "true" | "yes" | "on"
            )
        });

        if ollama_base.is_some() || ollama_model.is_some() || ollama_thinking.is_some() {
            match self
                .endpoints
                .iter_mut()
                .find(|e| e.provider == ProviderKind::Ollama)
            {
                Some(endpoint) => {
                    if let Some(base) = ollama_base {
                        endpoint.base_url = base;
                    }
                    if let Some(model) = ollama_model {
                        endpoint.model = model;
                    }
                    if let Some(timeout) = ollama_timeout {
                        endpoint.timeout_secs = timeout;
                    }
                    if let Some(thinking) = ollama_thinking {
                        endpoint.thinking = thinking;
                    }
                }
                None => {
                    self.endpoints.push(EndpointConfig {
                        name: "ollama".to_string(),
                        provider: ProviderKind::Ollama,
                        base_url: ollama_base
                            .unwrap_or_else(|| "http://localhost:11434".to_string()),
                        model: ollama_model.unwrap_or_else(|| "qwen2.5".to_string()),
                        api_key_env: None,
                        timeout_secs: ollama_timeout.unwrap_or_else(default_timeout_secs),
                        max_tokens: default_max_tokens(),
                        thinking: ollama_thinking.unwrap_or(false),
                        context_window: None,
                        input_cost_per_million: None,
                        output_cost_per_million: None,
                    });
                }
            }
        }

        if self.default_endpoint.is_none() {
            self.default_endpoint = env::var("HILO_DEFAULT_ENDPOINT").ok();
        }

        if let Ok(enabled) = env::var("HILO_WEB_V2_ENABLED") {
            self.web_v2.enabled = matches!(
                enabled.trim().to_ascii_lowercase().as_str(),
                "1" | "true" | "yes" | "on"
            );
        }
        if let Ok(path) = env::var("HILO_WEB_V2_CHROME_PATH")
            && !path.trim().is_empty()
        {
            self.web_v2.chrome_path = Some(path);
        }
        if let Ok(engine) = env::var("HILO_WEB_V2_ENGINE")
            && !engine.trim().is_empty()
        {
            self.web_v2.search_engine = engine;
        }
        if let Ok(headless) = env::var("HILO_WEB_V2_HEADLESS") {
            self.web_v2.headless = matches!(
                headless.trim().to_ascii_lowercase().as_str(),
                "1" | "true" | "yes" | "on"
            );
        }
        if let Some(timeout) = env::var("HILO_WEB_V2_TIMEOUT_SECS")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
        {
            self.web_v2.timeout_secs = timeout;
        }
        if let Some(budget) = env::var("HILO_COMPACTION_MAX_TOKENS")
            .ok()
            .and_then(|v| v.parse::<u32>().ok())
        {
            self.runtime.compaction_max_tokens = budget;
        }
        if let Some(delay) = env::var("HILO_PROVIDER_RETRY_DELAY_MS")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
        {
            self.runtime.provider_retry_delay_ms = delay;
        }
        if let Ok(mode) = env::var("HILO_SHELL_SANDBOX")
            && let Some(mode) = ShellSandboxMode::parse(&mode)
        {
            self.runtime.shell_sandbox = mode;
        }
        if let Ok(enabled) = env::var("HILO_TRACE") {
            self.trace.enabled = matches!(
                enabled.trim().to_ascii_lowercase().as_str(),
                "1" | "true" | "yes" | "on"
            );
        }
        if let Ok(path) = env::var("HILO_TRACE_FILE")
            && !path.trim().is_empty()
        {
            self.trace.path = Some(PathBuf::from(path));
        }
        if let Some(chars) = env::var("HILO_TRACE_PREVIEW_CHARS")
            .ok()
            .and_then(|value| value.parse::<usize>().ok())
        {
            self.trace.preview_chars = chars;
        }
    }

    fn ensure_defaults(&mut self) {
        if self.endpoints.is_empty() {
            self.endpoints.push(EndpointConfig {
                name: "ollama".to_string(),
                provider: ProviderKind::Ollama,
                base_url: "http://localhost:11434".to_string(),
                model: "qwen2.5".to_string(),
                api_key_env: None,
                timeout_secs: default_timeout_secs(),
                max_tokens: default_max_tokens(),
                thinking: false,
                context_window: None,
                input_cost_per_million: None,
                output_cost_per_million: None,
            });
        }

        for endpoint in &mut self.endpoints {
            endpoint.base_url = normalize_endpoint_base_url(endpoint.provider, &endpoint.base_url);
        }

        if self.default_endpoint.is_none() {
            self.default_endpoint = self.endpoints.first().map(|e| e.name.clone());
        }
    }

    pub(crate) fn validate(&self) -> Result<()> {
        self.settings.custom_theme.validate()?;
        self.settings.keybindings.validate()?;
        hilo_mcp::validate_servers(&self.mcp.servers)
            .map_err(|error| HiloError::Config(error.to_string()))?;
        if self.endpoints.is_empty() {
            return Err(HiloError::Config(
                "at least one endpoint must be configured".to_string(),
            ));
        }

        let mut names = std::collections::HashSet::new();
        for endpoint in &self.endpoints {
            if endpoint.name.trim().is_empty() {
                return Err(HiloError::Config(
                    "endpoint names must not be empty".to_string(),
                ));
            }
            if !names.insert(endpoint.name.as_str()) {
                return Err(HiloError::Config(format!(
                    "duplicate endpoint name '{}'",
                    endpoint.name
                )));
            }
            if endpoint.base_url.trim().is_empty() {
                return Err(HiloError::Config(format!(
                    "endpoint '{}' has an empty base_url",
                    endpoint.name
                )));
            }
            validate_base_url(&endpoint.name, &endpoint.base_url)?;
            if endpoint.model.trim().is_empty() {
                return Err(HiloError::Config(format!(
                    "endpoint '{}' has an empty model",
                    endpoint.name
                )));
            }
            for (field, value) in [
                ("input_cost_per_million", endpoint.input_cost_per_million),
                ("output_cost_per_million", endpoint.output_cost_per_million),
            ] {
                if let Some(price) = value
                    && (!price.is_finite() || price < 0.0)
                {
                    return Err(HiloError::Config(format!(
                        "endpoint '{}' has an invalid {field} price",
                        endpoint.name
                    )));
                }
            }
        }

        let default = self.default_endpoint.as_deref().unwrap_or_default();
        if self.endpoint(default).is_none() {
            return Err(HiloError::Config(format!(
                "default endpoint '{default}' is not configured"
            )));
        }

        Ok(())
    }

    pub fn endpoint(&self, name: &str) -> Option<&EndpointConfig> {
        self.endpoints.iter().find(|e| e.name == name)
    }

    /// Add a new Ollama endpoint with a normalized URL/IP and validate the config.
    pub fn add_ollama_endpoint(
        &mut self,
        name: &str,
        base_url: &str,
        model: Option<&str>,
    ) -> Result<&EndpointConfig> {
        let name = name.trim();
        if name.is_empty() {
            return Err(HiloError::Config(
                "endpoint name cannot be empty".to_string(),
            ));
        }
        if self.endpoints.iter().any(|e| e.name == name) {
            return Err(HiloError::Config(format!(
                "endpoint '{name}' already exists"
            )));
        }
        let normalized_url = normalize_endpoint_base_url(ProviderKind::Ollama, base_url);
        let default_model = model
            .map(str::trim)
            .filter(|m| !m.is_empty())
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| {
                self.endpoints
                    .iter()
                    .find(|e| e.provider == ProviderKind::Ollama && !e.model.is_empty())
                    .map(|e| e.model.clone())
                    .unwrap_or_else(|| "qwen2.5-coder:7b".to_string())
            });
        self.endpoints.push(EndpointConfig {
            name: name.to_string(),
            provider: ProviderKind::Ollama,
            base_url: normalized_url,
            model: default_model,
            api_key_env: None,
            timeout_secs: default_timeout_secs(),
            max_tokens: default_max_tokens(),
            thinking: false,
            context_window: None,
            input_cost_per_million: None,
            output_cost_per_million: None,
        });
        self.validate()?;
        Ok(self.endpoints.last().expect("just pushed endpoint"))
    }

    /// Remove a configured endpoint by name. Keeps at least one endpoint.
    pub fn remove_endpoint(&mut self, name: &str) -> Result<()> {
        let name = name.trim();
        if self.endpoints.len() <= 1 {
            return Err(HiloError::Config(
                "cannot remove the only configured endpoint".to_string(),
            ));
        }
        let Some(pos) = self.endpoints.iter().position(|e| e.name == name) else {
            return Err(HiloError::Config(format!("unknown endpoint '{name}'")));
        };
        self.endpoints.remove(pos);
        if self.default_endpoint.as_deref() == Some(name) {
            self.default_endpoint = self.endpoints.first().map(|e| e.name.clone());
        }
        self.validate()?;
        Ok(())
    }

    pub fn default_endpoint(&self) -> &EndpointConfig {
        let name = self
            .default_endpoint
            .as_deref()
            .expect("validated config always has a default endpoint");
        self.endpoint(name)
            .expect("validated config always resolves the default endpoint")
    }

    /// `~/.config/hilo/config.toml` on Linux/macOS (platform-aware via `dirs`).
    pub fn default_path() -> Option<PathBuf> {
        dirs::config_dir().map(|dir| dir.join("hilo").join("config.toml"))
    }

    /// `~/.local/share/hilo` by default, or the configured override.
    pub fn data_dir(&self) -> PathBuf {
        dirs::data_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("hilo")
    }

    pub fn sessions_dir(&self) -> PathBuf {
        self.storage
            .sessions_dir
            .clone()
            .unwrap_or_else(|| self.data_dir().join("sessions"))
    }

    /// Trace file path: explicit configuration or `<data_dir>/traces/trace.jsonl`.
    pub fn trace_path(&self) -> PathBuf {
        crate::trace::resolve_path(
            self.trace
                .path
                .clone()
                .unwrap_or_else(|| self.data_dir().join("traces").join("trace.jsonl")),
        )
    }
}

/// The configuration values the TUI settings screen can edit. This is a
/// presentation-neutral snapshot: Agent Core still owns validation and
/// persistence through [`Config`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditableSettings {
    /// Base URL of the active endpoint; editable to point Ollama at another device.
    pub base_url: String,
    pub thinking: bool,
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
        let positive: [(&str, usize); 9] = [
            ("max_tool_iterations", self.max_tool_iterations),
            (
                "max_turn_secs",
                usize::try_from(self.max_turn_secs).unwrap_or(usize::MAX),
            ),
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

        config.validate()
    }
}

/// Normalize a configured base URL. Empty values fall back to the provider
/// default. For Ollama, a bare `host`, `host:port`, IPv4 address, or IPv6
/// literal gets `http://` and the default Ollama port `11434` when no port is
/// present, so a remote device can be entered simply as `192.168.1.50`.
fn normalize_endpoint_base_url(provider: ProviderKind, raw: &str) -> String {
    let raw = raw.trim();
    if raw.is_empty() {
        return provider.default_base_url().to_string();
    }
    let candidate = if provider == ProviderKind::Ollama && !raw.contains("://") {
        let authority = if raw.starts_with('[') {
            if raw.contains("]:") {
                raw.to_string()
            } else {
                format!("{raw}:11434")
            }
        } else {
            match raw.matches(':').count() {
                0 => format!("{raw}:11434"),
                1 => raw.to_string(),
                // Unbracketed IPv6 literal.
                _ => format!("[{raw}]:11434"),
            }
        };
        format!("http://{authority}")
    } else {
        raw.to_string()
    };
    candidate.trim_end_matches('/').to_string()
}

/// Validate an endpoint's HTTP(S) root. Remote Ollama servers use the same
/// URL format as local ones: `http://host:port`, a hostname, or an IPv6
/// literal such as `http://[fd00::10]:11434`.
fn validate_base_url(endpoint: &str, raw: &str) -> Result<()> {
    let url = reqwest::Url::parse(raw).map_err(|error| {
        HiloError::Config(format!(
            "endpoint '{endpoint}' has an invalid base_url '{raw}': {error}"
        ))
    })?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err(HiloError::Config(format!(
            "endpoint '{endpoint}' base_url must start with http:// or https://"
        )));
    }
    if url.host_str().is_none_or(str::is_empty) {
        return Err(HiloError::Config(format!(
            "endpoint '{endpoint}' base_url '{raw}' has no host"
        )));
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(HiloError::Config(format!(
            "endpoint '{endpoint}' base_url must not contain credentials"
        )));
    }
    if url.query().is_some() || url.fragment().is_some() {
        return Err(HiloError::Config(format!(
            "endpoint '{endpoint}' base_url must not contain a query or fragment"
        )));
    }
    Ok(())
}

fn default_true() -> bool {
    true
}

fn default_web_v2_engine() -> String {
    "duckduckgo".to_string()
}

fn default_web_v2_timeout() -> u64 {
    30
}

fn default_timeout_secs() -> u64 {
    60
}

fn default_trace_preview_chars() -> usize {
    160
}

fn default_max_tokens() -> u32 {
    4096
}

/// Larger than [`default_max_tokens`] so a compaction retry has room for a
/// reasoning model's thinking plus the summary itself.
fn default_compaction_max_tokens() -> u32 {
    8192
}

fn default_provider_retry_delay_ms() -> u64 {
    2000
}

fn default_max_tool_iterations() -> usize {
    20
}

fn default_max_turn_secs() -> u64 {
    300
}

fn default_tool_timeout_secs() -> u64 {
    60
}

fn default_max_tool_output_bytes() -> usize {
    100_000
}

fn default_read_limit_lines() -> usize {
    400
}

fn default_approval_timeout_secs() -> u64 {
    300
}

fn default_program_timeout_secs() -> u64 {
    120
}

fn default_program_max_tool_calls() -> usize {
    64
}

fn default_program_max_output_bytes() -> usize {
    20_000
}

impl Default for RuntimeConfig {
    fn default() -> Self {
        Self {
            max_tool_iterations: default_max_tool_iterations(),
            max_turn_secs: default_max_turn_secs(),
            tool_timeout_secs: default_tool_timeout_secs(),
            max_tool_output_bytes: default_max_tool_output_bytes(),
            read_limit_lines: default_read_limit_lines(),
            approval_timeout_secs: default_approval_timeout_secs(),
            tool_mode: ToolMode::Direct,
            program_timeout_secs: default_program_timeout_secs(),
            program_max_tool_calls: default_program_max_tool_calls(),
            program_max_output_bytes: default_program_max_output_bytes(),
            compaction_max_tokens: default_compaction_max_tokens(),
            provider_retry_delay_ms: default_provider_retry_delay_ms(),
            shell_sandbox: ShellSandboxMode::Off,
        }
    }
}

impl Default for PermissionConfig {
    fn default() -> Self {
        Self {
            allow_repo_reads: true,
            allow_repo_writes: true,
            allow_outside_repo: false,
            auto_approve_shell: false,
            auto_approve_destructive: false,
            rules: Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_roundtrips_settings_section() {
        let raw = r#"
default_endpoint = "local"

[settings]
theme = "high_contrast"
show_reasoning = true
show_context_usage = false
auto_scroll = false

[[endpoints]]
name = "local"
provider = "ollama"
model = "qwen2.5"
"#;
        let mut config: Config = toml::from_str(raw).unwrap();
        config.ensure_defaults();
        assert_eq!(config.settings.theme, Theme::HighContrast);
        assert!(config.settings.show_reasoning);
        assert!(!config.settings.show_context_usage);
        assert!(!config.settings.auto_scroll);

        let mut editable = EditableSettings::from_config(&config, "local");
        editable.base_url = "192.168.1.50".to_string();
        editable.theme = Theme::Light;
        editable.tool_mode = ToolMode::Code;
        editable.apply(&mut config, "local").unwrap();
        assert_eq!(
            config.endpoint("local").unwrap().base_url,
            "http://192.168.1.50:11434"
        );
        let encoded = toml::to_string_pretty(&config).unwrap();
        let decoded: Config = toml::from_str(&encoded).unwrap();
        assert_eq!(decoded.settings.theme, Theme::Light);
        assert_eq!(decoded.runtime.tool_mode, ToolMode::Code);
        assert_eq!(
            decoded.endpoint("local").unwrap().base_url,
            "http://192.168.1.50:11434"
        );
        assert!(decoded.settings.show_reasoning);
    }

    #[test]
    fn editable_settings_normalize_ollama_ip_and_reject_invalid_urls() {
        let raw = r#"
default_endpoint = "local"

[[endpoints]]
name = "local"
provider = "ollama"
base_url = "http://localhost:11434"
model = "qwen2.5"
"#;
        let mut config: Config = toml::from_str(raw).unwrap();
        config.ensure_defaults();
        let mut settings = EditableSettings::from_config(&config, "local");
        for (input, normalized) in [
            ("192.168.1.50", "http://192.168.1.50:11434"),
            ("192.168.1.50:1234", "http://192.168.1.50:1234"),
            ("gpu.local", "http://gpu.local:11434"),
            ("[fd00::10]", "http://[fd00::10]:11434"),
            ("fd00::10", "http://[fd00::10]:11434"),
            ("", "http://localhost:11434"),
        ] {
            settings.base_url = input.to_string();
            settings.apply(&mut config, "local").unwrap();
            assert_eq!(config.endpoint("local").unwrap().base_url, normalized);
        }

        settings.base_url = "ftp://192.168.1.50:11434".to_string();
        assert!(settings.apply(&mut config, "local").is_err());
    }

    #[test]
    fn parses_endpoints_from_toml() {
        let raw = r#"
default_endpoint = "local"

[[endpoints]]
name = "local"
provider = "ollama"
base_url = "http://localhost:11434"
model = "qwen2.5"
thinking = true

[[endpoints]]
name = "cloud"
provider = "openai"
base_url = "https://api.openai.com/v1"
model = "gpt-4o-mini"
api_key_env = "OPENAI_API_KEY"
"#;
        let config: Config = toml::from_str(raw).unwrap();
        assert_eq!(config.endpoints.len(), 2);
        assert_eq!(
            config.endpoint("cloud").unwrap().provider,
            ProviderKind::OpenAi
        );
        assert_eq!(
            config.runtime.max_tool_iterations,
            default_max_tool_iterations()
        );
        assert!(config.endpoint("local").unwrap().thinking);
        assert!(!config.endpoint("cloud").unwrap().thinking);
    }

    #[test]
    fn tool_mode_defaults_to_direct_and_parses_code() {
        let raw = r#"
default_endpoint = "local"

[[endpoints]]
name = "local"
provider = "ollama"
base_url = "http://localhost:11434"
model = "qwen2.5"
"#;
        let config: Config = toml::from_str(raw).unwrap();
        assert_eq!(config.runtime.tool_mode, ToolMode::Direct);

        let raw = format!("{raw}\n[runtime]\ntool_mode = \"code\"\nprogram_max_tool_calls = 8\n");
        let config: Config = toml::from_str(&raw).unwrap();
        assert_eq!(config.runtime.tool_mode, ToolMode::Code);
        assert_eq!(config.runtime.program_max_tool_calls, 8);
        assert_eq!(
            config.runtime.program_timeout_secs,
            default_program_timeout_secs()
        );
    }

    #[test]
    fn parses_openrouter_and_fills_default_base_url() {
        let raw = r#"
default_endpoint = "router"

[[endpoints]]
name = "router"
provider = "openrouter"
model = "anthropic/claude-sonnet-4"
api_key_env = "OPENROUTER_API_KEY"
"#;
        let mut config: Config = toml::from_str(raw).unwrap();
        let endpoint = config.endpoint("router").unwrap();
        assert_eq!(endpoint.provider, ProviderKind::OpenRouter);
        assert_eq!(endpoint.provider.as_str(), "openrouter");
        assert_eq!(endpoint.base_url, "");

        config.ensure_defaults();
        config.validate().unwrap();
        assert_eq!(
            config.endpoint("router").unwrap().base_url,
            "https://openrouter.ai/api/v1"
        );
    }

    #[test]
    fn empty_config_gets_an_ollama_default() {
        let mut config = Config::default();
        config.ensure_defaults();
        config.validate().unwrap();
        assert_eq!(config.default_endpoint().provider, ProviderKind::Ollama);
    }

    #[test]
    fn normalizes_remote_ollama_urls_across_multiple_devices() {
        let raw = r#"
default_endpoint = "gpu"

[[endpoints]]
name = "gpu"
provider = "ollama"
base_url = "192.168.1.50:11434"
model = "qwen2.5"

[[endpoints]]
name = "studio"
provider = "ollama"
base_url = "http://studio.local:11434/"
model = "llama3.2"

[[endpoints]]
name = "ipv6"
provider = "ollama"
base_url = "[fd00::10]:11434"
model = "qwen2.5"

[[endpoints]]
name = "ip-only"
provider = "ollama"
base_url = "192.168.1.51"
model = "qwen2.5"
"#;
        let mut config: Config = toml::from_str(raw).unwrap();
        config.ensure_defaults();
        config.validate().unwrap();
        assert_eq!(config.endpoints.len(), 4);
        assert_eq!(
            config.endpoint("gpu").unwrap().base_url,
            "http://192.168.1.50:11434"
        );
        assert_eq!(
            config.endpoint("studio").unwrap().base_url,
            "http://studio.local:11434"
        );
        assert_eq!(
            config.endpoint("ipv6").unwrap().base_url,
            "http://[fd00::10]:11434"
        );
        assert_eq!(
            config.endpoint("ip-only").unwrap().base_url,
            "http://192.168.1.51:11434"
        );
        assert_eq!(config.default_endpoint().name, "gpu");
    }

    #[test]
    fn rejects_invalid_endpoint_urls_and_duplicate_names() {
        let mut config: Config = toml::from_str(
            r#"
default_endpoint = "gpu"

[[endpoints]]
name = "gpu"
provider = "ollama"
base_url = "ftp://192.168.1.50:11434"
model = "qwen2.5"
"#,
        )
        .unwrap();
        config.ensure_defaults();
        assert!(config.validate().is_err());

        let mut config: Config = toml::from_str(
            r#"
default_endpoint = "gpu"

[[endpoints]]
name = "gpu"
provider = "ollama"
base_url = "http://192.168.1.50:11434"
model = "qwen2.5"

[[endpoints]]
name = "gpu"
provider = "ollama"
base_url = "http://192.168.1.51:11434"
model = "qwen2.5"
"#,
        )
        .unwrap();
        config.ensure_defaults();
        assert!(config.validate().is_err());
    }

    #[test]
    fn invalid_default_endpoint_is_rejected() {
        let config = Config {
            default_endpoint: Some("missing".to_string()),
            ..Config::default()
        };
        assert!(config.validate().is_err());
    }
}

#[cfg(test)]
mod theme_tests {
    use super::*;

    #[test]
    fn parses_color_names_hex_and_indexed_values() {
        assert_eq!(
            parse_theme_color("light_blue"),
            Some(ThemeColorValue::Named("light_blue".into()))
        );
        assert_eq!(
            parse_theme_color("LightCyan"),
            Some(ThemeColorValue::Named("light_cyan".into()))
        );
        assert_eq!(
            parse_theme_color("grey"),
            Some(ThemeColorValue::Named("gray".into()))
        );
        assert_eq!(
            parse_theme_color("#ff8700"),
            Some(ThemeColorValue::Rgb(255, 135, 0))
        );
        assert_eq!(
            parse_theme_color("#0f8"),
            Some(ThemeColorValue::Rgb(0, 255, 136))
        );
        assert_eq!(
            parse_theme_color("indexed:202"),
            Some(ThemeColorValue::Indexed(202))
        );
        for invalid in ["", "purple", "#12", "#gggggg", "indexed:256", "indexed:-1"] {
            assert_eq!(parse_theme_color(invalid), None, "{invalid}");
        }
    }

    #[test]
    fn custom_theme_parses_validates_and_roundtrips_through_editable_settings() {
        let raw = r##"
default_endpoint = "local"

[settings]
theme = "custom"
show_reasoning = true

[settings.custom_theme]
base = "light"
accent = "#ff8700"
body = "black"
user_background = "#d6e8ff"
tool_done_background = "indexed:22"

[[endpoints]]
name = "local"
provider = "ollama"
model = "qwen2.5"
"##;
        let mut config: Config = toml::from_str(raw).unwrap();
        config.ensure_defaults();
        config.validate().unwrap();
        assert_eq!(config.settings.theme, Theme::Custom);
        assert_eq!(config.settings.custom_theme.base, Theme::Light);
        assert_eq!(
            config.settings.custom_theme.get(ThemeColorKey::Accent),
            Some("#ff8700")
        );
        assert_eq!(
            config
                .settings
                .custom_theme
                .get(ThemeColorKey::ToolDoneBackground),
            Some("indexed:22")
        );
        assert_eq!(config.settings.custom_theme.get(ThemeColorKey::Error), None);

        let mut editable = EditableSettings::from_config(&config, "local");
        editable.theme = Theme::Custom;
        editable.custom_theme.base = Theme::HighContrast;
        editable
            .custom_theme
            .set(ThemeColorKey::Error, Some("light_red".into()));
        editable.apply(&mut config, "local").unwrap();
        let encoded = toml::to_string_pretty(&config).unwrap();
        let decoded: Config = toml::from_str(&encoded).unwrap();
        assert_eq!(decoded.settings.theme, Theme::Custom);
        assert_eq!(decoded.settings.custom_theme.base, Theme::HighContrast);
        assert_eq!(
            decoded.settings.custom_theme.get(ThemeColorKey::Accent),
            Some("#ff8700")
        );
        assert_eq!(
            decoded.settings.custom_theme.get(ThemeColorKey::Error),
            Some("light_red")
        );
    }

    #[test]
    fn invalid_custom_theme_colors_or_base_are_rejected() {
        let base = r#"
default_endpoint = "local"

[[endpoints]]
name = "local"
provider = "ollama"
model = "qwen2.5"
"#;
        let invalid_color = format!(
            "{base}\n[settings]\ntheme = \"custom\"\n[settings.custom_theme]\naccent = \"nope\"\n"
        );
        let mut config: Config = toml::from_str(&invalid_color).unwrap();
        config.ensure_defaults();
        let error = config.validate().unwrap_err().to_string();
        assert!(error.contains("invalid theme color"), "{error}");
        assert!(error.contains("accent"), "{error}");

        let invalid_base = format!(
            "{base}\n[settings]\ntheme = \"custom\"\n[settings.custom_theme]\nbase = \"custom\"\n"
        );
        let mut config: Config = toml::from_str(&invalid_base).unwrap();
        config.ensure_defaults();
        let error = config.validate().unwrap_err().to_string();
        assert!(error.contains("custom_theme.base"), "{error}");
    }
    #[test]
    fn endpoint_pricing_uses_explicit_rates_or_hosted_model_fallbacks() {
        let raw = r#"
default_endpoint = "cloud"

[[endpoints]]
name = "cloud"
provider = "openai"
model = "gpt-4o-mini"

[[endpoints]]
name = "custom"
provider = "openai"
model = "my-hosted-model"
input_cost_per_million = 1.5
output_cost_per_million = 6.0

[[endpoints]]
name = "local"
provider = "ollama"
model = "qwen2.5"
"#;
        let mut config: Config = toml::from_str(raw).unwrap();
        config.ensure_defaults();
        config.validate().unwrap();
        let fallback = config.endpoints[0].pricing().unwrap();
        assert_eq!(fallback.input_per_million, 0.15);
        assert_eq!(fallback.output_per_million, 0.60);
        assert!((fallback.estimate(1_000_000, 1_000_000) - 0.75).abs() < 1e-9);

        let custom = config.endpoints[1].pricing().unwrap();
        assert_eq!(custom.input_per_million, 1.5);
        assert_eq!(custom.output_per_million, 6.0);
        assert!((custom.estimate(2_000_000, 500_000) - 6.0).abs() < 1e-9);

        assert_eq!(config.endpoints[2].pricing(), None);

        config.endpoints[1].input_cost_per_million = Some(-1.0);
        let error = config.validate().unwrap_err().to_string();
        assert!(error.contains("input_cost_per_million"), "{error}");
    }

    #[test]
    fn keybindings_parse_roundtrip_and_reject_duplicates() {
        assert_eq!(
            KeyChord::parse("Ctrl+Shift+F").unwrap().to_string(),
            "ctrl+shift+f"
        );
        assert_eq!(KeyChord::parse("F2").unwrap().to_string(), "f2");
        for invalid in ["f", "ctrl+", "ctrl+ctrl+f", "meta+f", "ctrl+?"] {
            assert_eq!(KeyChord::parse(invalid), None, "{invalid}");
        }

        let raw = r#"
[settings.keybindings]
search = "alt+s"
copy_code_block = "alt+g"
"#;
        let config: Config = toml::from_str(raw).unwrap();
        assert_eq!(config.settings.keybindings.search.to_string(), "alt+s");
        assert_eq!(
            config.settings.keybindings.copy_code_block.to_string(),
            "alt+g"
        );
        assert_eq!(
            config.settings.keybindings.copy_latest.to_string(),
            "ctrl+y"
        );
        config.settings.keybindings.validate().unwrap();

        let duplicate: Config = toml::from_str(
            r#"
[settings.keybindings]
search = "ctrl+l"
refresh = "ctrl+l"
"#,
        )
        .unwrap();
        let error = duplicate.settings.keybindings.validate().unwrap_err();
        assert!(error.to_string().contains("both use 'ctrl+l'"));
    }

    #[test]
    fn editable_keybindings_roundtrip_and_validate_on_apply() {
        let raw = r#"
[[endpoints]]
name = "local"
provider = "ollama"
model = "qwen2.5"
"#;
        let mut config: Config = toml::from_str(raw).unwrap();
        config.ensure_defaults();
        let mut editable = EditableSettings::from_config(&config, "local");
        editable.keybindings.search = KeyChord::parse("alt+s").unwrap();
        editable.keybindings.copy_code_block = KeyChord::parse("alt+g").unwrap();
        editable.apply(&mut config, "local").unwrap();

        let encoded = toml::to_string_pretty(&config).unwrap();
        let decoded: Config = toml::from_str(&encoded).unwrap();
        assert_eq!(decoded.settings.keybindings.search.to_string(), "alt+s");
        assert_eq!(
            decoded.settings.keybindings.copy_code_block.to_string(),
            "alt+g"
        );

        editable.keybindings.copy_code_block = editable.keybindings.search.clone();
        assert!(editable.apply(&mut config, "local").is_err());
    }

    #[test]
    fn permission_rules_roundtrip_through_toml() {
        let raw = r#"
permissions

[permissions]
auto_approve_shell = false

[[permissions.rules]]
tool = "bash"
risk = "shell"

[[permissions.rules]]
tool = "write"
risk = "repository_write"
"#;
        // TOML does not allow a bare key before a table; keep a valid header.
        let raw = raw.replace("permissions\n\n", "");
        let config: Config = toml::from_str(&raw).unwrap();
        assert_eq!(config.permissions.rules.len(), 2);
        assert_eq!(config.permissions.rules[0].tool, "bash");
        assert_eq!(config.permissions.rules[0].risk, crate::tools::Risk::Shell);
        assert_eq!(
            config.permissions.rules[1].risk,
            crate::tools::Risk::RepositoryWrite
        );
        let rendered = toml::to_string_pretty(&config).unwrap();
        let reparsed: Config = toml::from_str(&rendered).unwrap();
        assert_eq!(reparsed.permissions.rules, config.permissions.rules);
    }
}
