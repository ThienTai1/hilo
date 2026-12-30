#![allow(unused_imports)]

use super::super::super::state::TuiState;
use crate::theme;
use hilo_core::auth::AuthPrompt;
use ratatui::{
    Frame,
    layout::{Alignment, Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, Paragraph, Wrap},
};
pub(crate) fn model_picker(f: &mut Frame, area: Rect, s: &TuiState) {
    let width = area.width.min(76);
    let endpoint_name = s.model_picker_endpoint_name();
    let row_count = s.models.len().max(1);
    let height = (row_count as u16 + 4).min(area.height.saturating_sub(2));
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
        .title(format!(" Models · {} ", endpoint_name));
    let inner = block.inner(popup);
    f.render_widget(block, popup);

    // Endpoint switcher row: shows every configured endpoint so the picker can
    // move between providers instead of only listing the active one's models.
    let columns = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(1), Constraint::Min(0)])
        .split(inner);
    let endpoint_tabs = s
        .endpoints
        .iter()
        .flat_map(|endpoint| {
            let active = endpoint.name == endpoint_name;
            let style = if active {
                Style::default()
                    .fg(theme::on_accent())
                    .bg(theme::accent())
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(theme::muted())
            };
            [
                Span::styled(format!(" {} ", endpoint.name), style),
                Span::raw(" "),
            ]
        })
        .collect::<Vec<_>>();
    f.render_widget(Paragraph::new(Line::from(endpoint_tabs)), columns[0]);
    let body = columns[1];

    if s.models_loading {
        f.render_widget(Paragraph::new("Loading models…"), body);
        return;
    }
    if let Some(error) = &s.models_error {
        f.render_widget(
            Paragraph::new(format!("Could not load models: {error}")).wrap(Wrap { trim: false }),
            body,
        );
        return;
    }
    if s.models.is_empty() {
        f.render_widget(
            Paragraph::new("No models available for this endpoint."),
            body,
        );
        return;
    }

    let provider = s
        .endpoints
        .iter()
        .find(|endpoint| endpoint.name == endpoint_name)
        .map(|endpoint| endpoint.provider.as_str())
        .unwrap_or("provider")
        .to_string();
    let rows = s
        .models
        .iter()
        .enumerate()
        .map(|(index, model)| {
            let selected = index == s.model_picker_selected;
            let active = model == &s.model;
            let style = if selected {
                Style::default()
                    .fg(theme::on_accent())
                    .bg(theme::accent())
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(theme::body())
            };
            Line::from(vec![
                Span::styled(
                    format!("{} {}", if selected { "›" } else { " " }, model),
                    style,
                ),
                Span::styled(
                    format!("  {provider}"),
                    if selected {
                        style
                    } else {
                        Style::default().fg(theme::muted())
                    },
                ),
                Span::styled(
                    if active { "  (current)" } else { "" },
                    Style::default().fg(theme::assistant()),
                ),
            ])
        })
        .collect::<Vec<_>>();
    f.render_widget(Paragraph::new(rows), body);
}
