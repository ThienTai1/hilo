//! Shared Hilo terminal palette, selectable and overridable from `[settings]`.
use std::sync::RwLock;

use hilo_core::config::{CustomTheme, Theme, ThemeColorKey, ThemeColorValue, parse_theme_color};
use ratatui::style::Color;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Palette {
    pub accent: Color,
    pub user: Color,
    pub assistant: Color,
    pub reasoning: Color,
    pub warning: Color,
    pub error: Color,
    pub body: Color,
    pub muted: Color,
    pub strong: Color,
    pub link: Color,
    pub code: Color,
    pub on_accent: Color,
    pub user_background: Color,
    pub reasoning_background: Color,
    pub selection_background: Color,
    pub code_background: Color,
    pub diff_background: Color,
    pub tool_done_background: Color,
    pub tool_running_background: Color,
    pub tool_error_background: Color,
    pub tool_cancelled_background: Color,
}

impl Palette {
    pub(crate) fn for_theme(theme: Theme) -> Self {
        match theme {
            Theme::Light => Self {
                accent: Color::Blue,
                user: Color::Blue,
                assistant: Color::Green,
                reasoning: Color::DarkGray,
                warning: Color::Rgb(180, 100, 0),
                error: Color::Red,
                body: Color::Black,
                muted: Color::DarkGray,
                strong: Color::Black,
                link: Color::Blue,
                code: Color::Rgb(0, 100, 0),
                on_accent: Color::White,
                user_background: Color::Rgb(214, 232, 255),
                reasoning_background: Color::Rgb(232, 232, 236),
                selection_background: Color::Rgb(202, 218, 240),
                code_background: Color::Rgb(236, 236, 236),
                diff_background: Color::Rgb(242, 242, 246),
                tool_done_background: Color::Rgb(214, 238, 220),
                tool_running_background: Color::Rgb(245, 236, 200),
                tool_error_background: Color::Rgb(250, 216, 216),
                tool_cancelled_background: Color::Rgb(246, 228, 200),
            },
            Theme::HighContrast => Self {
                accent: Color::LightCyan,
                user: Color::LightCyan,
                assistant: Color::LightGreen,
                reasoning: Color::Gray,
                warning: Color::LightYellow,
                error: Color::LightRed,
                body: Color::White,
                muted: Color::Gray,
                strong: Color::White,
                link: Color::LightBlue,
                code: Color::LightGreen,
                on_accent: Color::Black,
                user_background: Color::Rgb(0, 55, 110),
                reasoning_background: Color::Rgb(50, 50, 58),
                selection_background: Color::Rgb(70, 70, 110),
                code_background: Color::Black,
                diff_background: Color::Rgb(25, 25, 30),
                tool_done_background: Color::Rgb(18, 62, 34),
                tool_running_background: Color::Rgb(62, 54, 16),
                tool_error_background: Color::Rgb(82, 22, 22),
                tool_cancelled_background: Color::Rgb(74, 48, 12),
            },
            Theme::Dark | Theme::Custom => Self {
                accent: Color::Cyan,
                user: Color::Cyan,
                assistant: Color::Green,
                reasoning: Color::DarkGray,
                warning: Color::Yellow,
                error: Color::Red,
                body: Color::Gray,
                muted: Color::DarkGray,
                strong: Color::White,
                link: Color::Blue,
                code: Color::LightGreen,
                on_accent: Color::Black,
                user_background: Color::Rgb(20, 45, 85),
                reasoning_background: Color::Rgb(60, 60, 64),
                selection_background: Color::Rgb(72, 75, 96),
                code_background: Color::Black,
                diff_background: Color::Rgb(35, 39, 43),
                tool_done_background: Color::Rgb(38, 65, 45),
                tool_running_background: Color::Rgb(56, 51, 35),
                tool_error_background: Color::Rgb(75, 38, 38),
                tool_cancelled_background: Color::Rgb(72, 56, 30),
            },
        }
    }

    pub(crate) fn resolve(theme: Theme, custom: &CustomTheme) -> Self {
        let base_theme = if theme == Theme::Custom {
            match custom.base {
                Theme::Light => Theme::Light,
                Theme::HighContrast => Theme::HighContrast,
                _ => Theme::Dark,
            }
        } else {
            theme
        };
        let mut palette = Self::for_theme(base_theme);
        if theme != Theme::Custom {
            return palette;
        }
        for key in ThemeColorKey::ALL {
            let Some(raw) = custom.get(key) else {
                continue;
            };
            let Some(value) = parse_theme_color(raw) else {
                continue;
            };
            let color = to_ratatui_color(value);
            match key {
                ThemeColorKey::Accent => palette.accent = color,
                ThemeColorKey::User => palette.user = color,
                ThemeColorKey::Assistant => palette.assistant = color,
                ThemeColorKey::Reasoning => palette.reasoning = color,
                ThemeColorKey::Warning => palette.warning = color,
                ThemeColorKey::Error => palette.error = color,
                ThemeColorKey::Body => palette.body = color,
                ThemeColorKey::Muted => palette.muted = color,
                ThemeColorKey::Strong => palette.strong = color,
                ThemeColorKey::Link => palette.link = color,
                ThemeColorKey::Code => palette.code = color,
                ThemeColorKey::OnAccent => palette.on_accent = color,
                ThemeColorKey::UserBackground => palette.user_background = color,
                ThemeColorKey::ReasoningBackground => palette.reasoning_background = color,
                ThemeColorKey::SelectionBackground => palette.selection_background = color,
                ThemeColorKey::CodeBackground => palette.code_background = color,
                ThemeColorKey::DiffBackground => palette.diff_background = color,
                ThemeColorKey::ToolDoneBackground => palette.tool_done_background = color,
                ThemeColorKey::ToolRunningBackground => palette.tool_running_background = color,
                ThemeColorKey::ToolErrorBackground => palette.tool_error_background = color,
                ThemeColorKey::ToolCancelledBackground => palette.tool_cancelled_background = color,
            }
        }
        palette
    }
}

fn to_ratatui_color(value: ThemeColorValue) -> Color {
    match value {
        ThemeColorValue::Rgb(r, g, b) => Color::Rgb(r, g, b),
        ThemeColorValue::Indexed(index) => Color::Indexed(index),
        ThemeColorValue::Named(name) => match name.as_str() {
            "black" => Color::Black,
            "red" => Color::Red,
            "green" => Color::Green,
            "yellow" => Color::Yellow,
            "blue" => Color::Blue,
            "magenta" => Color::Magenta,
            "cyan" => Color::Cyan,
            "gray" => Color::Gray,
            "dark_gray" => Color::DarkGray,
            "light_red" => Color::LightRed,
            "light_green" => Color::LightGreen,
            "light_yellow" => Color::LightYellow,
            "light_blue" => Color::LightBlue,
            "light_magenta" => Color::LightMagenta,
            "light_cyan" => Color::LightCyan,
            "white" => Color::White,
            _ => Color::Reset,
        },
    }
}

static CURRENT: RwLock<Option<Palette>> = RwLock::new(None);

fn palette() -> Palette {
    CURRENT
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .unwrap_or_else(|| Palette::for_theme(Theme::Dark))
}

/// Select the palette (and custom overrides) for subsequent draws.
pub fn apply(theme: Theme, custom: &CustomTheme) {
    let palette = Palette::resolve(theme, custom);
    *CURRENT
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(palette);
}

pub fn accent() -> Color {
    palette().accent
}
pub fn user() -> Color {
    palette().user
}
pub fn assistant() -> Color {
    palette().assistant
}
pub fn reasoning() -> Color {
    palette().reasoning
}
pub fn warning() -> Color {
    palette().warning
}
pub fn error() -> Color {
    palette().error
}
pub fn body() -> Color {
    palette().body
}
pub fn muted() -> Color {
    palette().muted
}
pub fn strong() -> Color {
    palette().strong
}
pub fn link() -> Color {
    palette().link
}
pub fn code() -> Color {
    palette().code
}
pub fn on_accent() -> Color {
    palette().on_accent
}
pub fn user_background() -> Color {
    palette().user_background
}
pub fn reasoning_background() -> Color {
    palette().reasoning_background
}
pub fn selection_background() -> Color {
    palette().selection_background
}
pub fn code_background() -> Color {
    palette().code_background
}
pub fn diff_background() -> Color {
    palette().diff_background
}
pub fn tool_done_background() -> Color {
    palette().tool_done_background
}
pub fn tool_running_background() -> Color {
    palette().tool_running_background
}
pub fn tool_error_background() -> Color {
    palette().tool_error_background
}
pub fn tool_cancelled_background() -> Color {
    palette().tool_cancelled_background
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn themes_define_distinct_palettes() {
        let dark = Palette::for_theme(Theme::Dark);
        let light = Palette::for_theme(Theme::Light);
        let contrast = Palette::for_theme(Theme::HighContrast);
        assert_ne!(dark.body, light.body);
        assert_ne!(dark.accent, contrast.accent);
        assert_ne!(dark.user_background, light.user_background);
        assert_ne!(dark.strong, light.strong);
        assert_eq!(dark.accent, Color::Cyan);
        assert_eq!(dark.user_background, Color::Rgb(20, 45, 85));
    }

    #[test]
    fn custom_theme_overrides_base_tokens_and_surfaces() {
        let mut custom = CustomTheme {
            base: Theme::Light,
            ..CustomTheme::default()
        };
        custom.set(ThemeColorKey::Accent, Some("#ff8700".into()));
        custom.set(ThemeColorKey::UserBackground, Some("indexed:17".into()));
        custom.set(ThemeColorKey::Strong, Some("white".into()));
        let palette = Palette::resolve(Theme::Custom, &custom);
        let light = Palette::for_theme(Theme::Light);
        assert_eq!(palette.accent, Color::Rgb(255, 135, 0));
        assert_eq!(palette.user_background, Color::Indexed(17));
        assert_eq!(palette.strong, Color::White);
        assert_eq!(palette.body, light.body);
        assert_eq!(palette.selection_background, light.selection_background);
    }

    #[test]
    fn custom_overrides_are_ignored_while_a_preset_is_active() {
        let mut custom = CustomTheme::default();
        custom.set(ThemeColorKey::Accent, Some("magenta".into()));
        let dark = Palette::resolve(Theme::Dark, &custom);
        assert_eq!(dark.accent, Color::Cyan);
    }
}
