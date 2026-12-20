use ratatui::{
    Frame,
    layout::Rect,
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Padding, Paragraph, Wrap},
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
            .fg(theme::accent())
            .add_modifier(Modifier::BOLD),
    )));
    if s.endpoints.is_empty() {
        lines.push(Line::from(Span::styled(
            "  (none)",
            Style::default().fg(theme::muted()),
        )));
    } else {
        for ep in &s.endpoints {
            let active = ep.name == s.endpoint;
            let (marker, marker_style, name_style) = if active {
                (
                    "● ",
                    Style::default().fg(theme::accent()),
                    Style::default()
                        .fg(theme::body())
                        .add_modifier(Modifier::BOLD),
                )
            } else {
                (
                    "  ",
                    Style::default().fg(theme::muted()),
                    Style::default().fg(theme::muted()),
                )
            };
            lines.push(Line::from(vec![
                Span::styled(marker, marker_style),
                Span::styled(ep.name.clone(), name_style),
            ]));
        }
    }
    lines.push(Line::default());

    // 2. Context & Usage
    lines.push(Line::from(Span::styled(
        "Context",
        Style::default()
            .fg(theme::accent())
            .add_modifier(Modifier::BOLD),
    )));
    let usage = match (s.context_tokens, s.context_window) {
        (Some(used), Some(win)) if win > 0 => {
            let pct = ((used as f64 / win as f64) * 100.0).round() as usize;
            format!("  {used} / {win} ({pct}%)")
        }
        (Some(used), _) => format!("  {used} tokens"),
        _ => "  —".to_string(),
    };
    lines.push(Line::from(Span::styled(
        usage,
        Style::default().fg(theme::body()),
    )));
    lines.push(Line::default());

    // 3. Recent Sessions
    lines.push(Line::from(Span::styled(
        "Sessions",
        Style::default()
            .fg(theme::accent())
            .add_modifier(Modifier::BOLD),
    )));
    if s.sessions.is_empty() {
        lines.push(Line::from(Span::styled(
            "  (current)",
            Style::default().fg(theme::muted()),
        )));
    } else {
        for meta in s.sessions.iter().take(5) {
            let active = s.session_id == meta.id;
            let label = meta
                .title
                .as_deref()
                .filter(|t| !t.trim().is_empty())
                .unwrap_or_else(|| meta.id.get(..8).unwrap_or(&meta.id));
            let (marker, marker_style, name_style) = if active {
                (
                    "● ",
                    Style::default().fg(theme::accent()),
                    Style::default()
                        .fg(theme::body())
                        .add_modifier(Modifier::BOLD),
                )
            } else {
                (
                    "  ",
                    Style::default().fg(theme::muted()),
                    Style::default().fg(theme::muted()),
                )
            };
            lines.push(Line::from(vec![
                Span::styled(marker, marker_style),
                Span::styled(label.to_string(), name_style),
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
                .fg(theme::accent())
                .add_modifier(Modifier::BOLD),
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
        .border_style(Style::default().fg(theme::muted()))
        .padding(Padding::horizontal(1))
        .title(Span::styled(
            " Ctrl+B ",
            Style::default().fg(theme::muted()),
        ));
    let paragraph = Paragraph::new(lines)
        .block(block)
        .wrap(Wrap { trim: false });
    f.render_widget(paragraph, area);
}
