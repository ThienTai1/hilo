//! Find-in-transcript panel rendering.

use gpui::{Div, InteractiveElement, ParentElement, Styled, div, px, rgb};

use hilo_shared::theme::{
    ACCENT_BORDER, BORDER, CODE_BG, MUTED, SUBTLE, SURFACE, SURFACE_HI, TEXT,
};
use hilo_shared::widgets::empty_hint;

use crate::model::FindMatch;

/// Data needed to render the Find panel.
pub struct FindPanelData {
    pub query: String,
    pub cursor: usize,
    pub matches: Vec<FindMatch>,
    pub selected: Option<usize>,
}

pub fn render_find_panel(data: &FindPanelData) -> Div {
    let query = &data.query;
    let mut panel = div().flex().flex_col().gap_2();
    let mut shown = query.clone();
    let cursor = data.cursor.min(shown.len());
    shown.insert(cursor, '▌');
    panel = panel.child(
        div()
            .id("find-input-box")
            .w_full()
            .px_3()
            .py_2()
            .rounded_lg()
            .bg(rgb(CODE_BG))
            .border_1()
            .border_color(rgb(ACCENT_BORDER))
            .text_sm()
            .text_color(rgb(if query.is_empty() { SUBTLE } else { TEXT }))
            .child(if query.is_empty() {
                "type to search the transcript…▌".to_string()
            } else {
                shown
            }),
    );
    if query.trim().is_empty() {
        return panel.child(empty_hint(
            "Type to list matching transcript entries, or use /find <text>.",
        ));
    }
    panel = panel.child(div().text_xs().text_color(rgb(MUTED)).child(format!(
        "{} match(es) for \"{}\"",
        data.matches.len(),
        query
    )));
    if data.matches.is_empty() {
        return panel.child(empty_hint("No matching entries in the visible transcript."));
    }
    let mut list = div().flex().flex_col().gap_1();
    for (offset, entry) in data.matches.iter().enumerate() {
        let selected = data.selected == Some(offset);
        list = list.child(
            div()
                .w_full()
                .p_3()
                .rounded_lg()
                .border_1()
                .border_color(rgb(if selected { ACCENT_BORDER } else { BORDER }))
                .bg(rgb(if selected { SURFACE_HI } else { SURFACE }))
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .text_xs()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(rgb(SUBTLE))
                        .child(format!(
                            "#{} · {}{}",
                            entry.index + 1,
                            entry.role,
                            if selected { " · selected" } else { "" }
                        )),
                )
                .child(
                    div()
                        .text_sm()
                        .line_height(px(21.))
                        .text_color(rgb(TEXT))
                        .child(entry.text.clone()),
                ),
        );
    }
    panel.child(list).child(
        div()
            .text_xs()
            .text_color(rgb(SUBTLE))
            .child("Type to edit query · Enter / Cmd+G next · Shift+Enter previous · Esc closes"),
    )
}
