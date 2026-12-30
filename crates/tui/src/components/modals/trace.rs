use super::super::super::state::TuiState;
use crate::theme;
use ratatui::{
    Frame,
    layout::Rect,
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, Paragraph},
};

fn truncate(text: &str, width: usize) -> String {
    if width == 0 {
        return String::new();
    }
    if text.chars().count() <= width {
        return text.to_string();
    }
    if width <= 1 {
        return "…".into();
    }
    let mut out: String = text.chars().take(width - 1).collect();
    out.push('…');
    out
}

fn level_style(level: &str) -> Style {
    match level {
        "error" => Style::default().fg(theme::error()),
        "warn" | "warning" => Style::default().fg(theme::warning()),
        _ => Style::default().fg(theme::body()),
    }
}

pub(crate) fn trace(f: &mut Frame, area: Rect, state: &TuiState) {
    let width = area.width.saturating_sub(4).clamp(1, 140);
    let height = area.height.saturating_sub(4).clamp(1, 40);
    let popup = Rect {
        x: area.x + area.width.saturating_sub(width) / 2,
        y: area.y + area.height.saturating_sub(height) / 2,
        width,
        height,
    };
    f.render_widget(Clear, popup);
    let follow = if state.trace_follow { "live" } else { "paused" };
    let title =
        format!(" Live trace · {follow} · ↑/↓ PgUp/PgDn scroll · f follow · c clear · Esc close ");
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(theme::accent()))
        .title(title);
    let inner = block.inner(popup);
    f.render_widget(block, popup);

    if state.trace_lines.is_empty() {
        let lines = vec![
            Line::from(Span::styled(
                "Waiting for live trace events…",
                Style::default()
                    .fg(theme::accent())
                    .add_modifier(Modifier::BOLD),
            )),
            Line::from(Span::styled(
                "Events stream in memory while this view is open; run a prompt or tool to see them.",
                Style::default().fg(theme::muted()),
            )),
        ];
        f.render_widget(Paragraph::new(lines), inner);
        return;
    }

    let visible = inner.height as usize;
    if visible == 0 {
        return;
    }
    let total = state.trace_lines.len();
    let scroll = state.trace_scroll.min(total.saturating_sub(1));
    let end = total.saturating_sub(scroll);
    let start = end.saturating_sub(visible);
    let width = inner.width as usize;
    let lines: Vec<Line<'static>> = state.trace_lines[start..end]
        .iter()
        .map(|record| {
            let text = truncate(&record.formatted(), width);
            let style = if record.level == "info" {
                Style::default().fg(theme::muted())
            } else {
                level_style(&record.level)
            };
            Line::from(Span::styled(text, style))
        })
        .collect();
    f.render_widget(Paragraph::new(lines), inner);
}
