#![allow(unused_imports)]

use super::super::super::state::{TuiState, format_tokens};
use crate::theme;
use chrono::{DateTime, Utc};
use ratatui::{
    Frame,
    layout::{Alignment, Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, Paragraph, Wrap},
};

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

fn relative_age(updated: DateTime<Utc>, now: DateTime<Utc>) -> String {
    let seconds = now.signed_duration_since(updated).num_seconds();
    if seconds < 60 {
        "just now".into()
    } else if seconds < 3_600 {
        format!("{}m ago", seconds / 60)
    } else if seconds < 86_400 {
        format!("{}h ago", seconds / 3_600)
    } else if seconds < 7 * 86_400 {
        format!("{}d ago", seconds / 86_400)
    } else {
        updated.format("%Y-%m-%d").to_string()
    }
}

fn filter_line(s: &TuiState, matched: usize) -> Line<'static> {
    let mut spans = vec![Span::styled("Filter ", Style::default().fg(theme::muted()))];
    if s.session_filter.is_empty() && !s.session_picker_filtering {
        spans.push(Span::styled(
            "/ to filter",
            Style::default().fg(theme::muted()),
        ));
    } else {
        spans.push(Span::styled(
            s.session_filter.clone(),
            Style::default().fg(theme::body()),
        ));
        if s.session_picker_filtering {
            spans.push(Span::styled("▌", Style::default().fg(theme::accent())));
        }
    }
    spans.push(Span::styled(
        format!("  ·  {matched}/{}", s.sessions.len()),
        Style::default().fg(theme::muted()),
    ));
    if !s.session_filter.is_empty() && !s.session_picker_filtering {
        spans.push(Span::styled(
            "  ·  ctrl-u clear",
            Style::default().fg(theme::muted()),
        ));
    }
    Line::from(spans)
}

pub(crate) fn session_picker(f: &mut Frame, area: Rect, s: &TuiState) {
    let width = area.width.min(86);
    let matches = s.session_picker_matches();
    let row_count = matches.len().max(1);
    let height = (row_count as u16 + 4).min(area.height.saturating_sub(2));
    let popup = Rect {
        x: area.x + (area.width - width) / 2,
        y: area.y + (area.height - height) / 2,
        width,
        height,
    };
    f.render_widget(Clear, popup);
    let title = match &s.session_delete_confirm {
        Some(id) => {
            let short: String = id.chars().take(8).collect();
            format!(" Sessions  ·  Delete #{short}?  ·  y confirm  ·  n/Esc cancel ")
        }
        None if s.session_picker_filtering => format!(
            " Sessions  {}/{}  ·  typing filter  ·  Enter/Esc done  ·  Ctrl-U clear ",
            matches.len(),
            s.sessions.len()
        ),
        None if s.session_search_query.is_some() => format!(
            " Sessions  {} hit(s) for \"{}\"  ·  Enter restore · / filter · Esc close ",
            matches.len(),
            truncate(s.session_search_query.as_deref().unwrap_or_default(), 22)
        ),
        None => format!(
            " Sessions  {}/{}  ·  Enter restore · / filter · r rename · d delete ",
            matches.len(),
            s.sessions.len()
        ),
    };
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(theme::accent()))
        .title(title);
    let inner = block.inner(popup);
    f.render_widget(block, popup);

    let chunks = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Min(1),
    ])
    .split(inner);
    f.render_widget(Paragraph::new(filter_line(s, matches.len())), chunks[0]);

    if matches.is_empty() {
        let message = if s.sessions.is_empty() {
            "No saved sessions for this project."
        } else {
            "No sessions match the current filter."
        };
        f.render_widget(
            Paragraph::new(Line::from(Span::styled(
                message,
                Style::default().fg(theme::muted()),
            ))),
            chunks[2],
        );
        return;
    }

    let visible = chunks[2].height as usize;
    let selected = s.session_picker_selected.min(matches.len() - 1);
    let start = selected
        .saturating_sub(visible.saturating_sub(1))
        .min(matches.len().saturating_sub(visible.max(1)));
    let now = Utc::now();
    let rows = matches
        .iter()
        .enumerate()
        .skip(start)
        .take(visible.max(1))
        .map(|(index, meta)| {
            let is_selected = index == selected;
            let active = meta.id.starts_with(&s.session_id);
            let style = if is_selected {
                Style::default()
                    .fg(theme::on_accent())
                    .bg(theme::accent())
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(theme::body())
            };
            let muted = if is_selected {
                style
            } else {
                Style::default().fg(theme::muted())
            };
            let short: String = meta.id.chars().take(8).collect();
            let title = match meta.title.as_deref().map(str::trim) {
                Some(title) if !title.is_empty() => truncate(title, 34),
                _ => "(untitled)".into(),
            };
            let marker = if active { "●" } else { " " };
            let detail = if let Some(snippet) = s.session_search_snippets.get(&meta.id) {
                format!(
                    "  {short}  {}/{}  ·  {}",
                    meta.endpoint,
                    meta.model,
                    truncate(snippet, 52)
                )
            } else if meta.metrics.is_empty() {
                format!(
                    "  {short}  {}/{}  ·  {}  ·  new",
                    meta.endpoint,
                    meta.model,
                    relative_age(meta.updated_at, now)
                )
            } else {
                format!(
                    "  {short}  {}/{}  ·  {}  ·  {} turn(s) · {} tok",
                    meta.endpoint,
                    meta.model,
                    relative_age(meta.updated_at, now),
                    meta.metrics.turns,
                    format_tokens(meta.metrics.total_tokens())
                )
            };
            Line::from(vec![
                Span::styled(
                    format!("{} {}", if is_selected { "›" } else { " " }, marker),
                    style,
                ),
                Span::styled(format!(" {title}"), style),
                Span::styled(detail, muted),
            ])
        })
        .collect::<Vec<_>>();
    f.render_widget(Paragraph::new(rows), chunks[2]);
}

#[cfg(test)]
mod tests {
    use super::*;
    use hilo_core::session::{Session, SessionMeta, SessionMetrics};
    use ratatui::{Terminal, backend::TestBackend};
    use std::path::PathBuf;

    fn state_with(sessions: Vec<SessionMeta>) -> TuiState {
        let mut s = TuiState::from_session(&Session::new(SessionMeta::new(
            PathBuf::from("/repo"),
            "local",
            "qwen",
        )));
        s.open_session_picker(sessions);
        s
    }

    fn rendered(s: &TuiState) -> String {
        let backend = TestBackend::new(100, 24);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| session_picker(frame, frame.area(), s))
            .unwrap();
        let buffer = terminal.backend().buffer();
        (0..24)
            .map(|y| {
                (0..100)
                    .map(|x| buffer.cell((x, y)).unwrap().symbol())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn picker_shows_filter_counts_rich_metadata_and_filtered_rows() {
        let mut active = SessionMeta::new(PathBuf::from("/repo"), "local", "qwen");
        active.id = "aaaa1111full".into();
        active.title = Some("Fix login bug".into());
        active.updated_at = Utc::now();
        active.metrics = SessionMetrics {
            turns: 3,
            tool_calls: 5,
            input_tokens: 12_300,
            output_tokens: 1_200,
            elapsed_ms: 6_000,
        };
        let mut other = SessionMeta::new(PathBuf::from("/repo"), "cloud", "gpt-test");
        other.id = "bbbb2222full".into();
        other.title = Some("Refactor parser".into());
        let mut s = state_with(vec![active, other]);
        s.session_id = "aaaa1111".into();

        let text = rendered(&s);
        assert!(text.contains("Sessions  2/2"));
        assert!(text.contains("/ to filter"));
        assert!(text.contains("Fix login bug"));
        assert!(text.contains("Refactor parser"));
        assert!(text.contains("aaaa1111"));
        assert!(text.contains("local/qwen"));
        assert!(text.contains("just now"));
        assert!(text.contains("3 turn(s) · 13.5k tok"));
        assert!(text.contains("bbbb2222"));

        s.session_filter = "parser".into();
        s.session_picker_filtering = true;
        let text = rendered(&s);
        assert!(text.contains("Sessions  1/2"));
        assert!(text.contains("Filter parser▌"));
        assert!(text.contains("Refactor parser"));
        assert!(!text.contains("Fix login bug"));
        assert!(text.contains("typing filter"));
    }

    #[test]
    fn picker_shows_full_text_search_header_and_snippets() {
        let mut meta = SessionMeta::new(PathBuf::from("/repo"), "local", "qwen2.5");
        meta.id = "cccc3333full".into();
        meta.title = Some("Debug login".into());
        let hit = hilo_core::session::SessionSearchHit {
            meta,
            snippet: "…please fix the login bug now…".into(),
            matches: 2,
        };
        let mut s = state_with(Vec::new());
        s.open_session_search(vec![hit], "login");
        let text = rendered(&s);
        assert!(text.contains("1 hit(s) for \"login\""));
        assert!(text.contains("Debug login"));
        assert!(text.contains("please fix the login bug"));
    }

    #[test]
    fn picker_reports_when_no_sessions_match() {
        let mut meta = SessionMeta::new(PathBuf::from("/repo"), "local", "qwen");
        meta.id = "aaaa1111".into();
        meta.title = Some("Alpha".into());
        let mut s = state_with(vec![meta]);
        s.session_filter = "zzz".into();
        let text = rendered(&s);
        assert!(text.contains("No sessions match the current filter."));
        assert!(text.contains("Filter zzz"));
    }

    #[test]
    fn relative_age_formats_minutes_hours_days_and_dates() {
        let now = Utc::now();
        assert_eq!(relative_age(now, now), "just now");
        assert_eq!(
            relative_age(now - chrono::Duration::minutes(5), now),
            "5m ago"
        );
        assert_eq!(
            relative_age(now - chrono::Duration::hours(3), now),
            "3h ago"
        );
        assert_eq!(relative_age(now - chrono::Duration::days(2), now), "2d ago");
        let old = now - chrono::Duration::days(30);
        assert_eq!(relative_age(old, now), old.format("%Y-%m-%d").to_string());
    }
}
