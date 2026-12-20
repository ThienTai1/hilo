use super::super::super::state::TuiState;
use crate::theme;
use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, List, ListItem, ListState},
};

pub(crate) fn mcp(frame: &mut Frame, area: Rect, state: &TuiState) {
    let width = area.width.min(96);
    let height = area.height.min((state.mcp_items.len() as u16 + 5).max(7));
    let popup = Rect {
        x: area.x + area.width.saturating_sub(width) / 2,
        y: area.y + area.height.saturating_sub(height) / 2,
        width,
        height,
    };
    frame.render_widget(Clear, popup);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(theme::accent()))
        .title(" MCP tools · Enter/Space toggle · Esc close ");
    let inner = block.inner(popup);
    frame.render_widget(block, popup);
    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(1), Constraint::Min(1)])
        .split(inner);
    frame.render_widget(
        ratatui::widgets::Paragraph::new("Only checked tools are sent to the model"),
        rows[0],
    );
    let items = state
        .mcp_items
        .iter()
        .map(|tool| {
            let marker = if tool.enabled { "[x]" } else { "[ ]" };
            ListItem::new(Line::from(vec![
                Span::styled(format!("{marker} "), Style::default().fg(theme::accent())),
                Span::styled(
                    tool.qualified_name.clone(),
                    Style::default().add_modifier(Modifier::BOLD),
                ),
                Span::raw(format!("  ·  {}  ·  {}", tool.server, tool.description)),
            ]))
        })
        .collect::<Vec<_>>();
    let mut list_state = ListState::default().with_selected(Some(state.mcp_selected));
    frame.render_stateful_widget(
        List::new(items).highlight_style(Style::default().bg(theme::accent()).fg(theme::body())),
        rows[1],
        &mut list_state,
    );
}
