#![allow(unused_imports)]

use super::super::super::state::TuiState;
use crate::theme;
use ratatui::{
    Frame,
    layout::{Alignment, Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, Paragraph, Wrap},
};

pub(crate) fn rename(f: &mut Frame, area: Rect, s: &TuiState) {
    let Some(dialog) = &s.rename else {
        return;
    };
    let width = area.width.min(72);
    let height = 8.min(area.height.saturating_sub(2)).max(5);
    let popup = Rect {
        x: area.x + (area.width - width) / 2,
        y: area.y + (area.height - height) / 2,
        width,
        height,
    };
    f.render_widget(Clear, popup);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(theme::accent()))
        .title(" Rename session ");
    let inner = block.inner(popup);
    f.render_widget(block, popup);

    let chars: Vec<char> = dialog.input.chars().collect();
    let cursor = dialog.cursor.min(chars.len());
    let mut spans = vec![Span::styled("›  ", Style::default().fg(theme::accent()))];
    if chars.is_empty() {
        spans.push(Span::styled(
            " ",
            Style::default().fg(theme::on_accent()).bg(theme::accent()),
        ));
        spans.push(Span::styled(
            "(untitled)",
            Style::default().fg(theme::muted()),
        ));
    } else {
        if cursor > 0 {
            spans.push(Span::styled(
                chars[..cursor].iter().collect::<String>(),
                Style::default().fg(theme::strong()),
            ));
        }
        let current = chars.get(cursor).copied().unwrap_or(' ');
        spans.push(Span::styled(
            current.to_string(),
            Style::default().fg(theme::on_accent()).bg(theme::accent()),
        ));
        if cursor + 1 < chars.len() {
            spans.push(Span::styled(
                chars[cursor + 1..].iter().collect::<String>(),
                Style::default().fg(theme::strong()),
            ));
        }
    }

    let lines = vec![
        Line::from(Span::styled(
            "Session title",
            Style::default()
                .fg(theme::strong())
                .add_modifier(Modifier::BOLD),
        )),
        Line::from(""),
        Line::from(spans),
        Line::from(""),
        Line::from(Span::styled(
            "Enter save  ·  Esc cancel  ·  empty clears the title",
            Style::default().fg(theme::muted()),
        )),
    ];
    f.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), inner);
}
