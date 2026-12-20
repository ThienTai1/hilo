use crate::theme;
use crate::tui::state::TuiState;
use ratatui::{
    Frame,
    layout::{Alignment, Constraint, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::Paragraph,
};
pub(crate) fn header(f: &mut Frame, a: Rect, s: &TuiState) {
    let (usage, usage_style) = context_usage(s);
    let show_usage = s.settings.values.show_context_usage;
    let context = if show_usage {
        format!("  {} / {}  ·  {usage} ", s.endpoint, s.model)
    } else {
        format!("  {} / {} ", s.endpoint, s.model)
    };
    let context_width = (context.chars().count() as u16)
        .min(a.width.saturating_sub(12))
        .min(a.width);
    let columns =
        Layout::horizontal([Constraint::Min(0), Constraint::Length(context_width)]).split(a);
    let branch = s
        .project_branch
        .as_deref()
        .map(|branch| format!("  ({branch})"))
        .unwrap_or_default();
    let session_label = match s.session_title.as_deref().map(str::trim) {
        Some(title) if !title.is_empty() => {
            let mut label: String = title.chars().take(24).collect();
            if title.chars().count() > 24 {
                label.push('…');
            }
            format!("  ·  {label}")
        }
        _ => format!("  ·  #{}", s.session_id),
    };
    let left_budget = columns[0].width as usize;
    let path_budget = left_budget
        .saturating_sub(8 + branch.chars().count() + session_label.chars().count())
        .max(1);
    let path = fit_path(&compact_home(&s.project), path_budget);
    let line = Line::from(vec![
        Span::styled(
            " HILO ",
            Style::default()
                .fg(Color::Black)
                .bg(theme::accent())
                .add_modifier(Modifier::BOLD),
        ),
        Span::raw("  "),
        Span::styled(
            path,
            Style::default()
                .fg(Color::White)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(branch, Style::default().fg(theme::muted())),
        Span::styled(session_label, Style::default().fg(theme::accent())),
    ]);
    f.render_widget(Paragraph::new(line), columns[0]);
    f.render_widget(
        Paragraph::new(Line::from(if show_usage {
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
        }))
        .alignment(Alignment::Right),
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

fn format_tokens(tokens: u64) -> String {
    if tokens < 1_000 {
        tokens.to_string()
    } else if tokens < 1_000_000 {
        format!("{}k", trim_decimal(tokens as f64 / 1_000.0))
    } else {
        format!("{}m", trim_decimal(tokens as f64 / 1_000_000.0))
    }
}

fn trim_decimal(value: f64) -> String {
    let formatted = format!("{value:.1}");
    formatted
        .strip_suffix(".0")
        .map(str::to_string)
        .unwrap_or(formatted)
}
