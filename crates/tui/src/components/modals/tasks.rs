use super::super::super::state::{TuiState, format_duration};
use crate::theme;
use hilo_core::subagent::{SubagentTaskStatus, SubagentTaskSummary};
use ratatui::{
    Frame,
    layout::Rect,
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, Paragraph, Wrap},
};

fn status_style(status: SubagentTaskStatus) -> Style {
    match status {
        SubagentTaskStatus::Running => Style::default().fg(theme::accent()),
        SubagentTaskStatus::Completed => Style::default().fg(theme::assistant()),
        SubagentTaskStatus::Failed => Style::default().fg(theme::error()),
        SubagentTaskStatus::Cancelled => Style::default().fg(theme::warning()),
    }
}

fn status_icon(status: SubagentTaskStatus) -> &'static str {
    match status {
        SubagentTaskStatus::Running => "●",
        SubagentTaskStatus::Completed => "✓",
        SubagentTaskStatus::Failed => "✗",
        SubagentTaskStatus::Cancelled => "■",
    }
}

fn target_label(task: &SubagentTaskSummary) -> String {
    match (&task.endpoint, &task.model) {
        (Some(endpoint), Some(model)) => format!("{endpoint}/{model}"),
        (Some(endpoint), None) => endpoint.clone(),
        (None, Some(model)) => format!("default/{model}"),
        (None, None) => "default".into(),
    }
}

fn truncate(text: &str, width: usize) -> String {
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

pub(crate) fn tasks(f: &mut Frame, area: Rect, state: &TuiState) {
    let width = area.width.saturating_sub(4).clamp(1, 108);
    let height = area.height.saturating_sub(4).clamp(1, 32);
    let popup = Rect {
        x: area.x + area.width.saturating_sub(width) / 2,
        y: area.y + area.height.saturating_sub(height) / 2,
        width,
        height,
    };
    f.render_widget(Clear, popup);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(theme::accent()))
        .title(" Subagent tasks · ↑/↓ select · Enter/x cancel · c clear finished · Esc close ");
    let inner = block.inner(popup);
    f.render_widget(block, popup);

    let mut lines: Vec<Line<'static>> = Vec::new();
    if state.tasks.is_empty() {
        lines.push(Line::from(Span::styled(
            "No background subagent tasks yet.",
            Style::default().fg(theme::muted()),
        )));
        lines.push(Line::from(Span::styled(
            "Start one with /subagent --bg <prompt>.",
            Style::default().fg(theme::muted()),
        )));
        f.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), inner);
        return;
    }

    let header_style = Style::default()
        .fg(theme::accent())
        .add_modifier(Modifier::BOLD);
    for (index, task) in state.tasks.iter().enumerate() {
        let selected = index == state.tasks_selected;
        let row_style = if selected {
            Style::default()
                .fg(theme::on_accent())
                .bg(theme::accent())
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme::body())
        };
        let detail_style = if selected {
            row_style
        } else {
            Style::default().fg(theme::muted())
        };
        let prompt = task.prompt.lines().next().unwrap_or_default();
        let prompt = truncate(prompt.trim(), 48);
        let style = if selected {
            row_style
        } else {
            status_style(task.status)
        };
        lines.push(Line::from(vec![
            Span::styled(if selected { " › " } else { "   " }, row_style),
            Span::styled(format!("{} ", status_icon(task.status)), style),
            Span::styled(format!("{:<9}", task.id), row_style),
            Span::styled(
                format!("{:<10} ", task.status.label()),
                if selected { row_style } else { style },
            ),
            Span::styled(
                format!("{:<7} ", format_duration(task.elapsed)),
                detail_style,
            ),
            Span::styled(format!("{:<18} ", target_label(task)), detail_style),
            Span::styled(prompt, row_style),
        ]));
    }

    if let Some(task) = state.tasks.get(state.tasks_selected) {
        lines.push(Line::from(""));
        lines.push(Line::from(Span::styled(
            format!(
                "{} · {} · {} · {}",
                task.id,
                task.status.label(),
                target_label(task),
                format_duration(task.elapsed)
            ),
            header_style,
        )));
        lines.push(Line::from(Span::styled(
            task.prompt.clone(),
            Style::default().fg(theme::body()),
        )));
        let body = match (&task.error, &task.output) {
            (Some(error), _) => Some(format!("error: {error}")),
            (None, Some(output)) => Some(output.trim().to_string()),
            (None, None) if task.status.is_running() => Some("still running…".into()),
            (None, None) => None,
        };
        if let Some(body) = body {
            lines.push(Line::from(""));
            for line in body.lines().take(14) {
                lines.push(Line::from(Span::styled(
                    format!("  {line}"),
                    Style::default().fg(theme::muted()),
                )));
            }
        }
    }

    f.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), inner);
}
