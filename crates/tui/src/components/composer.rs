use super::super::state::TuiState;
use crate::theme;
use ratatui::{
    Frame,
    layout::Rect,
    style::{Color, Style},
    text::Span,
    widgets::{Block, Borders, Paragraph},
};
use ratatui_textarea::{CursorMove, TextArea, WrapMode};

pub(crate) fn composer(f: &mut Frame, a: Rect, s: &TuiState) {
    let color = if s.running {
        theme::warning()
    } else {
        theme::accent()
    };
    let b = Block::default()
        .borders(Borders::TOP | Borders::BOTTOM)
        .border_style(Style::default().fg(color));
    let inner = b.inner(a);
    f.render_widget(b, a);
    let text_area = Rect {
        x: inner.x.saturating_add(3),
        width: inner.width.saturating_sub(3),
        ..inner
    };
    f.render_widget(
        Paragraph::new(Span::styled("›  ", Style::default().fg(theme::accent()))),
        Rect { height: 1, ..inner },
    );
    let mut textarea = TextArea::from(s.input.split('\n').collect::<Vec<_>>());
    textarea.set_style(Style::default().fg(if s.running {
        theme::muted()
    } else {
        Color::White
    }));
    textarea.set_placeholder_text("Ask Hilo…");
    textarea.set_placeholder_style(Style::default().fg(theme::muted()));
    textarea.set_cursor_line_style(Style::default());
    textarea.set_wrap_mode(WrapMode::Word);
    let before_cursor: String = s.input.chars().take(s.cursor).collect();
    let row = before_cursor.matches('\n').count();
    let column = before_cursor
        .rsplit('\n')
        .next()
        .unwrap_or_default()
        .chars()
        .count();
    textarea.move_cursor(CursorMove::Jump(row as u16, column as u16));
    f.render_widget(&textarea, text_area);
}

pub(crate) fn composer_height(s: &TuiState, width: u16) -> u16 {
    let content_width = width.saturating_sub(4).max(1) as usize;
    let visual_rows = if s.input.is_empty() {
        1
    } else {
        s.input
            .split('\n')
            .map(|line| line.chars().count().div_ceil(content_width).max(1))
            .sum::<usize>()
    };
    // Top and bottom separators plus the wrapped input rows.
    (visual_rows.clamp(1, 6) as u16) + 2
}

#[cfg(test)]
mod tests {
    use super::*;
    use hilo_core::session::{Session, SessionMeta};
    use std::path::PathBuf;

    fn state() -> TuiState {
        TuiState::from_session(&Session::new(SessionMeta::new(
            PathBuf::from("/repo"),
            "local",
            "qwen",
        )))
    }

    #[test]
    fn height_is_input_rows_plus_top_and_bottom_separators() {
        let mut s = state();
        assert_eq!(composer_height(&s, 80), 3);
        s.input = "hello".into();
        assert_eq!(composer_height(&s, 80), 3);
        s.input = "one\ntwo\nthree".into();
        assert_eq!(composer_height(&s, 80), 5);
        s.input = "🥳".repeat(100);
        assert_eq!(composer_height(&s, 10), 8, "input rows stay capped");
    }
}
