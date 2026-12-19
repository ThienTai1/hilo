//! Shared Hilo terminal palette, selectable from the `[settings]` config.
use std::sync::atomic::{AtomicU8, Ordering};

use hilo_core::config::Theme;
use ratatui::style::Color;

#[derive(Debug, Clone, Copy)]
pub(crate) struct Palette {
    pub accent: Color,
    pub user: Color,
    pub assistant: Color,
    pub reasoning: Color,
    pub warning: Color,
    pub error: Color,
    pub body: Color,
    pub muted: Color,
}

impl Palette {
    fn for_theme(theme: Theme) -> Self {
        match theme {
            Theme::Dark => Self {
                accent: Color::Cyan,
                user: Color::Cyan,
                assistant: Color::Green,
                reasoning: Color::DarkGray,
                warning: Color::Yellow,
                error: Color::Red,
                body: Color::Gray,
                muted: Color::DarkGray,
            },
            Theme::Light => Self {
                accent: Color::Blue,
                user: Color::Blue,
                assistant: Color::Green,
                reasoning: Color::DarkGray,
                warning: Color::Rgb(180, 100, 0),
                error: Color::Red,
                body: Color::Black,
                muted: Color::DarkGray,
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
            },
        }
    }
}

static CURRENT: AtomicU8 = AtomicU8::new(0);

fn palette() -> Palette {
    let theme = match CURRENT.load(Ordering::Relaxed) {
        1 => Theme::Light,
        2 => Theme::HighContrast,
        _ => Theme::Dark,
    };
    Palette::for_theme(theme)
}

/// Select the palette for subsequent draws.
pub fn apply(theme: Theme) {
    let value = match theme {
        Theme::Dark => 0,
        Theme::Light => 1,
        Theme::HighContrast => 2,
    };
    CURRENT.store(value, Ordering::Relaxed);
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
        assert_eq!(dark.accent, Color::Cyan);
    }
}
