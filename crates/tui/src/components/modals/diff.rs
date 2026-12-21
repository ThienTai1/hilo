use super::super::super::state::TuiState;
use crate::{theme, tui::widgets::diff_view};
use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout, Rect},
    style::Style,
    text::Line,
    widgets::{Block, Borders, Clear, Paragraph},
};

pub(crate) fn diff(frame: &mut Frame, area: Rect, state: &TuiState) {
    let Some(index) = state.diff_entry else {
        return;
    };
    let Some(entry) = state.entries.get(index) else {
        return;
    };
    let Some(contents) = entry.ui_detail.as_deref() else {
        return;
    };
    let file = contents
        .lines()
        .find_map(|line| line.strip_prefix("+++ b/"))
        .unwrap_or("tool output");
    let width = area.width.saturating_sub(8).min(116);
    let height = area.height.saturating_sub(4).min(32);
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
        .title(format!(" Diff · {file} "));
    let inner = block.inner(popup);
    frame.render_widget(block, popup);
    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Min(1), Constraint::Length(1)])
        .split(inner);
    let lines: Vec<Line<'static>> = diff_view::render(contents, rows[0].width as usize)
        .into_iter()
        .skip(state.diff_scroll)
        .collect();
    frame.render_widget(Paragraph::new(lines), rows[0]);
    frame.render_widget(
        Paragraph::new("↑/↓ scroll · Ctrl+Y copy diff · Esc close")
            .style(Style::default().fg(theme::muted())),
        rows[1],
    );
}
