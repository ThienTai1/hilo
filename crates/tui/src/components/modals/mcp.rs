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
    let count = if state.resource_skills_tab {
        state.skill_commands.len()
    } else {
        state.mcp_items.len()
    };
    let height = area.height.min((count as u16 + 6).max(8));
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
        .title(" Resources · Tab switch · Esc close ");
    let inner = block.inner(popup);
    frame.render_widget(block, popup);
    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Min(1),
        ])
        .split(inner);
    frame.render_widget(
        ratatui::widgets::Paragraph::new(Line::from(vec![
            Span::styled(
                " MCP tools ",
                if !state.resource_skills_tab {
                    Style::default()
                        .fg(theme::accent())
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(theme::muted())
                },
            ),
            Span::styled(
                " Skills ",
                if state.resource_skills_tab {
                    Style::default()
                        .fg(theme::accent())
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(theme::muted())
                },
            ),
            Span::styled(
                if state.resource_skills_tab {
                    "Enter inserts /skills <name> into the composer"
                } else {
                    "Enter/Space toggles tools sent to the model"
                },
                Style::default().fg(theme::muted()),
            ),
        ])),
        rows[0],
    );
    frame.render_widget(
        ratatui::widgets::Paragraph::new(format!(" Filter: {}", state.resource_filter)),
        rows[1],
    );
    let items = if state.resource_skills_tab {
        state
            .skill_commands
            .iter()
            .filter(|(name, description)| {
                let filter = state.resource_filter.to_lowercase();
                name.to_lowercase().contains(&filter)
                    || description.to_lowercase().contains(&filter)
            })
            .map(|(name, description)| {
                ListItem::new(Line::from(vec![
                    Span::styled(
                        format!("/skills {name}"),
                        Style::default().add_modifier(Modifier::BOLD),
                    ),
                    Span::raw(format!("  ·  {description}")),
                ]))
            })
            .collect::<Vec<_>>()
    } else {
        state
            .mcp_items
            .iter()
            .filter(|tool| {
                let filter = state.resource_filter.to_lowercase();
                tool.qualified_name.to_lowercase().contains(&filter)
                    || tool.server.to_lowercase().contains(&filter)
                    || tool.description.to_lowercase().contains(&filter)
            })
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
            .collect::<Vec<_>>()
    };
    if items.is_empty() {
        frame.render_widget(
            ratatui::widgets::Paragraph::new(if state.resource_skills_tab {
                "No matching skills discovered."
            } else {
                "No matching MCP tools. Configure servers with /mcp."
            })
            .style(Style::default().fg(theme::muted())),
            rows[2],
        );
        return;
    }
    let mut list_state = ListState::default().with_selected(Some(state.mcp_selected));
    frame.render_stateful_widget(
        List::new(items).highlight_style(Style::default().bg(theme::accent()).fg(theme::body())),
        rows[2],
        &mut list_state,
    );
}
