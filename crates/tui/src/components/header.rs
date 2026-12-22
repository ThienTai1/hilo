use crate::theme;
use crate::tui::state::{TuiState, format_tokens};
use ratatui::{
    Frame,
    layout::{Alignment, Constraint, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::Paragraph,
};
pub(crate) fn header(f: &mut Frame, a: Rect, s: &TuiState) {
    if a.width == 0 || a.height == 0 {
        return;
    }
    let path = compact_home(&s.project);
    let badge = Span::styled(
        " HILO ",
        Style::default()
            .fg(theme::on_accent())
            .bg(theme::accent())
            .add_modifier(Modifier::BOLD),
    );
    // Narrow terminals keep only the identity badge and the project path;
    // session, context usage, and the endpoint would otherwise crowd each
    // other out.
    if a.width < 60 {
        let budget = a.width.saturating_sub(8).max(1) as usize;
        let line = Line::from(vec![
            badge,
            Span::raw("  "),
            Span::styled(
                fit_path(&path, budget),
                Style::default()
                    .fg(theme::strong())
                    .add_modifier(Modifier::BOLD),
            ),
        ]);
        f.render_widget(Paragraph::new(line), a);
        return;
    }
    let full = a.width >= 90;
    let (usage, usage_style) = context_usage(s);
    let show_usage = full && s.settings.values.show_context_usage;
    let context = if show_usage {
        format!("  {} / {}  ·  {usage} ", s.endpoint, s.model)
    } else {
        format!("  {} / {} ", s.endpoint, s.model)
    };
    let context_width = if full {
        (context.chars().count() as u16)
            .min(a.width.saturating_sub(12))
            .min(a.width)
    } else {
        (context.chars().count() as u16).min(a.width.saturating_sub(20))
    };
    let columns =
        Layout::horizontal([Constraint::Min(0), Constraint::Length(context_width)]).split(a);
    let branch = s
        .project_branch
        .as_deref()
        .map(|branch| format!("  ({branch})"))
        .unwrap_or_default();
    let session_label = if !full {
        String::new()
    } else {
        match s.session_title.as_deref().map(str::trim) {
            Some(title) if !title.is_empty() => {
                let mut label: String = title.chars().take(24).collect();
                if title.chars().count() > 24 {
                    label.push('…');
                }
                format!("  ·  {label}")
            }
            _ => format!("  ·  #{}", s.session_id),
        }
    };
    let left_budget = columns[0].width as usize;
    let path_budget = left_budget
        .saturating_sub(8 + branch.chars().count() + session_label.chars().count())
        .max(1);
    let fitted = fit_path(&path, path_budget);
    let line = Line::from(vec![
        badge,
        Span::raw("  "),
        Span::styled(
            fitted,
            Style::default()
                .fg(theme::strong())
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(branch, Style::default().fg(theme::muted())),
        Span::styled(session_label, Style::default().fg(theme::accent())),
    ]);
    f.render_widget(Paragraph::new(line), columns[0]);
    let spans = if show_usage {
        vec![
            Span::styled(
                format!("{} / {}", s.endpoint, s.model),
                Style::default().fg(theme::accent()),
            ),
            Span::styled("  ·  ", Style::default().fg(theme::muted())),
            Span::styled(usage, usage_style),
            Span::raw(" "),
        ]
    } else {
        vec![
            Span::styled(
                format!("{} / {}", s.endpoint, s.model),
                Style::default().fg(theme::accent()),
            ),
            Span::raw(" "),
        ]
    };
    f.render_widget(
        Paragraph::new(Line::from(spans)).alignment(Alignment::Right),
        columns[1],
    )
}

/// Replace the home-directory prefix with `~` so long absolute paths stay
/// readable in the header.
pub(crate) fn compact_home(path: &str) -> String {
    dirs::home_dir()
        .and_then(|home| {
            path.strip_prefix(home.to_string_lossy().as_ref())
                .map(|rest| format!("~{rest}"))
        })
        .unwrap_or_else(|| path.to_string())
}

/// Keep the tail of a path, which is more useful than the root when space is
/// tight: `…/rust_learn/hilo`.
pub(crate) fn fit_path(path: &str, budget: usize) -> String {
    let len = path.chars().count();
    if len <= budget {
        return path.to_string();
    }
    if budget <= 1 {
        return "…".to_string();
    }
    let mut tail: Vec<char> = path.chars().rev().take(budget - 1).collect();
    tail.reverse();
    let tail: String = tail.into_iter().collect();
    match tail.split_once('/') {
        // Start on a path boundary when one is available, otherwise keep the
        // whole truncated tail.
        Some((_, rest)) if !rest.is_empty() => format!("…/{rest}"),
        _ => format!("…{tail}"),
    }
}

/// Context-window usage for the header: last request input tokens against the
/// configured window hint, colored by how full the window is.
pub(crate) fn context_usage(s: &TuiState) -> (String, Style) {
    let Some(window) = s.context_window.filter(|window| *window > 0) else {
        return match s.context_tokens {
            Some(tokens) => (
                format!("{} tok", format_tokens(tokens)),
                Style::default().fg(theme::body()),
            ),
            None => ("ctx —".into(), Style::default().fg(theme::muted())),
        };
    };
    let tokens = s.context_tokens.unwrap_or(0);
    let percent = (tokens as f64 / window as f64) * 100.0;
    let style = if percent >= 90.0 {
        Style::default().fg(theme::error())
    } else if percent >= 70.0 {
        Style::default().fg(theme::warning())
    } else {
        Style::default().fg(theme::assistant())
    };
    (
        format!(
            "({percent:.1}%){}/{}",
            format_tokens(tokens),
            format_tokens(window as u64)
        ),
        style,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use hilo_core::session::{Session, SessionMeta};
    use ratatui::{Terminal, backend::TestBackend};
    use std::path::PathBuf;

    fn rendered(width: u16) -> String {
        let mut session = Session::new(SessionMeta::new(
            PathBuf::from("/workspace/hilo"),
            "local",
            "qwen",
        ));
        session.meta.title = Some("Refactor the terminal layout".into());
        let mut state = TuiState::from_session(&session);
        state.project_branch = Some("dev".into());
        state.context_window = Some(128_000);
        state.context_tokens = Some(8_200);
        let backend = TestBackend::new(width, 1);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| header(frame, frame.area(), &state))
            .unwrap();
        let buffer = terminal.backend().buffer();
        (0..width)
            .map(|x| buffer.cell((x, 0)).unwrap().symbol())
            .collect()
    }

    #[test]
    fn narrow_header_keeps_only_badge_and_path() {
        let row = rendered(40);
        assert!(row.contains("HILO"), "{row}");
        assert!(row.contains("hilo"), "{row}");
        assert!(!row.contains("qwen"), "{row}");
        assert!(!row.contains("dev"), "{row}");
    }

    #[test]
    fn medium_header_drops_usage_and_session_but_keeps_endpoint() {
        let row = rendered(70);
        assert!(row.contains("HILO"), "{row}");
        assert!(row.contains("qwen"), "{row}");
        assert!(row.contains("dev"), "{row}");
        assert!(!row.contains("%"), "{row}");
        assert!(!row.contains("Refactor"), "{row}");
    }

    #[test]
    fn wide_header_shows_session_and_context_usage() {
        let row = rendered(110);
        assert!(row.contains("HILO"), "{row}");
        assert!(row.contains("dev"), "{row}");
        assert!(row.contains("Refactor"), "{row}");
        assert!(row.contains("(6.4%)"), "{row}");
    }
}
