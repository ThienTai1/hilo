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
pub(crate) fn session_picker(f: &mut Frame, area: Rect, s: &TuiState) {
    let width = area.width.min(86);
    let row_count = s.sessions.len().max(1);
    let height = (row_count as u16 + 4).min(area.height.saturating_sub(2));
    let popup = Rect {
        x: area.x + (area.width - width) / 2,
        y: area.y + (area.height - height) / 2,
        width,
        height,
    };
    f.render_widget(Clear, popup);
    let title = match &s.session_delete_confirm {
        Some(id) => {
            let short: String = id.chars().take(8).collect();
            format!(" Sessions  ·  Delete #{short}?  ·  y confirm  ·  n/Esc cancel ")
        }
        None => " Sessions  ·  Enter restore  ·  d delete  ·  Esc close ".to_string(),
    };
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(theme::accent()))
        .title(title);
    let inner = block.inner(popup);
    f.render_widget(block, popup);

    if s.sessions.is_empty() {
        f.render_widget(Paragraph::new("No saved sessions for this project."), inner);
        return;
    }

    let visible = inner.height as usize;
    let selected = s.session_picker_selected.min(s.sessions.len() - 1);
    let start = selected
        .saturating_sub(visible.saturating_sub(1))
        .min(s.sessions.len().saturating_sub(visible.max(1)));
    let rows = s
        .sessions
        .iter()
        .enumerate()
        .skip(start)
        .take(visible.max(1))
        .map(|(index, meta)| {
            let is_selected = index == selected;
            let active = meta.id.starts_with(&s.session_id);
            let style = if is_selected {
                Style::default()
                    .fg(Color::Black)
                    .bg(theme::accent())
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(theme::body())
            };
            let muted = if is_selected {
                style
            } else {
                Style::default().fg(theme::muted())
            };
            let short: String = meta.id.chars().take(8).collect();
            let title = match meta.title.as_deref().map(str::trim) {
                Some(title) if !title.is_empty() => title,
                _ => "(untitled)",
            };
            let marker = if active { "●" } else { " " };
            Line::from(vec![
                Span::styled(
                    format!("{} {}", if is_selected { "›" } else { " " }, marker),
                    style,
                ),
                Span::styled(format!(" {title}"), style),
                Span::styled(
                    format!("  {short}  {}/{}", meta.endpoint, meta.model),
                    muted,
                ),
            ])
        })
        .collect::<Vec<_>>();
    f.render_widget(Paragraph::new(rows), inner);
}
