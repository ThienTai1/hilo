use ratatui::{
    Frame,
    layout::Rect,
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph, Wrap},
};

use super::super::state::{Speaker, TuiState};
use crate::theme;

pub const SIDEBAR_WIDTH: u16 = 28;
pub const MIN_TERMINAL_WIDTH: u16 = 100;

/// Render the minimalist collapsible sidebar (servers, context, recent sessions, touched files).
pub fn sidebar(f: &mut Frame, area: Rect, s: &TuiState) {
    let mut lines: Vec<Line<'static>> = Vec::new();

    // 1. Servers / Endpoints
    lines.push(Line::from(Span::styled(
        "Servers",
        Style::default()
            .add_modifier(Modifier::BOLD)
            .add_modifier(Modifier::UNDERLINED),
    )));
    if s.endpoints.is_empty() {
        lines.push(Line::from(Span::styled("  (none)", theme::muted())));
    } else {
        for ep in &s.endpoints {
            let active = ep.name == s.endpoint;
            let marker = if active { "● " } else { "  " };
            let style = if active {
                Style::default().add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(theme::muted())
            };
            lines.push(Line::from(vec![
                Span::styled(marker, style),
                Span::styled(ep.name.clone(), style),
            ]));
        }
    }
    lines.push(Line::default());

    // 2. Context & Usage
    lines.push(Line::from(Span::styled(
        "Context",
        Style::default()
            .add_modifier(Modifier::BOLD)
            .add_modifier(Modifier::UNDERLINED),
    )));
    let usage = match (s.context_tokens, s.context_window) {
        (Some(used), Some(win)) if win > 0 => {
            let pct = ((used as f64 / win as f64) * 100.0).round() as usize;
            format!("  {used} / {win} ({pct}%)")
        }
        (Some(used), _) => format!("  {used} tokens"),
        _ => "  —".to_string(),
    };
    lines.push(Line::from(Span::styled(usage, theme::muted())));
    lines.push(Line::default());

    // 3. Recent Sessions
    lines.push(Line::from(Span::styled(
        "Sessions",
        Style::default()
            .add_modifier(Modifier::BOLD)
            .add_modifier(Modifier::UNDERLINED),
    )));
    if s.sessions.is_empty() {
        lines.push(Line::from(Span::styled("  (current)", theme::muted())));
    } else {
        for meta in s.sessions.iter().take(5) {
            let active = s.session_id == meta.id;
            let marker = if active { "● " } else { "  " };
            let label = meta
                .title
                .as_deref()
                .filter(|t| !t.trim().is_empty())
                .unwrap_or_else(|| meta.id.get(..8).unwrap_or(&meta.id));
            let style = if active {
                Style::default().add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(theme::muted())
            };
            lines.push(Line::from(vec![
                Span::styled(marker, style),
                Span::styled(label.to_string(), style),
            ]));
        }
    }
    lines.push(Line::default());

    // 4. Modified Files (from write/edit tool cards)
    let mut files: Vec<String> = Vec::new();
    for entry in &s.entries {
        if entry.speaker == Speaker::Tool {
            let first = entry.text.lines().next().unwrap_or_default();
            if let Some(rest) = first
                .strip_prefix("write  ")
                .or_else(|| first.strip_prefix("edit  "))
            {
                let path = rest.trim().to_string();
                if !path.is_empty() && !files.contains(&path) {
                    files.push(path);
                }
            }
        }
    }
    if !files.is_empty() {
        lines.push(Line::from(Span::styled(
            "Files",
            Style::default()
                .add_modifier(Modifier::BOLD)
                .add_modifier(Modifier::UNDERLINED),
        )));
        for path in files.iter().take(8) {
            lines.push(Line::from(Span::styled(
                format!("  {path}"),
                Style::default().fg(theme::muted()),
            )));
        }
    }

    let block = Block::default()
        .borders(Borders::LEFT)
        .border_style(theme::muted())
        .title(Span::styled(" Ctrl+B ", theme::muted()));
    let paragraph = Paragraph::new(lines)
        .block(block)
        .wrap(Wrap { trim: false });
    f.render_widget(paragraph, area);
}
