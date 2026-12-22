use super::super::state::{TuiState, format_tokens};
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
    let mut b = Block::default()
        .borders(Borders::TOP | Borders::BOTTOM)
        .border_style(Style::default().fg(color));
    let input_chars = s.input.chars().count();
    let total_lines = s.input.split('\n').count();
    if s.input.contains('\n') || input_chars >= 80 || !s.paste_chunks.is_empty() {
        let cursor_line = s
            .input
            .chars()
            .take(s.cursor)
            .filter(|c| *c == '\n')
            .count()
            + 1;
        let mut label = if total_lines > 1 {
            format!(
                " Input · line {cursor_line}/{total_lines} · {} chars ",
                format_tokens(input_chars as u64)
            )
        } else {
            format!(" Input · {} chars ", format_tokens(input_chars as u64))
        };
        if !s.paste_chunks.is_empty() {
            label.push_str(&format!("· {} paste ", s.paste_chunks.len()));
            label.push_str(if s.paste_chunks.len() == 1 {
                "block"
            } else {
                "blocks"
            });
            label.push(' ');
        }
        b = b.title(Span::styled(label, Style::default().fg(theme::muted())));
    }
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

#[cfg(test)]
pub(crate) fn composer_height(s: &TuiState, width: u16) -> u16 {
    composer_height_limited(s, width, 6)
}

/// Wrapped-row height capped by the caller so short terminals can reserve
/// space for the transcript.
pub(crate) fn composer_height_limited(s: &TuiState, width: u16, max_rows: u16) -> u16 {
    let content_width = width.saturating_sub(4).max(1) as usize;
    let visual_rows = if s.input.is_empty() {
        1
    } else {
        s.input
            .split('\n')
            .map(|line| line.chars().count().div_ceil(content_width).max(1))
            .sum::<usize>()
    };
    let max_rows = max_rows.max(1) as usize;
    // Top and bottom separators plus the wrapped input rows.
    (visual_rows.clamp(1, max_rows) as u16) + 2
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
    #[test]
    fn limited_height_clamps_for_short_terminals() {
        let mut s = state();
        s.input = (1..=12)
            .map(|index| format!("line {index:02}"))
            .collect::<Vec<_>>()
            .join("\n");
        assert_eq!(composer_height_limited(&s, 80, 6), 8);
        assert_eq!(composer_height_limited(&s, 80, 2), 4);
        assert_eq!(composer_height_limited(&s, 80, 0), 3);
    }

    #[test]
    fn large_multiline_input_shows_cursor_line_indicator_and_scrolls_to_end() {
        use ratatui::{Terminal, backend::TestBackend};

        let mut s = state();
        s.input = (1..=20)
            .map(|index| format!("line {index:02}"))
            .collect::<Vec<_>>()
            .join("\n");
        s.cursor = s.input.chars().count();
        let area = ratatui::layout::Rect::new(0, 0, 60, composer_height(&s, 60));
        let backend = TestBackend::new(60, area.height);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| composer(frame, frame.area(), &s))
            .unwrap();
        let buffer = terminal.backend().buffer();
        let text: String = (0..area.height)
            .map(|y| {
                (0..60)
                    .map(|x| buffer.cell((x, y)).unwrap().symbol())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n");
        assert!(text.contains("Input · line 20/20 · 159 chars"));
        assert!(text.contains("line 20"));
        assert!(!text.contains("line 01"));
    }

    #[test]
    fn composer_indicates_stored_paste_blocks() {
        use ratatui::{Terminal, backend::TestBackend};

        let mut s = state();
        s.input = "[Pasted text #1 · 12 lines · 89 chars]".into();
        s.cursor = s.input.chars().count();
        s.paste_chunks.push(crate::tui::state::PastedChunk {
            token: s.input.clone(),
            text: "x".repeat(89),
        });
        let backend = TestBackend::new(80, 3);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| composer(frame, frame.area(), &s))
            .unwrap();
        let buffer = terminal.backend().buffer();
        let row: String = (0..80)
            .map(|x| buffer.cell((x, 0)).unwrap().symbol())
            .collect();
        assert!(row.contains("1 paste block"));
    }
}
