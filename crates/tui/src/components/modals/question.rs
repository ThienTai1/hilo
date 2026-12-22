#![allow(unused_imports)]

use super::super::super::state::PendingQuestion;
use crate::theme;
use ratatui::{
    Frame,
    layout::{Alignment, Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, Paragraph, Wrap},
};

pub(crate) fn question(f: &mut Frame, area: Rect, p: &PendingQuestion) {
    let width = area.width.min(88);
    let question = p.current();
    let mut lines: Vec<Line<'static>> = Vec::new();
    lines.push(Line::from(Span::styled(
        question.question.clone(),
        Style::default()
            .fg(theme::body())
            .add_modifier(Modifier::BOLD),
    )));
    if question.multi_select {
        lines.push(Line::from(Span::styled(
            "Select one or more options.",
            Style::default().fg(theme::muted()),
        )));
    }
    lines.push(Line::from(""));

    for (index, option) in question.options.iter().enumerate() {
        let selected = index == p.selected;
        let checked = p.checked[p.index].get(index).copied().unwrap_or(false);
        let mark = if question.multi_select {
            if checked { "[x]" } else { "[ ]" }
        } else if checked {
            "(•)"
        } else {
            "( )"
        };
        let pointer = if selected { "›" } else { " " };
        let row_style = if selected {
            Style::default()
                .fg(theme::on_accent())
                .bg(theme::accent())
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme::body())
        };
        lines.push(Line::from(Span::styled(
            format!("{pointer} {mark} {}", option.label),
            row_style,
        )));
        if let Some(description) = &option.description {
            lines.push(Line::from(Span::styled(
                format!("      {description}"),
                Style::default().fg(theme::muted()),
            )));
        }
    }

    if question.allow_custom {
        let selected = p.is_custom_row();
        let pointer = if selected { "›" } else { " " };
        if p.editing {
            let cursor = p.cursor.min(p.input.chars().count());
            let split = p
                .input
                .char_indices()
                .nth(cursor)
                .map(|(index, _)| index)
                .unwrap_or(p.input.len());
            let style = Style::default()
                .fg(theme::accent())
                .add_modifier(Modifier::BOLD);
            lines.push(Line::from(vec![
                Span::styled(format!("{pointer} Custom answer: "), style),
                Span::styled(
                    p.input[..split].to_string(),
                    Style::default().fg(theme::strong()),
                ),
                Span::styled("▌", Style::default().fg(theme::accent())),
                Span::styled(
                    p.input[split..].to_string(),
                    Style::default().fg(theme::strong()),
                ),
            ]));
        } else {
            let saved = p.custom[p.index].as_deref();
            let mark = if question.multi_select {
                if saved.is_some() { "[x]" } else { "[ ]" }
            } else if saved.is_some() {
                "(•)"
            } else {
                "( )"
            };
            let label = match saved {
                Some(text) => format!("Custom: {text}"),
                None => "Other — type a custom answer or follow-up".to_string(),
            };
            let row_style = if selected {
                Style::default()
                    .fg(theme::on_accent())
                    .bg(theme::accent())
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(theme::body())
            };
            lines.push(Line::from(Span::styled(
                format!("{pointer} {mark} {label}"),
                row_style,
            )));
        }
    }

    if let Some(notice) = &p.notice {
        lines.push(Line::from(Span::styled(
            notice.clone(),
            Style::default().fg(theme::error()),
        )));
    }

    let footer = if p.editing {
        "enter save · esc back"
    } else if question.multi_select {
        "space/enter toggle · →/tab next · esc dismiss"
    } else {
        "↑/↓ move · enter choose · esc dismiss"
    };

    let max_h = area.height.saturating_sub(2).max(6);
    let desired = (lines.len() as u16).saturating_add(4).max(8);
    let height = max_h.min(desired);
    let popup = Rect {
        x: area.x + (area.width.saturating_sub(width)) / 2,
        y: area.y + (area.height.saturating_sub(height)) / 2,
        width,
        height,
    };
    f.render_widget(Clear, popup);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(theme::accent()))
        .title(format!(
            " Hilo needs your input · question {}/{} · {} ",
            p.index + 1,
            p.request.questions.len(),
            question.header
        ));
    let inner = block.inner(popup);
    f.render_widget(block, popup);
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Min(1), Constraint::Length(1)])
        .split(inner);
    f.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), chunks[0]);
    f.render_widget(
        Paragraph::new(footer)
            .alignment(Alignment::Center)
            .style(Style::default().fg(theme::muted())),
        chunks[1],
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use hilo_core::interaction::{QuestionOption, QuestionRequest, UserQuestion};
    use ratatui::{Terminal, backend::TestBackend};

    #[test]
    fn question_modal_shows_choices_and_custom_prompt() {
        let request = QuestionRequest::new(vec![UserQuestion {
            header: "Database".into(),
            question: "Which database should I use?".into(),
            options: vec![
                QuestionOption {
                    label: "SQLite".into(),
                    description: Some("Local and simple".into()),
                },
                QuestionOption {
                    label: "PostgreSQL".into(),
                    description: None,
                },
            ],
            multi_select: false,
            allow_custom: true,
        }]);
        let (respond, _rx) = tokio::sync::oneshot::channel();
        let pending = PendingQuestion::new(request, respond);
        let backend = TestBackend::new(80, 24);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| question(frame, frame.area(), &pending))
            .unwrap();
        let buffer = terminal.backend().buffer();
        let mut text = String::new();
        for y in 0..24 {
            for x in 0..80 {
                text.push_str(buffer.cell((x, y)).unwrap().symbol());
            }
            text.push('\n');
        }
        assert!(text.contains("Which database should I use?"), "{text}");
        assert!(text.contains("SQLite"), "{text}");
        assert!(text.contains("Local and simple"), "{text}");
        assert!(text.contains("PostgreSQL"), "{text}");
        assert!(text.contains("Other"), "{text}");
        assert!(text.contains("esc dismiss"), "{text}");
    }
}
