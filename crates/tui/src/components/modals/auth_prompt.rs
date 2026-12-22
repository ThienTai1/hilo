#![allow(unused_imports)]

use super::super::super::state::PendingAuthPrompt;
use crate::theme;
use hilo_core::auth::AuthPrompt;
use ratatui::{
    Frame,
    layout::{Alignment, Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, Paragraph, Wrap},
};
pub(crate) fn auth_prompt(f: &mut Frame, area: Rect, p: &PendingAuthPrompt) {
    let width = area.width.min(78);
    let max_height = area.height.saturating_sub(2).max(6);
    let height = match &p.prompt {
        AuthPrompt::Select { options, .. } => (options.len() as u16 + 6).min(max_height),
        _ => 7.min(max_height),
    };
    let popup = Rect {
        x: area.x + (area.width - width) / 2,
        y: area.y + (area.height - height) / 2,
        width,
        height,
    };
    f.render_widget(Clear, popup);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(theme::warning()))
        .title(" Provider sign-in ");
    let inner = block.inner(popup);
    f.render_widget(block, popup);

    let mut lines = vec![Line::from(Span::styled(
        p.prompt.message().to_string(),
        Style::default()
            .fg(theme::strong())
            .add_modifier(Modifier::BOLD),
    ))];
    match &p.prompt {
        AuthPrompt::Select { options, .. } => {
            lines.push(Line::from(""));
            for (index, option) in options.iter().enumerate() {
                let selected = index == p.selected;
                let style = if selected {
                    Style::default()
                        .fg(theme::on_accent())
                        .bg(theme::accent())
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(theme::body())
                };
                let mut spans = vec![Span::styled(
                    format!("{} {}", if selected { "›" } else { " " }, option.label),
                    style,
                )];
                if let Some(description) = &option.description {
                    spans.push(Span::styled(
                        format!("  {description}"),
                        if selected {
                            style
                        } else {
                            Style::default().fg(theme::muted())
                        },
                    ));
                }
                lines.push(Line::from(spans));
            }
        }
        AuthPrompt::Text { placeholder, .. } => {
            let shown = if p.input.is_empty() {
                placeholder.clone().unwrap_or_default()
            } else {
                p.input.clone()
            };
            lines.push(Line::from(""));
            lines.push(Line::from(Span::styled(
                format!("› {shown}"),
                Style::default().fg(theme::accent()),
            )));
        }
        AuthPrompt::Secret { .. } => {
            lines.push(Line::from(""));
            lines.push(Line::from(Span::styled(
                format!("› {}", "*".repeat(p.input.chars().count())),
                Style::default().fg(theme::accent()),
            )));
        }
        AuthPrompt::ManualCode { placeholder, .. } => {
            let shown = if p.input.is_empty() {
                placeholder.clone().unwrap_or_default()
            } else {
                p.input.clone()
            };
            lines.push(Line::from(""));
            lines.push(Line::from(Span::styled(
                format!("› {shown}"),
                Style::default().fg(theme::accent()),
            )));
        }
    }
    f.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), inner);
}
