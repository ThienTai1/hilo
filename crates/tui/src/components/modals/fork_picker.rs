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

pub(crate) fn fork_picker(f: &mut Frame, area: Rect, s: &TuiState) {
    let width = area.width.min(96);
    let row_count = s.fork_picker_entries.len().max(1);
    let height = (row_count as u16 + 4)
        .min(area.height.saturating_sub(2))
        .max(5);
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
        .title(" Fork from message  ·  Enter fork  ·  Esc close ");
    let inner = block.inner(popup);
    f.render_widget(block, popup);

    if s.fork_picker_entries.is_empty() {
        f.render_widget(Paragraph::new("No messages in this session yet."), inner);
        return;
    }

    let visible = inner.height as usize;
    let selected = s.fork_picker_selected.min(s.fork_picker_entries.len() - 1);
    let start = selected
        .saturating_sub(visible.saturating_sub(1))
        .min(s.fork_picker_entries.len().saturating_sub(visible.max(1)));
    let rows = s
        .fork_picker_entries
        .iter()
        .enumerate()
        .skip(start)
        .take(visible.max(1))
        .map(|(index, entry)| {
            let is_selected = index == selected;
            let style = if is_selected {
                Style::default()
                    .fg(theme::on_accent())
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
            Line::from(vec![
                Span::styled(
                    format!(
                        "{} {:>3}  {:<9}  ",
                        if is_selected { "›" } else { " " },
                        entry.entry_index + 1,
                        entry.role
                    ),
                    style,
                ),
                Span::styled(entry.preview.clone(), muted),
            ])
        })
        .collect::<Vec<_>>();
    f.render_widget(Paragraph::new(rows), inner);
}
