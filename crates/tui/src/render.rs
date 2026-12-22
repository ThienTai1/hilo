use super::super::{components, state::TuiState};
use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout},
    style::Style,
    text::Span,
    widgets::{Block, BorderType, Borders, Padding},
};

pub fn draw(f: &mut Frame, s: &mut TuiState) -> components::transcript::TranscriptLayout {
    crate::theme::apply(s.settings.values.theme);
    let area = f.area();
    let input = components::composer::composer_height(s, area.width);
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(2),
            Constraint::Min(4),
            Constraint::Length(input),
            Constraint::Length(1),
        ])
        .split(area);
    components::header::header(f, chunks[0], s);
    let transcript_block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(if s.transcript_focus {
            crate::theme::accent()
        } else {
            crate::theme::muted()
        }))
        .padding(Padding::horizontal(1))
        .title(Span::styled(
            if s.transcript_focus {
                " Transcript · focused ".to_string()
            } else if s.search_active() {
                format!(" Transcript · /{} ", s.search_query.trim())
            } else {
                " Transcript ".to_string()
            },
            Style::default().fg(if s.transcript_focus {
                crate::theme::accent()
            } else {
                crate::theme::muted()
            }),
        ));
    let transcript_layout =
        if s.sidebar_open && area.width >= components::sidebar::MIN_TERMINAL_WIDTH {
            let body = Layout::default()
                .direction(Direction::Horizontal)
                .constraints([
                    Constraint::Min(40),
                    Constraint::Length(components::sidebar::SIDEBAR_WIDTH),
                ])
                .split(chunks[1]);
            let inner = transcript_block.inner(body[0]);
            f.render_widget(transcript_block, body[0]);
            let layout = components::transcript::transcript(f, inner, s);
            components::sidebar::sidebar(f, body[1], s);
            layout
        } else {
            let inner = transcript_block.inner(chunks[1]);
            f.render_widget(transcript_block, chunks[1]);
            components::transcript::transcript(f, inner, s)
        };
    components::composer::composer(f, chunks[2], s);
    components::status_bar::footer(f, chunks[3], s);
    if s.git_modal.is_some() {
        components::modals::git(f, area, s);
    } else if s.diff_entry.is_some() {
        components::modals::diff(f, area, s);
    } else if let Some(q) = &s.question {
        components::modals::question(f, area, q);
    } else if let Some(p) = &s.pending {
        components::modals::approval(f, area, p);
    } else if let Some(p) = &s.auth_prompt {
        components::modals::auth_prompt(f, area, p);
    } else if s.rename.is_some() {
        components::modals::rename(f, area, s);
    } else if s.help_open {
        components::modals::help(f, area, s);
    } else if s.mcp_open {
        components::modals::mcp(f, area, s);
    } else if s.session_picker_open {
        components::modals::session_picker(f, area, s);
    } else if s.model_picker_open {
        components::modals::model_picker(f, area, s);
    } else if s.fork_picker_open {
        components::modals::fork_picker(f, area, s);
    } else if s.permissions_modal.is_some() {
        components::modals::permissions(f, area, s);
    } else if s.status_open {
        components::modals::status(f, area, s);
    } else if s.settings.open {
        components::modals::settings(f, area, s);
    } else if s.search_open {
        components::modals::search(f, chunks[2], s);
    } else if s.palette_visible() {
        components::modals::palette(f, chunks[2], s);
    }
    transcript_layout
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::components::header::{context_usage, fit_path};
    use hilo_core::session::{Session, SessionMeta};
    use ratatui::style::{Color, Style};
    use std::path::PathBuf;
    fn state() -> TuiState {
        TuiState::from_session(&Session::new(SessionMeta::new(
            PathBuf::from("/repo"),
            "local",
            "qwen",
        )))
    }
    #[test]
    fn context_usage_scales_tokens_and_percentage() {
        let mut state = state();
        state.context_window = Some(128_000);
        state.context_tokens = Some(8_200);
        let (label, style) = context_usage(&state);
        assert_eq!(label, "(6.4%)8.2k/128k");
        assert_eq!(style, Style::default().fg(Color::Green));

        state.context_tokens = Some(96_000);
        let (label, style) = context_usage(&state);
        assert_eq!(label, "(75.0%)96k/128k");
        assert_eq!(style, Style::default().fg(Color::Yellow));

        state.context_tokens = Some(120_000);
        let (label, style) = context_usage(&state);
        assert_eq!(label, "(93.8%)120k/128k");
        assert_eq!(style, Style::default().fg(Color::Red));
    }

    #[test]
    fn context_usage_without_window_or_request_still_reads_well() {
        let mut state = state();
        assert_eq!(context_usage(&state).0, "ctx —");
        state.context_window = Some(100_000);
        assert_eq!(context_usage(&state).0, "(0.0%)0/100k");
        state.context_window = None;
        state.context_tokens = Some(4_200);
        assert_eq!(context_usage(&state).0, "4.2k tok");
    }

    #[test]
    fn composer_and_footer_fill_the_bottom_rows() {
        use ratatui::{Terminal, backend::TestBackend};

        let mut state = state();
        state.input = "hello".into();
        let width = 80;
        let height = 24;
        let backend = TestBackend::new(width, height);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| {
                draw(frame, &mut state);
            })
            .unwrap();
        let buffer = terminal.backend().buffer();
        let row = |y: u16| -> String {
            (0..width)
                .map(|x| buffer.cell((x, y)).unwrap().symbol())
                .collect()
        };
        assert!(row(height - 3).contains("hello"));
        let separator = row(height - 2);
        assert!(
            separator.chars().all(|ch| ch == '─'),
            "expected a full-width separator above the footer: {separator:?}"
        );
        assert!(row(height - 1).contains("enter send"));
    }

    #[test]
    fn fit_path_keeps_the_tail_on_a_segment_boundary() {
        assert_eq!(fit_path("/repo", 20), "/repo");
        assert_eq!(fit_path("/repo", 1), "…");
        let fitted = fit_path("/Users/me/Projects/rust_learn/hilo", 20);
        assert!(fitted.starts_with("…/"));
        assert!(fitted.ends_with("/hilo"));
        assert!(fitted.chars().count() <= 20);
    }
    #[test]
    fn permissions_modal_renders_policy_rows_and_session_grants() {
        use hilo_core::tools::Risk;
        use ratatui::{Terminal, backend::TestBackend};

        let mut state = state();
        state.open_permissions_modal(vec![("bash".into(), Risk::Shell)]);
        state.permissions_modal.as_mut().unwrap().selected = 4;
        state.permissions_modal.as_mut().unwrap().status =
            Some("revoked always-allow for bash (shell)".into());
        let backend = TestBackend::new(100, 32);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| {
                draw(frame, &mut state);
            })
            .unwrap();
        let buffer = terminal.backend().buffer();
        let text: String = (0..32)
            .map(|y| {
                (0..100)
                    .map(|x| buffer.cell((x, y)).unwrap().symbol())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n");
        assert!(text.contains("Permissions"));
        assert!(text.contains("allow repository reads"));
        assert!(text.contains("[x]"));
        assert!(text.contains("Session grants"));
        assert!(text.contains("bash"));
        assert!(text.contains("shell"));
        assert!(text.contains("revoked always-allow for bash"));
    }
}
