use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span, Text},
    widgets::{Block, Borders, Clear, Paragraph, Wrap},
};

use super::state::{PendingApproval, Speaker, TranscriptEntry, TuiState};

const SPINNER: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

pub fn draw(frame: &mut Frame, state: &TuiState) {
    let area = frame.area();
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Min(3),
            Constraint::Length(3),
            Constraint::Length(1),
        ])
        .split(area);

    draw_transcript(frame, chunks[0], state);
    draw_input(frame, chunks[1], state);
    draw_status(frame, chunks[2], state);

    if let Some(pending) = &state.pending {
        draw_approval(frame, area, pending);
    }
}

fn draw_transcript(frame: &mut Frame, area: Rect, state: &TuiState) {
    let title = Line::from(vec![
        Span::styled(
            " Hilo ",
            Style::default()
                .fg(Color::Black)
                .bg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            format!(" {} ", state.project),
            Style::default().fg(Color::DarkGray),
        ),
    ]);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(Color::DarkGray))
        .title(title);
    let inner = block.inner(area);
    frame.render_widget(block, area);

    if inner.width == 0 || inner.height == 0 {
        return;
    }

    let lines = transcript_lines(state);
    let paragraph = Paragraph::new(Text::from(lines)).wrap(Wrap { trim: false });
    let total = paragraph.line_count(inner.width);
    let max_scroll = total.saturating_sub(inner.height as usize);
    let scroll = max_scroll.saturating_sub(state.scroll_from_bottom.min(max_scroll));
    frame.render_widget(
        paragraph.scroll((scroll.min(u16::MAX as usize) as u16, 0)),
        inner,
    );
}

fn transcript_lines(state: &TuiState) -> Vec<Line<'static>> {
    let mut lines = Vec::new();

    for (index, entry) in state.entries.iter().enumerate() {
        if index > 0 {
            lines.push(Line::from(""));
        }
        append_entry(&mut lines, entry, state.tick);
    }

    if !state.reasoning.is_empty() {
        if !lines.is_empty() {
            lines.push(Line::from(""));
        }
        let entry = TranscriptEntry {
            speaker: Speaker::Reasoning,
            text: state.reasoning.clone(),
            tool_running: false,
            tool_error: false,
        };
        append_entry(&mut lines, &entry, state.tick);
        if let Some(last) = lines.last_mut() {
            last.spans
                .push(Span::styled("▍", Style::default().fg(Color::DarkGray)));
        }
    }

    if !state.streaming.is_empty() {
        if !lines.is_empty() {
            lines.push(Line::from(""));
        }
        let entry = TranscriptEntry {
            speaker: Speaker::Assistant,
            text: state.streaming.clone(),
            tool_running: false,
            tool_error: false,
        };
        append_entry(&mut lines, &entry, state.tick);
        if let Some(last) = lines.last_mut() {
            last.spans
                .push(Span::styled("▍", Style::default().fg(Color::Green)));
        }
    }

    if lines.is_empty() {
        lines.push(Line::from(Span::styled(
            "Ask Hilo to explain, change, or test something. Ctrl+C quits.",
            Style::default().fg(Color::DarkGray),
        )));
    }

    lines
}

fn append_entry(lines: &mut Vec<Line<'static>>, entry: &TranscriptEntry, tick: usize) {
    let (prefix, prefix_style) = match entry.speaker {
        Speaker::User => (
            "you › ",
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        ),
        Speaker::Assistant => (
            "hilo › ",
            Style::default()
                .fg(Color::Green)
                .add_modifier(Modifier::BOLD),
        ),
        Speaker::Reasoning => (
            "think: ",
            Style::default()
                .fg(Color::DarkGray)
                .add_modifier(Modifier::ITALIC),
        ),
        Speaker::Tool => ("tool ⚙ ", Style::default().fg(Color::Yellow)),
        Speaker::System => ("· ", Style::default().fg(Color::DarkGray)),
        Speaker::Error => (
            "error ✗ ",
            Style::default().fg(Color::Red).add_modifier(Modifier::BOLD),
        ),
    };

    for (index, text) in entry.text.split('\n').enumerate() {
        let mut spans = Vec::new();
        if index == 0 {
            spans.push(Span::styled(prefix, prefix_style));
        } else {
            spans.push(Span::raw("       "));
        }
        spans.push(Span::styled(text.to_string(), body_style(entry)));
        if index == 0 && entry.tool_running {
            spans.push(Span::styled(
                format!("  {}", SPINNER[tick % SPINNER.len()]),
                Style::default().fg(Color::Yellow),
            ));
        }
        lines.push(Line::from(spans));
    }
}

fn body_style(entry: &TranscriptEntry) -> Style {
    match entry.speaker {
        Speaker::User => Style::default().fg(Color::White),
        Speaker::Assistant => Style::default().fg(Color::Gray),
        Speaker::Reasoning => Style::default()
            .fg(Color::DarkGray)
            .add_modifier(Modifier::ITALIC),
        Speaker::Tool if entry.tool_error => Style::default().fg(Color::Red),
        Speaker::Tool => Style::default().fg(Color::DarkGray),
        Speaker::System => Style::default().fg(Color::DarkGray),
        Speaker::Error => Style::default().fg(Color::Red),
    }
}

fn draw_input(frame: &mut Frame, area: Rect, state: &TuiState) {
    let border = if state.pending.is_some() {
        Color::DarkGray
    } else if state.running {
        Color::Yellow
    } else {
        Color::Cyan
    };
    let block = Block::default()
        .borders(Borders::ALL)
        .title(" Message ")
        .border_style(Style::default().fg(border));
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let prompt = "› ";
    let style = if state.running {
        Style::default().fg(Color::DarkGray)
    } else {
        Style::default().fg(Color::White)
    };
    let text = format!("{prompt}{}", state.input);
    frame.render_widget(Paragraph::new(text).style(style), inner);

    if state.pending.is_none() && inner.width > 0 {
        let cursor_chars = state.input.chars().take(state.cursor).count();
        let x = inner
            .x
            .saturating_add(prompt.chars().count() as u16)
            .saturating_add(cursor_chars as u16)
            .min(inner.x.saturating_add(inner.width.saturating_sub(1)));
        frame.set_cursor_position((x, inner.y));
    }
}

fn draw_status(frame: &mut Frame, area: Rect, state: &TuiState) {
    let (status, style) = if state.pending.is_some() {
        (
            "⏸ approval required".to_string(),
            Style::default().fg(Color::Yellow),
        )
    } else if state.running {
        (
            format!("{} working", SPINNER[state.tick % SPINNER.len()]),
            Style::default().fg(Color::Yellow),
        )
    } else {
        ("● ready".to_string(), Style::default().fg(Color::Green))
    };

    let line = Line::from(vec![
        Span::styled(format!(" {status}"), style),
        Span::raw("  "),
        Span::styled(
            format!("{}/{}", state.endpoint, state.model),
            Style::default().fg(Color::DarkGray),
        ),
        Span::raw("  "),
        Span::styled(state.status.clone(), Style::default().fg(Color::DarkGray)),
        Span::raw("  "),
        Span::styled(
            "Enter send · PgUp/PgDn scroll · Esc clear · Ctrl+C quit",
            Style::default().fg(Color::DarkGray),
        ),
    ]);
    frame.render_widget(Paragraph::new(line), area);
}

fn draw_approval(frame: &mut Frame, area: Rect, pending: &PendingApproval) {
    let popup = centered_rect(72, 46, area);
    frame.render_widget(Clear, popup);

    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(Color::Yellow))
        .title(" Approval required ");
    let lines = vec![
        Line::from(vec![Span::styled(
            format!("{} ({})", pending.info.tool_name, pending.info.risk),
            Style::default()
                .fg(Color::Yellow)
                .add_modifier(Modifier::BOLD),
        )]),
        Line::from(""),
        Line::from(pending.info.summary.clone()),
        Line::from(""),
        Line::from(vec![
            Span::styled(
                "y / Enter",
                Style::default()
                    .fg(Color::Green)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw(" approve        "),
            Span::styled(
                "n / Esc",
                Style::default().fg(Color::Red).add_modifier(Modifier::BOLD),
            ),
            Span::raw(" deny"),
        ]),
    ];
    frame.render_widget(
        Paragraph::new(lines)
            .block(block)
            .wrap(Wrap { trim: false }),
        popup,
    );
}

fn centered_rect(percent_x: u16, percent_y: u16, area: Rect) -> Rect {
    let vertical = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Percentage((100 - percent_y) / 2),
            Constraint::Percentage(percent_y),
            Constraint::Percentage((100 - percent_y) / 2),
        ])
        .split(area);
    Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Percentage((100 - percent_x) / 2),
            Constraint::Percentage(percent_x),
            Constraint::Percentage((100 - percent_x) / 2),
        ])
        .split(vertical[1])[1]
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use ratatui::{Terminal, backend::TestBackend};

    use super::super::channel::ApprovalInfo;
    use super::*;
    use crate::session::{Session, SessionMeta};

    fn state() -> TuiState {
        TuiState::from_session(&Session::new(SessionMeta::new(
            PathBuf::from("/repo"),
            "mock",
            "model",
        )))
    }

    fn buffer_text(terminal: &Terminal<TestBackend>) -> String {
        terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect()
    }

    #[test]
    fn renders_transcript_streaming_and_input() {
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        let mut state = state();
        state.push_user("hello hilo");
        state.push_stream("streaming reply");

        terminal.draw(|frame| draw(frame, &state)).unwrap();
        let text = buffer_text(&terminal);

        assert!(text.contains("Hilo"));
        assert!(text.contains("hello hilo"));
        assert!(text.contains("streaming reply"));
        assert!(text.contains("Message"));
    }

    #[test]
    fn renders_reasoning_separately_from_the_answer() {
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        let mut state = state();
        state.push_user("fix it");
        state.push_reasoning("check the relevant files");
        state.push_stream("here is the fix");

        terminal.draw(|frame| draw(frame, &state)).unwrap();
        let text = buffer_text(&terminal);

        assert!(text.contains("think:"));
        assert!(text.contains("check the relevant files"));
        assert!(text.contains("here is the fix"));
    }

    #[test]
    fn renders_approval_modal() {
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        let mut state = state();
        let (respond, _response) = tokio::sync::oneshot::channel();
        state.pending = Some(PendingApproval {
            info: ApprovalInfo {
                tool_name: "bash".to_string(),
                risk: "Shell".to_string(),
                summary: "run shell command: rm -rf build".to_string(),
            },
            respond,
        });

        terminal.draw(|frame| draw(frame, &state)).unwrap();
        let text = buffer_text(&terminal);

        assert!(text.contains("Approval required"));
        assert!(text.contains("bash"));
    }
}
