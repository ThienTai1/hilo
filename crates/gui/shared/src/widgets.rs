//! Small GPUI building blocks shared by every feature view.

use gpui::{
    ClickEvent, Div, ElementId, FontWeight, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, div, rgb,
};

use crate::composer::{Composer, SpecialKey};
use crate::theme::{
    ACCENT, ACCENT_BORDER, ACCENT_SOFT, ACCENT_TEXT, BORDER, BORDER_STRONG, ERROR, MUTED, OK,
    SUBTLE, SURFACE, SURFACE_HI, TEXT, WARN,
};

pub fn printable_char(keystroke: &gpui::Keystroke) -> Option<&str> {
    let ch = keystroke
        .key_char
        .as_deref()
        .filter(|value| !value.is_empty())
        .or_else(|| (keystroke.key.chars().count() == 1).then_some(keystroke.key.as_str()));
    ch.filter(|value| value.chars().all(|character| !character.is_control()))
}

/// Feed a printable or navigation key into a composer-style text input.
/// Returns true when the key produced text and was consumed.
pub fn apply_text_key(input: &mut Composer, key: &str, keystroke: &gpui::Keystroke) -> bool {
    if keystroke.modifiers.platform || keystroke.modifiers.control {
        return false;
    }
    match key {
        "backspace" => input.press(SpecialKey::Backspace),
        "delete" => input.press(SpecialKey::Delete),
        "left" => input.press(SpecialKey::Left),
        "right" => input.press(SpecialKey::Right),
        "home" => input.press(SpecialKey::Home),
        "end" => input.press(SpecialKey::End),
        _ => {
            if let Some(ch) = printable_char(keystroke) {
                input.insert_str(ch);
                true
            } else {
                false
            }
        }
    }
}

pub fn truncate(text: &str, max: usize) -> String {
    if text.chars().count() > max {
        let short: String = text.chars().take(max).collect();
        format!("{short}…")
    } else {
        text.to_string()
    }
}

pub fn project_basename(path: &str) -> String {
    std::path::Path::new(path)
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| path.to_string())
}

pub fn section_title(text: &str) -> Div {
    div()
        .pb_1()
        .text_xs()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(SUBTLE))
        .child(text.to_uppercase())
}

pub fn empty_hint(text: &str) -> Div {
    div()
        .w_full()
        .p_4()
        .rounded_lg()
        .border_1()
        .border_color(rgb(BORDER))
        .text_sm()
        .text_color(rgb(SUBTLE))
        .child(text.to_string())
}

/// A quiet neutral button. `color` only selects a subtle semantic tint so
/// actions do not read like blue web links.
pub fn button(
    id: impl Into<ElementId>,
    label: impl Into<String>,
    color: u32,
    on_click: impl Fn(&ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    let label = label.into();
    let (bg, border, fg, hover_bg, hover_border) = match color {
        ACCENT => (
            ACCENT_SOFT,
            ACCENT_BORDER,
            ACCENT_TEXT,
            0x1c2c48,
            BORDER_STRONG,
        ),
        ERROR => (0x2a1717, 0x4b2424, 0xf3a1a1, 0x351b1b, 0x6a3030),
        OK => (0x142117, 0x263c2b, 0xb5e2a8, 0x1a2a1d, 0x34523d),
        WARN => (0x241d12, 0x453722, 0xf0c882, 0x2d2416, 0x5a4830),
        _ => (
            SURFACE,
            BORDER,
            if color == SUBTLE { MUTED } else { color },
            SURFACE_HI,
            BORDER_STRONG,
        ),
    };
    div()
        .id(id)
        .px_3()
        .py_1()
        .rounded_md()
        .bg(rgb(bg))
        .border_1()
        .border_color(rgb(border))
        .text_sm()
        .font_weight(FontWeight::MEDIUM)
        .text_color(rgb(fg))
        .cursor_pointer()
        .hover(move |style| style.bg(rgb(hover_bg)).border_color(rgb(hover_border)))
        .on_click(on_click)
        .child(label)
}

/// The main call to action: a compact filled accent button with dark text.
pub fn primary_button(
    id: impl Into<ElementId>,
    label: impl Into<String>,
    on_click: impl Fn(&ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .px_3()
        .py_1()
        .rounded_md()
        .bg(rgb(ACCENT))
        .text_sm()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(crate::theme::BG))
        .cursor_pointer()
        .hover(|style| style.bg(rgb(0x8aa8ff)))
        .on_click(on_click)
        .child(label.into())
}

/// A borderless text action for secondary controls and inline links.
pub fn ghost_button(
    id: impl Into<ElementId>,
    label: impl Into<String>,
    on_click: impl Fn(&ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .px_2()
        .py_1()
        .rounded_md()
        .text_xs()
        .font_weight(FontWeight::MEDIUM)
        .text_color(rgb(MUTED))
        .cursor_pointer()
        .hover(|style| style.bg(rgb(SURFACE)))
        .on_click(on_click)
        .child(label.into())
}

/// A compact square icon button for toolbars and overlays.
pub fn icon_button(
    id: impl Into<ElementId>,
    glyph: impl Into<String>,
    on_click: impl Fn(&ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .size(px_size(28.0))
        .flex()
        .items_center()
        .justify_center()
        .rounded_md()
        .text_color(rgb(MUTED))
        .cursor_pointer()
        .hover(|style| style.bg(rgb(SURFACE_HI)))
        .on_click(on_click)
        .child(glyph.into())
}

/// A small rounded selector chip, used for model/reasoning and tabs.
pub fn chip_button(
    id: impl Into<ElementId>,
    label: impl Into<String>,
    active: bool,
    on_click: impl Fn(&ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .px_2()
        .py_1()
        .rounded_full()
        .border_1()
        .border_color(rgb(if active { ACCENT_BORDER } else { BORDER }))
        .bg(rgb(if active { ACCENT_SOFT } else { SURFACE }))
        .text_xs()
        .font_weight(FontWeight::MEDIUM)
        .text_color(rgb(if active { ACCENT_TEXT } else { MUTED }))
        .cursor_pointer()
        .hover(move |style| {
            style
                .bg(rgb(if active { ACCENT_SOFT } else { SURFACE_HI }))
                .border_color(rgb(if active { ACCENT_BORDER } else { BORDER_STRONG }))
        })
        .on_click(on_click)
        .child(label.into())
}

/// A small keyboard-key cap for shortcut hints.
pub fn kbd(label: impl Into<String>) -> Div {
    div()
        .px_2()
        .py_0p5()
        .rounded_sm()
        .bg(rgb(SURFACE))
        .border_1()
        .border_color(rgb(BORDER))
        .font_family("Menlo")
        .text_xs()
        .text_color(rgb(SUBTLE))
        .child(label.into())
}

/// A quiet sidebar navigation row.
pub fn nav_button(
    id: impl Into<ElementId>,
    label: impl Into<String>,
    on_click: impl Fn(&ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .w_full()
        .px_2()
        .py_1()
        .rounded_md()
        .text_color(rgb(MUTED))
        .text_xs()
        .cursor_pointer()
        .hover(|style| style.bg(rgb(SURFACE)).text_color(rgb(TEXT)))
        .on_click(on_click)
        .child(label.into())
}

fn px_size(value: f32) -> gpui::Pixels {
    gpui::px(value)
}
