use super::super::state::{TuiState, format_duration, format_tokens, token_summary};
use crate::theme;
use ratatui::{
    Frame,
    layout::{Alignment, Constraint, Layout, Rect},
    style::Style,
    text::{Line, Span},
    widgets::Paragraph,
};
const SPINNER: [&str; 4] = ["·", "⠋", "⠙", "⠸"];
pub(crate) const FOOTER_HEIGHT: u16 = 2;

/// Two-line Pi-style footer: project path, branch, and model on the first
/// row; status and compact session metrics on the second.
pub(crate) fn footer(f: &mut Frame, a: Rect, s: &TuiState) {
    if a.width == 0 || a.height == 0 {
        return;
    }
    render_info(f, Rect { height: 1, ..a }, s);
    if a.height >= 2 {
        render_status(
            f,
            Rect {
                y: a.y + 1,
                height: 1,
                ..a
            },
            s,
        );
    }
}

fn render_info(f: &mut Frame, a: Rect, s: &TuiState) {
    let path = compact_home(&s.project);
    let branch = s
        .project_branch
        .as_deref()
        .map(|branch| format!(" ({branch})"))
        .unwrap_or_default();
    let session = session_label(s);
    let model = format!("{} / {}", s.endpoint, s.model);
    let show_usage = s.settings.values.show_context_usage && a.width >= 80;
    let (usage, usage_style) = context_usage(s);
    let usage_len = if show_usage {
        usage.chars().count() + 2
    } else {
        0
    };
    let raw_right = model.chars().count() + usage_len;
    let right_width = raw_right
        .min(a.width.saturating_sub(8) as usize)
        .min(a.width as usize);
    let columns =
        Layout::horizontal([Constraint::Min(0), Constraint::Length(right_width as u16)]).split(a);
    let left_width = columns[0].width as usize;
    let branch = if branch.chars().count() + 4 <= left_width {
        branch
    } else {
        String::new()
    };
    // Session name (title or id prefix) follows the branch, prefixed by `•`.
    let session = if !session.is_empty()
        && branch.chars().count() + session.chars().count() + 6 <= left_width
    {
        format!(" • {session}")
    } else {
        String::new()
    };
    let path_budget = left_width
        .saturating_sub(branch.chars().count() + session.chars().count())
        .max(1);
    let fitted = fit_path(&path, path_budget);
    f.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(format!(" {fitted}"), Style::default().fg(theme::body())),
            Span::styled(branch, Style::default().fg(theme::muted())),
            Span::styled(session, Style::default().fg(theme::muted())),
        ])),
        columns[0],
    );
    if right_width == 0 {
        return;
    }
    let spans = if model.chars().count() + usage_len <= right_width {
        let mut spans = vec![Span::styled(model, Style::default().fg(theme::accent()))];
        if show_usage {
            spans.push(Span::styled("  ", Style::default().fg(theme::muted())));
            spans.push(Span::styled(usage, usage_style));
        }
        spans
    } else {
        vec![Span::styled(
            truncate_chars(&model, right_width),
            Style::default().fg(theme::accent()),
        )]
    };
    f.render_widget(
        Paragraph::new(Line::from(spans)).alignment(Alignment::Right),
        columns[1],
    );
}

fn render_status(f: &mut Frame, a: Rect, s: &TuiState) {
    let metrics = footer_metrics(s);
    let metrics_width = (metrics.chars().count() as u16 + 2).min(a.width);
    let columns =
        Layout::horizontal([Constraint::Min(0), Constraint::Length(metrics_width)]).split(a);
    let (marker, marker_style) = footer_marker(s);
    let mut status = if s.cancel_armed && s.cancel_tool_armed {
        "press Esc again to cancel tool".to_string()
    } else if s.cancel_armed && s.running {
        "press Esc again to stop turn".to_string()
    } else if let Some(question) = &s.question {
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
    let room = (columns[0].width as usize).saturating_sub(3).max(1);
    let display = truncate_chars(&status, room);
    f.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(format!(" {marker} "), marker_style),
            Span::styled(display, footer_status_style(&status)),
        ])),
        columns[0],
    );
    if !metrics.is_empty() {
        f.render_widget(
            Paragraph::new(Line::from(Span::styled(
                metrics,
                Style::default().fg(theme::muted()),
            )))
            .alignment(Alignment::Right),
            columns[1],
        );
    }
}

/// Compact session metrics shown at the right of the footer status row, moved
/// here from the removed sidebar. Empty until a turn has completed.
fn footer_metrics(s: &TuiState) -> String {
    let metrics = &s.session_metrics;
    if metrics.turns == 0 {
        return String::new();
    }
    format!(
        "{} turns · {} tools · ↑{} ↓{} · {}",
        metrics.turns,
        metrics.tool_calls,
        format_tokens(metrics.input_tokens),
        format_tokens(metrics.output_tokens),
        format_duration(std::time::Duration::from_millis(metrics.elapsed_ms)),
    )
}

/// Session name shown in the footer: the trimmed title, or the first 8 chars
/// of the session id when untitled (matching `SessionMeta::display_name`).
fn session_label(s: &TuiState) -> String {
    match s
        .session_title
        .as_deref()
        .map(str::trim)
        .filter(|title| !title.is_empty())
    {
        Some(title) => title.to_string(),
        None => s.session_id.chars().take(8).collect(),
    }
}

fn truncate_chars(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    if max == 0 {
        return String::new();
    }
    let mut out: String = text.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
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

/// Replace the home-directory prefix with `~` so long absolute paths stay
/// readable in the footer.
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

/// Context-window usage: last request input tokens against the configured
/// window hint, colored by how full the window is.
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
    use hilo_core::session::{Session, SessionMeta};
    use ratatui::{Terminal, backend::TestBackend};
    use std::path::PathBuf;

    fn state() -> TuiState {
        TuiState::from_session(&Session::new(SessionMeta::new(
            PathBuf::from("/repo"),
            "local",
            "qwen",
        )))
    }

    fn render_footer(s: &TuiState, width: u16) -> String {
        let backend = TestBackend::new(width, FOOTER_HEIGHT);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| footer(frame, frame.area(), s))
            .unwrap();
        let buffer = terminal.backend().buffer();
        (0..FOOTER_HEIGHT)
            .map(|y| {
                (0..width)
                    .map(|x| buffer.cell((x, y)).unwrap().symbol())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn footer_shows_path_branch_model_and_metrics_slot() {
        let mut s = state();
        s.project = "/workspace/hilo".into();
        s.project_branch = Some("dev".into());
        s.status = "ready".into();
        let text = render_footer(&s, 100);
        assert!(text.contains("/workspace/hilo (dev)"), "{text}");
        assert!(text.contains("local / qwen"), "{text}");
        assert!(!text.contains("Ctrl + P"), "{text}");
        assert!(text.contains("ready"), "{text}");
        assert!(!text.contains("enter send"), "{text}");
    }

    #[test]
    fn footer_shows_session_name_after_the_branch() {
        let mut s = state();
        s.project = "/workspace/hilo".into();
        s.project_branch = Some("dev".into());
        s.session_title = Some("fix auth bug".into());
        s.status = "ready".into();
        let text = render_footer(&s, 120);
        assert!(
            text.contains("/workspace/hilo (dev) \u{2022} fix auth bug"),
            "{text}"
        );

        // Untitled sessions fall back to the 8-char id prefix.
        let mut s = state();
        s.project_branch = Some("dev".into());
        s.session_id = "abcdef1234567890".into();
        let text = render_footer(&s, 120);
        assert!(text.contains("/repo (dev) \u{2022} abcdef12"), "{text}");
    }

    #[test]
    fn narrow_footer_fits_and_keeps_status() {
        let mut s = state();
        s.project = "/workspace/hilo".into();
        s.status = "ready".into();
        let text = render_footer(&s, 40);
        assert!(text.contains("ready"), "{text}");
        assert!(!text.contains("Ctrl + P"), "{text}");
        for line in text.lines() {
            assert!(line.chars().count() <= 40, "line overflowed: {line:?}");
        }
    }

    #[test]
    fn running_footer_shows_elapsed_and_live_token_usage() {
        use hilo_core::provider::TokenUsage;

        let mut s = state();
        s.running = true;
        s.turn_started = Some(std::time::Instant::now());
        s.turn_usage = TokenUsage {
            input_tokens: Some(1_200),
            output_tokens: Some(80),
        };
        s.status = "working…".into();
        let text = render_footer(&s, 100);
        assert!(text.contains("working…"), "{text}");
        assert!(text.contains("↑1.2k ↓80"), "{text}");
    }

    #[test]
    fn footer_shows_session_metrics_once_a_turn_completed() {
        let mut s = state();
        s.status = "ready".into();
        s.session_metrics.turns = 2;
        s.session_metrics.tool_calls = 3;
        s.session_metrics.input_tokens = 1_500;
        s.session_metrics.output_tokens = 110;
        s.session_metrics.elapsed_ms = 3_500;
        let text = render_footer(&s, 100);
        assert!(text.contains("2 turns"), "{text}");
        assert!(text.contains("3 tools"), "{text}");
        assert!(text.contains("\u{2191}1.5k"), "{text}");
        assert!(text.contains("\u{2193}110"), "{text}");
    }

    #[test]
    fn cancel_armed_confirmation_replaces_status_text() {
        let mut s = state();
        s.running = true;
        s.start_tool("call_1", "bash", r#"{"command":"sleep 10"}"#);
        s.cancel_armed = true;
        s.cancel_tool_armed = true;
        let text = render_footer(&s, 100);
        assert!(text.contains("press Esc again to cancel tool"), "{text}");
        s.finish_tool("call_1", "bash", false, "done", None);
        let text = render_footer(&s, 100);
        assert!(!text.contains("cancel tool"), "{text}");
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
    fn fit_path_keeps_the_tail_on_a_segment_boundary() {
        assert_eq!(fit_path("/repo", 20), "/repo");
        assert_eq!(fit_path("/repo", 1), "…");
        let fitted = fit_path("/Users/me/Projects/rust_learn/hilo", 20);
        assert!(fitted.starts_with("…/"));
        assert!(fitted.ends_with("/hilo"));
        assert!(fitted.chars().count() <= 20);
    }

    #[test]
    fn context_usage_scales_tokens_and_percentage() {
        let mut s = state();
        s.context_window = Some(128_000);
        s.context_tokens = Some(8_200);
        let (label, style) = context_usage(&s);
        assert_eq!(label, "(6.4%)8.2k/128k");
        assert_eq!(style, Style::default().fg(theme::assistant()));

        s.context_tokens = Some(120_000);
        let (label, style) = context_usage(&s);
        assert_eq!(label, "(93.8%)120k/128k");
        assert_eq!(style, Style::default().fg(theme::error()));
    }
}
