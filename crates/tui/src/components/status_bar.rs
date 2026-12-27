use super::super::state::{TuiState, format_duration, token_summary};
use crate::theme;
use hilo_core::auth::AuthPrompt;
use ratatui::{
    Frame,
    layout::{Alignment, Constraint, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::Paragraph,
};
const SPINNER: [&str; 4] = ["·", "⠋", "⠙", "⠸"];
pub(crate) fn footer(f: &mut Frame, a: Rect, s: &TuiState) {
    if a.width == 0 || a.height == 0 {
        return;
    }
    let full_hint = a.width >= 80;
    let hint = if full_hint {
        footer_hint(s)
    } else {
        footer_hint_compact(s)
    };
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
    } else if s.permissions_modal.is_some() {
        "permissions".to_string()
    } else if s.tasks_open {
        "tasks".to_string()
    } else if s.status_open {
        "status".to_string()
    } else {
        s.status.clone()
    };
    if s.running
        && let Some(started) = s.turn_started
    {
        status.push_str(" · ");
        status.push_str(&format_duration(started.elapsed()));
        if let Some(tokens) = token_summary(&s.turn_usage) {
            status.push_str(" · ");
            status.push_str(&tokens);
        }
    }
    if let Some(label) = queue_label(s) {
        status.push_str(" · ");
        status.push_str(&label);
    }
    // On narrow terminals leave room for the status text and use a shorter
    // hint instead of letting the full key reference swallow the footer.
    let max_hint = if full_hint {
        a.width
    } else {
        a.width.saturating_sub(12).max(8)
    };
    let hint_width = (hint.chars().count() as u16).min(a.width).min(max_hint);
    // The git badge is useful context but the first thing to drop when the
    // terminal is narrower than a full desktop layout.
    let git = (a.width >= 100).then(|| git_indicator(s)).flatten();
    let git_width = git
        .as_ref()
        .map(|label| {
            (label.chars().count() as u16 + 1).min(a.width.saturating_sub(hint_width) / 2 + 4)
        })
        .unwrap_or(0);
    let columns = Layout::horizontal([
        Constraint::Min(0),
        Constraint::Length(git_width),
        Constraint::Length(hint_width),
    ])
    .split(a);
    f.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(format!(" {marker} "), marker_style),
            Span::styled(status.clone(), footer_status_style(&status)),
        ])),
        columns[0],
    );
    if let Some(label) = git {
        f.render_widget(
            Paragraph::new(Line::from(Span::styled(
                format!("{label} "),
                Style::default().fg(theme::warning()),
            )))
            .alignment(Alignment::Right),
            columns[1],
        );
    }
    let hint_style = if s.cancel_armed && s.running {
        Style::default()
            .fg(theme::warning())
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(theme::muted())
    };
    f.render_widget(
        Paragraph::new(Line::from(Span::styled(format!("{hint} "), hint_style)))
            .alignment(Alignment::Right),
        columns[2],
    )
}

/// Short single-line key hints used below 80 columns so the status message
/// stays visible.
fn footer_hint_compact(s: &TuiState) -> &'static str {
    if s.cancel_armed && s.cancel_tool_armed {
        "Esc again: cancel tool"
    } else if s.cancel_armed && s.running {
        "Esc again: stop turn"
    } else if let Some(question) = &s.question {
        if question.editing {
            "type · enter save · esc back"
        } else if question.current().multi_select {
            "↑↓ · space/enter · esc"
        } else {
            "↑↓ · enter choose · esc"
        }
    } else if s.pending.is_some() {
        "y allow · a always · n reject"
    } else if let Some(prompt) = &s.auth_prompt {
        if matches!(prompt.prompt, AuthPrompt::Select { .. }) {
            "↑↓ · enter · esc"
        } else {
            "enter submit · esc"
        }
    } else if s.help_open {
        "↑↓ scroll · enter/esc"
    } else if s.permissions_modal.is_some() {
        "↑↓ · enter · x · c · esc"
    } else if s.tasks_open {
        "↑↓ · enter cancel · c clear · esc"
    } else if s.status_open {
        "↑↓ scroll · enter/esc"
    } else if s.transcript_focus {
        "↑↓ · enter · d · r · esc"
    } else if s.search_active() && s.input.is_empty() && !s.running {
        "n/N match · esc clear"
    } else if s.history_index.is_some() && !s.running {
        "↑↓ history · enter send"
    } else if s.settings.open {
        "↑↓ · enter · s save · esc"
    } else if s.session_picker_open && s.session_picker_filtering {
        "type · enter/esc · ^U clear"
    } else if s.session_picker_open {
        "↑↓ · / filter · r · d · enter"
    } else if s.model_picker_open {
        "↑↓ · enter choose · esc"
    } else if s.fork_picker_open {
        "↑↓ · enter fork · esc"
    } else if s.auth_busy {
        "waiting for sign-in"
    } else if s.update_busy {
        "updating Hilo"
    } else if s.running {
        "enter steer · alt+enter queue · esc cancel"
    } else if !s.prompt_history.is_empty() {
        "enter send · ↑↓ history"
    } else {
        "enter send · / help · ^C quit"
    }
}

fn queue_label(s: &TuiState) -> Option<String> {
    let mut parts = Vec::new();
    if !s.pending_steering.is_empty() {
        parts.push(format!("{} steering", s.pending_steering.len()));
    }
    if !s.prompt_queue.is_empty() {
        parts.push(format!("{} queued", s.prompt_queue.len()));
    }
    (!parts.is_empty()).then(|| parts.join(" · "))
}

/// Present repository dirtiness and the count of agent-edited files in the
/// footer. Purely visual: never sent to the model.
pub(crate) fn git_indicator(s: &TuiState) -> Option<String> {
    let status = s.git_status.as_ref()?;
    if !status.dirty {
        return None;
    }
    let mut label = format!("git dirty · {} file(s)", status.files.len());
    if !s.agent_files.is_empty() {
        label.push_str(&format!(" · agent {}", s.agent_files.len()));
    }
    label.push_str(" · /git");
    Some(label)
}

fn footer_hint(s: &TuiState) -> &'static str {
    if s.cancel_armed && s.cancel_tool_armed {
        "press Esc again to cancel tool"
    } else if s.cancel_armed && s.running {
        "press Esc again to stop turn"
    } else if let Some(question) = &s.question {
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
    } else if s.permissions_modal.is_some() {
        "↑/↓ move · enter toggle/revoke · x revoke · c clear · esc close"
    } else if s.tasks_open {
        "↑/↓ select task · enter/x cancel running · c clear finished · esc close"
    } else if s.status_open {
        "↑/↓ scroll · enter/esc close"
    } else if s.transcript_focus {
        "↑/↓ card · enter expand · d diff · r retry · esc close"
    } else if s.search_active() && s.input.is_empty() && !s.running {
        "n/N match · esc clear search · / commands"
    } else if s.history_index.is_some() && !s.running {
        "↑/↓ history · esc clear · enter send"
    } else if s.settings.open {
        "↑/↓ move · enter edit · ←/→ theme · s save · esc cancel"
    } else if s.session_picker_open && s.session_picker_filtering {
        "type filter · enter/esc done · ctrl-u clear"
    } else if s.session_picker_open {
        "↑/↓ select · / filter · r rename · d delete · enter open"
    } else if s.model_picker_open {
        "↑/↓ select · enter choose · esc close"
    } else if s.fork_picker_open {
        "↑/↓ select message · enter fork · esc close"
    } else if s.auth_busy {
        "waiting for sign-in"
    } else if s.update_busy {
        "updating Hilo from source"
    } else if s.running {
        "enter steer · alt+enter queue · esc cancel · pgup/pgdn scroll"
    } else if !s.prompt_history.is_empty() {
        "enter send · ↑/↓ history · / commands · ctrl-c quit"
    } else {
        "enter send · / commands · ctrl-b sidebar · ctrl-c quit"
    }
}

fn footer_marker(s: &TuiState) -> (&'static str, Style) {
    if s.question.is_some() {
        ("?", Style::default().fg(theme::accent()))
    } else if s.pending.is_some() {
        ("!", Style::default().fg(theme::warning()))
    } else if s.auth_prompt.is_some()
        || s.help_open
        || s.permissions_modal.is_some()
        || s.tasks_open
        || s.status_open
    {
        ("?", Style::default().fg(theme::accent()))
    } else if s.running || s.auth_busy || s.update_busy {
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

#[cfg(test)]
mod tests {
    use super::*;
    use hilo_core::project::git::{GitFileChange, GitStatus};
    use hilo_core::session::{Session, SessionMeta};
    use std::path::PathBuf;

    fn state() -> TuiState {
        TuiState::from_session(&Session::new(SessionMeta::new(
            PathBuf::from("/repo"),
            "local",
            "qwen",
        )))
    }

    #[test]
    fn git_indicator_shows_dirty_state_and_agent_file_count() {
        let mut s = state();
        assert!(git_indicator(&s).is_none());

        s.git_status = Some(GitStatus {
            dirty: true,
            files: vec![
                GitFileChange {
                    status: " M".into(),
                    path: "src/lib.rs".into(),
                    original_path: None,
                },
                GitFileChange {
                    status: "??".into(),
                    path: "new.txt".into(),
                    original_path: None,
                },
            ],
        });
        let label = git_indicator(&s).unwrap();
        assert!(label.contains("git dirty"));
        assert!(label.contains("2 file(s)"));
        assert!(label.contains("/git"));

        s.agent_files = vec!["src/lib.rs".into()];
        let label = git_indicator(&s).unwrap();
        assert!(label.contains("agent 1"));

        s.git_status = Some(GitStatus::default());
        assert!(git_indicator(&s).is_none());
    }

    #[test]
    fn footer_prompts_for_a_second_escape_while_a_tool_is_running() {
        let mut s = state();
        s.running = true;
        s.start_tool("call_1", "bash", r#"{"command":"sleep 10"}"#);
        s.cancel_armed = true;
        s.cancel_tool_armed = true;
        assert_eq!(footer_hint(&s), "press Esc again to cancel tool");
        s.finish_tool("call_1", "bash", false, "done", None);
        assert_ne!(footer_hint(&s), "press Esc again to cancel tool");
    }

    #[test]
    fn footer_prompts_to_stop_a_streaming_turn() {
        let mut s = state();
        s.running = true;
        s.cancel_armed = true;
        assert_eq!(footer_hint(&s), "press Esc again to stop turn");
        s.running = false;
        assert_ne!(footer_hint(&s), "press Esc again to stop turn");
    }

    #[test]
    fn footer_shows_search_navigation_when_matches_are_active() {
        let mut s = state();
        s.entries.push(crate::tui::state::TranscriptEntry::new(
            crate::tui::state::Speaker::User,
            "find me",
        ));
        s.input = "/find me".into();
        s.handle_key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Enter,
            crossterm::event::KeyModifiers::NONE,
        ));
        assert_eq!(footer_hint(&s), "n/N match · esc clear search · / commands");
        s.running = true;
        assert_ne!(footer_hint(&s), "n/N match · esc clear search · / commands");
    }

    #[test]
    fn queue_label_counts_pending_prompts() {
        let mut s = state();
        assert!(queue_label(&s).is_none());
        s.prompt_queue.push("one".into());
        s.prompt_queue.push("two".into());
        assert_eq!(queue_label(&s).as_deref(), Some("2 queued"));
        s.pending_steering.push("redirect".into());
        assert_eq!(queue_label(&s).as_deref(), Some("1 steering · 2 queued"));
    }
    #[test]
    fn running_footer_shows_elapsed_and_live_token_usage() {
        use hilo_core::provider::TokenUsage;
        use hilo_core::session::{Session, SessionMeta};
        use ratatui::{Terminal, backend::TestBackend};
        use std::path::PathBuf;

        let mut s = TuiState::from_session(&Session::new(SessionMeta::new(
            PathBuf::from("/repo"),
            "local",
            "qwen",
        )));
        s.running = true;
        s.turn_started = Some(std::time::Instant::now());
        s.turn_usage = TokenUsage {
            input_tokens: Some(1_200),
            output_tokens: Some(80),
        };
        s.status = "working…".into();
        let backend = TestBackend::new(100, 1);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| footer(frame, frame.area(), &s))
            .unwrap();
        let buffer = terminal.backend().buffer();
        let row: String = (0..100)
            .map(|x| buffer.cell((x, 0)).unwrap().symbol())
            .collect();
        assert!(row.contains("working…"));
        assert!(row.contains("↑1.2k ↓80"));
        assert!(row.contains("enter steer"));
    }

    #[test]
    fn narrow_footer_uses_compact_hints_and_preserves_status() {
        use ratatui::{Terminal, backend::TestBackend};

        let mut s = state();
        s.status = "ready".into();
        let backend = TestBackend::new(40, 1);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| footer(frame, frame.area(), &s))
            .unwrap();
        let buffer = terminal.backend().buffer();
        let row: String = (0..40)
            .map(|x| buffer.cell((x, 0)).unwrap().symbol())
            .collect();
        assert!(row.contains("ready"), "{row}");
        assert!(row.contains("enter send"), "{row}");
        assert!(!row.contains("ctrl-c quit"), "{row}");
    }

    #[test]
    fn narrow_footer_hides_git_badge_but_wide_footer_shows_it() {
        use hilo_core::project::git::{GitFileChange, GitStatus};
        use ratatui::{Terminal, backend::TestBackend};

        let mut s = state();
        s.status = "ready".into();
        s.git_status = Some(GitStatus {
            dirty: true,
            files: vec![GitFileChange {
                status: " M".into(),
                path: "src/lib.rs".into(),
                original_path: None,
            }],
        });
        let render = |width: u16, state: &TuiState| -> String {
            let backend = TestBackend::new(width, 1);
            let mut terminal = Terminal::new(backend).unwrap();
            terminal
                .draw(|frame| footer(frame, frame.area(), state))
                .unwrap();
            let buffer = terminal.backend().buffer();
            (0..width)
                .map(|x| buffer.cell((x, 0)).unwrap().symbol())
                .collect()
        };
        assert!(!render(80, &s).contains("git dirty"));
        assert!(render(120, &s).contains("git dirty"));
    }

    #[test]
    fn status_modal_has_its_own_footer_hint() {
        let mut s = state();
        s.status_open = true;
        assert_eq!(footer_hint(&s), "↑/↓ scroll · enter/esc close");
    }
}
