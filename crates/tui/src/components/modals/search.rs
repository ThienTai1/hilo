use super::super::super::state::TuiState;
use crate::theme;
use ratatui::{
    Frame,
    layout::Rect,
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, Paragraph},
};

/// Compact transcript search bar anchored just above the composer.
pub(crate) fn search(f: &mut Frame, input: Rect, s: &TuiState) {
    if !s.search_open {
        return;
    }
    let width = input.width.min(84);
    let height = 3;
    let area = Rect {
        x: input.x,
        y: input.y.saturating_sub(height),
        width,
        height,
    };
    let count = if s.search_query.trim().is_empty() {
        String::new()
    } else if s.search_matches.is_empty() {
        " · no matches".to_string()
    } else {
        format!(" · {}/{}", s.search_match_index + 1, s.search_matches.len())
    };
    f.render_widget(Clear, area);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(theme::accent()))
        .title(format!(" Search transcript{count} "));
    let inner = block.inner(area);
    f.render_widget(block, area);

    let mut spans = vec![Span::styled(
        "›  ",
        Style::default()
            .fg(theme::accent())
            .add_modifier(Modifier::BOLD),
    )];
    if s.search_query.is_empty() {
        spans.push(Span::styled(
            " ",
            Style::default().fg(theme::on_accent()).bg(theme::accent()),
        ));
        spans.push(Span::styled(
            " type to search · Enter keep matches · Esc cancel",
            Style::default().fg(theme::muted()),
        ));
    } else {
        spans.push(Span::styled(
            s.search_query.clone(),
            Style::default().fg(theme::strong()),
        ));
        spans.push(Span::styled(
            " ",
            Style::default().fg(theme::on_accent()).bg(theme::accent()),
        ));
    }
    f.render_widget(Paragraph::new(Line::from(spans)), inner);
}
