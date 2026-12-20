use super::super::state::TuiState;
use crate::theme;
use hilo_core::auth::AuthPrompt;
use ratatui::{
    Frame,
    layout::{Alignment, Constraint, Layout, Rect},
    style::Style,
    text::{Line, Span},
    widgets::Paragraph,
};
const SPINNER: [&str; 4] = ["·", "⠋", "⠙", "⠸"];
pub(crate) fn footer(f: &mut Frame, a: Rect, s: &TuiState) {
    let hint = footer_hint(s);
    let (marker, marker_style) = footer_marker(s);
    let mut status = if let Some(question) = &s.question {
        format!(
            "question {}/{}",
            question.index + 1,
            question.request.questions.len()
        )
    } else if s.pending.is_some() {
        "approval needed".to_string()
    } else if s.auth_prompt.is_some() {
        "login".to_string()
    } else if s.help_open {
        "help".to_string()
    } else {
        s.status.clone()
    };
    if s.running
        && let Some(started) = s.turn_started
    {
        status.push_str(" · ");
        status.push_str(&super::super::state::format_duration(started.elapsed()));
    }
    let hint_width = (hint.chars().count() as u16).min(a.width);
    let columns = Layout::horizontal([Constraint::Min(0), Constraint::Length(hint_width)]).split(a);
    f.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(format!(" {marker} "), marker_style),
            Span::styled(status.clone(), footer_status_style(&status)),
        ])),
        columns[0],
    );
    f.render_widget(
        Paragraph::new(Line::from(Span::styled(
            format!("{hint} "),
            Style::default().fg(theme::muted()),
        )))
        .alignment(Alignment::Right),
        columns[1],
    )
}

fn footer_hint(s: &TuiState) -> &'static str {
    if let Some(question) = &s.question {
        if question.editing {
            "type answer · enter save · esc back"
        } else if question.current().multi_select {
            "↑/↓ move · space toggle · → next · esc dismiss"
        } else {
            "↑/↓ move · enter choose · esc dismiss"
        }
    } else if s.pending.is_some() {
        "y allow · a always · n reject"
    } else if let Some(prompt) = &s.auth_prompt {
        if matches!(prompt.prompt, AuthPrompt::Select { .. }) {
            "↑/↓ select · enter confirm · esc cancel"
        } else {
            "enter submit · esc cancel"
        }
    } else if s.help_open {
        "↑/↓ scroll · enter/esc close"
    } else if s.settings.open {
        "↑/↓ move · enter edit · ←/→ theme · s save · esc cancel"
    } else if s.session_picker_open {
        "↑/↓ select · enter restore · d delete · esc close"
    } else if s.model_picker_open {
        "↑/↓ select · enter choose · esc close"
    } else if s.fork_picker_open {
        "↑/↓ select message · enter fork · esc close"
    } else if s.auth_busy {
        "waiting for sign-in"
    } else if s.running {
        "esc interrupt · pgup/pgdn scroll"
    } else {
        "enter send · / commands · ctrl-b sidebar · ctrl-c quit"
    }
}

fn footer_marker(s: &TuiState) -> (&'static str, Style) {
    if s.question.is_some() {
        ("?", Style::default().fg(theme::accent()))
    } else if s.pending.is_some() {
        ("!", Style::default().fg(theme::warning()))
    } else if s.auth_prompt.is_some() || s.help_open {
        ("?", Style::default().fg(theme::accent()))
    } else if s.running || s.auth_busy {
        (
            SPINNER[s.tick % SPINNER.len()],
            Style::default().fg(theme::warning()),
        )
    } else if s.status.contains("failed") || s.status.contains("error") {
        ("●", Style::default().fg(theme::error()))
    } else {
        ("●", Style::default().fg(theme::assistant()))
    }
}

fn footer_status_style(status: &str) -> Style {
    if status.contains("failed") || status.contains("error") {
        Style::default().fg(theme::error())
    } else {
        Style::default().fg(theme::body())
    }
}
