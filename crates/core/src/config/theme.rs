//! TUI theme selections, custom palette overrides, and color parsing.

use serde::{Deserialize, Serialize};

use crate::error::{HiloError, Result};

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
