use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout, Rect},
    style::{Modifier, Style},
    symbols,
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, LineGauge, Padding, Paragraph, Wrap},
};

use super::super::state::{Speaker, TuiState};
use crate::theme;

pub const SIDEBAR_WIDTH: u16 = 28;
pub const MIN_TERMINAL_WIDTH: u16 = 100;

/// Render the minimalist collapsible sidebar (servers, context gauge, recent sessions, touched files).
pub fn sidebar(f: &mut Frame, area: Rect, s: &TuiState) {
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(theme::muted()))
        .padding(Padding::horizontal(1))
        .title(Span::styled(
            " Ctrl+B ",
            Style::default().fg(theme::muted()),
        ));
    let inner = block.inner(area);
    f.render_widget(block, area);

    let (context_ratio, context_label) = match (s.context_tokens, s.context_window) {
        (Some(used), Some(win)) if win > 0 => {
            let ratio = (used as f64 / win as f64).clamp(0.0, 1.0);
            let pct = (ratio * 100.0).round() as usize;
            (Some(ratio), format!("{used}/{win} ({pct}%)"))
        }
        (Some(used), _) => (None, format!("{used} tokens")),
        _ => (None, "—".to_string()),
    };

    let (top_area, gauge_area, bottom_area) = if context_ratio.is_some() && inner.height >= 8 {
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(s.endpoints.len().max(1) as u16 + 3),
                Constraint::Length(2),
                Constraint::Min(1),
            ])
            .split(inner);
        (chunks[0], Some(chunks[1]), Some(chunks[2]))
    } else {
        (inner, None, None)
    };

    let mut top_lines: Vec<Line<'static>> = Vec::new();
    top_lines.push(Line::from(Span::styled(
        "Servers",
        Style::default()
            .fg(theme::accent())
            .add_modifier(Modifier::BOLD),
    )));
    if s.endpoints.is_empty() {
        top_lines.push(Line::from(Span::styled(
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
            top_lines.push(Line::from(vec![
                Span::styled(marker, marker_style),
                Span::styled(ep.name.clone(), name_style),
            ]));
        }
    }
    top_lines.push(Line::default());
    top_lines.push(Line::from(Span::styled(
        "Context",
        Style::default()
            .fg(theme::accent())
            .add_modifier(Modifier::BOLD),
    )));
    if gauge_area.is_none() {
        top_lines.push(Line::from(Span::styled(
            format!("  {context_label}"),
            Style::default().fg(theme::body()),
        )));
    }
    f.render_widget(
        Paragraph::new(top_lines).wrap(Wrap { trim: false }),
        top_area,
    );

    if let (Some(ratio), Some(g_area)) = (context_ratio, gauge_area) {
        let gauge = LineGauge::default()
            .ratio(ratio)
            .label(Span::styled(
                context_label,
                Style::default().fg(theme::body()),
            ))
            .filled_symbol(symbols::line::THICK.horizontal)
            .unfilled_symbol(symbols::line::THICK.horizontal)
            .filled_style(Style::default().fg(theme::accent()))
            .unfilled_style(Style::default().fg(theme::muted()));
        f.render_widget(gauge, g_area);
    }

    let Some(b_area) = bottom_area else {
        return;
    };

    let mut bottom_lines: Vec<Line<'static>> = Vec::new();
    bottom_lines.push(Line::from(Span::styled(
        "Sessions",
        Style::default()
            .fg(theme::accent())
            .add_modifier(Modifier::BOLD),
    )));
    if s.sessions.is_empty() {
        bottom_lines.push(Line::from(Span::styled(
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
            bottom_lines.push(Line::from(vec![
                Span::styled(marker, marker_style),
                Span::styled(label.to_string(), name_style),
            ]));
        }
    }
    bottom_lines.push(Line::default());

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
        bottom_lines.push(Line::from(Span::styled(
            "Files",
            Style::default()
                .fg(theme::accent())
                .add_modifier(Modifier::BOLD),
        )));
        for path in files.iter().take(8) {
            bottom_lines.push(Line::from(Span::styled(
                format!("  {path}"),
                Style::default().fg(theme::muted()),
            )));
        }
    }

    f.render_widget(
        Paragraph::new(bottom_lines).wrap(Wrap { trim: false }),
        b_area,
    );
}
