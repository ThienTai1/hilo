use super::super::super::state::{TuiState, format_duration, format_tokens, token_summary};
use super::super::status_bar::context_usage;
use crate::theme;
use hilo_core::agent::AUTO_COMPACT_THRESHOLD_PERCENT;
use ratatui::{
    Frame,
    layout::Rect,
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, Paragraph},
};
use std::time::Duration;

const MODAL_WIDTH: u16 = 76;

struct Row {
    key: &'static str,
    value: String,
}

enum StatusRow {
    Section(&'static str),
    Pair(Row),
}

fn pair(key: &'static str, value: impl Into<String>) -> StatusRow {
    StatusRow::Pair(Row {
        key,
        value: value.into(),
    })
}

fn state_label(s: &TuiState) -> &'static str {
    if s.pending.is_some() {
        "waiting for approval"
    } else if s.question.is_some() {
        "waiting for answer"
    } else if s.auth_prompt.is_some() || s.auth_busy {
        "signing in"
    } else if s.update_busy {
        "updating Hilo"
    } else if s.running && s.cancel_armed {
        "running · cancel armed"
    } else if s.running {
        "running"
    } else {
        "idle"
    }
}

fn current_elapsed(s: &TuiState) -> Option<Duration> {
    if s.running {
        s.turn_started.map(|started| started.elapsed())
    } else {
        s.turn_elapsed
    }
}

/// Snapshot rows for the `/status` overlay. Keeping this as plain rows lets
/// tests assert on formatted metrics without a terminal.
fn status_rows(s: &TuiState) -> Vec<StatusRow> {
    let mut rows = Vec::new();
    rows.push(StatusRow::Section("Session"));
    rows.push(pair("id", format!("#{}", s.session_id)));
    rows.push(pair(
        "title",
        s.session_title
            .as_deref()
            .map(str::trim)
            .filter(|title| !title.is_empty())
            .unwrap_or("(untitled)"),
    ));
    rows.push(pair("project", s.project.clone()));
    rows.push(pair(
        "branch",
        s.project_branch.as_deref().unwrap_or("(none)"),
    ));
    rows.push(pair("endpoint", format!("{} / {}", s.endpoint, s.model)));
    rows.push(pair("state", state_label(s)));

    rows.push(StatusRow::Section("Context"));
    let (usage_label, _) = context_usage(s);
    rows.push(pair("usage", usage_label));
    rows.push(pair(
        "last request",
        s.context_tokens
            .map(format_tokens)
            .unwrap_or_else(|| "—".into()),
    ));
    rows.push(pair(
        "window",
        s.context_window
            .map(|window| format_tokens(window as u64))
            .unwrap_or_else(|| "unknown".into()),
    ));
    rows.push(pair(
        "remaining",
        match (s.context_tokens, s.context_window) {
            (Some(used), Some(window)) => format_tokens((window as u64).saturating_sub(used)),
            _ => "—".into(),
        },
    ));
    rows.push(pair(
        "auto-compact",
        match s.context_window {
            Some(window) if window > 0 => format!(
                "{AUTO_COMPACT_THRESHOLD_PERCENT}% · {} tok",
                format_tokens(window as u64 * AUTO_COMPACT_THRESHOLD_PERCENT / 100)
            ),
            _ => "when window is known".into(),
        },
    ));

    rows.push(StatusRow::Section("Current turn"));
    rows.push(pair("status", s.status.clone()));
    rows.push(pair(
        "elapsed",
        current_elapsed(s)
            .map(format_duration)
            .unwrap_or_else(|| "—".into()),
    ));
    rows.push(pair(
        "tokens",
        token_summary(&s.turn_usage).unwrap_or_else(|| "—".into()),
    ));
    rows.push(pair(
        "est. cost",
        s.turn_cost().unwrap_or_else(|| "—".into()),
    ));
    rows.push(pair("tool calls", s.turn_tool_calls.to_string()));

    rows.push(StatusRow::Section("Session totals"));
    let metrics = &s.session_metrics;
    rows.push(pair("turns", metrics.turns.to_string()));
    rows.push(pair("tool calls", metrics.tool_calls.to_string()));
    rows.push(pair(
        "tokens",
        if metrics.is_empty() {
            "—".into()
        } else {
            format!(
                "↑{} ↓{} · total {}",
                format_tokens(metrics.input_tokens),
                format_tokens(metrics.output_tokens),
                format_tokens(metrics.total_tokens())
            )
        },
    ));
    rows.push(pair(
        "est. cost",
        s.session_cost().unwrap_or_else(|| "—".into()),
    ));
    rows.push(pair(
        "wall time",
        if metrics.turns == 0 {
            "—".into()
        } else {
            format_duration(Duration::from_millis(metrics.elapsed_ms))
        },
    ));
    rows.push(pair(
        "avg / turn",
        if metrics.turns == 0 {
            "—".into()
        } else {
            format_duration(Duration::from_millis(
                metrics.elapsed_ms / metrics.turns as u64,
            ))
        },
    ));

    rows.push(StatusRow::Section("Runtime"));
    rows.push(pair("tool mode", s.settings.values.tool_mode.as_str()));
    rows.push(pair(
        "auto-approve",
        format!(
            "shell {} · destructive {}",
            on_off(s.settings.values.auto_approve_shell),
            on_off(s.settings.values.auto_approve_destructive)
        ),
    ));
    rows.push(pair("reasoning view", on_off(s.show_reasoning)));
    rows.push(pair("theme", s.settings.values.theme.label()));
    rows
}

fn on_off(value: bool) -> &'static str {
    if value { "on" } else { "off" }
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

pub(crate) fn status(f: &mut Frame, area: Rect, s: &TuiState) {
    let rows = status_rows(s);
    let width = area.width.min(MODAL_WIDTH);
    let max_inner_height = area.height.saturating_sub(2) as usize;
    let inner_height = rows.len().min(max_inner_height.max(1));
    let height = (inner_height as u16 + 2).min(area.height);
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
        .title(" Status & metrics  ·  ↑/↓ scroll  ·  Esc close ");
    let inner = block.inner(popup);
    f.render_widget(block, popup);

    let key_width = 13usize.min(inner.width as usize);
    let value_width = (inner.width as usize).saturating_sub(key_width + 2);
    let lines: Vec<Line<'static>> = rows
        .into_iter()
        .map(|row| match row {
            StatusRow::Section(title) => Line::from(Span::styled(
                title,
                Style::default()
                    .fg(theme::accent())
                    .add_modifier(Modifier::BOLD),
            )),
            StatusRow::Pair(Row { key, value }) => Line::from(vec![
                Span::styled(
                    format!(
                        "  {}{}",
                        key,
                        " ".repeat(key_width.saturating_sub(key.len()))
                    ),
                    Style::default().fg(theme::muted()),
                ),
                Span::styled(
                    truncate(&value, value_width),
                    Style::default().fg(theme::body()),
                ),
            ]),
        })
        .collect();
    let visible = inner.height as usize;
    let max_scroll = lines.len().saturating_sub(visible);
    let scroll = s.status_scroll.min(max_scroll) as u16;
    f.render_widget(Paragraph::new(lines).scroll((scroll, 0)), inner);
}

#[cfg(test)]
mod tests {
    use super::*;
    use hilo_core::provider::TokenUsage;
    use hilo_core::session::{Session, SessionMeta, SessionMetrics};
    use ratatui::{Terminal, backend::TestBackend};
    use std::path::PathBuf;

    fn state() -> TuiState {
        let mut meta = SessionMeta::new(PathBuf::from("/repo"), "local", "qwen");
        meta.title = Some("metrics check".into());
        let mut session = Session::new(meta);
        session.meta.metrics = SessionMetrics {
            turns: 3,
            tool_calls: 5,
            input_tokens: 12_300,
            output_tokens: 1_200,
            elapsed_ms: 6_000,
        };
        TuiState::from_session(&session)
    }

    fn rendered(s: &mut TuiState) -> String {
        let backend = TestBackend::new(100, 40);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| status(frame, frame.area(), s))
            .unwrap();
        let buffer = terminal.backend().buffer();
        (0..40)
            .map(|y| {
                (0..100)
                    .map(|x| buffer.cell((x, y)).unwrap().symbol())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn status_modal_renders_context_turn_and_session_metrics() {
        let mut s = state();
        s.context_window = Some(128_000);
        s.context_tokens = Some(8_200);
        s.turn_usage = TokenUsage {
            input_tokens: Some(1_200),
            output_tokens: Some(80),
        };
        s.turn_tool_calls = 2;
        let text = rendered(&mut s);
        assert!(text.contains("Status & metrics"));
        assert!(text.contains("metrics check"));
        assert!(text.contains("(6.4%)8.2k/128k"));
        assert!(text.contains("auto-compact"));
        assert!(text.contains("90% · 115.2k tok"));
        assert!(text.contains("↑1.2k ↓80"));
        assert!(text.contains("turns"));
        assert!(text.contains("12.3k"));
        assert!(text.contains("wall time"));
        assert!(text.contains("6.0s"));
        assert!(text.contains("avg / turn"));
        assert!(text.contains("2.0s"));
    }

    #[test]
    fn status_modal_renders_cost_estimates_for_priced_endpoints() {
        let mut s = state();
        s.configure(
            vec![hilo_core::app::EndpointSummary {
                name: "cloud".into(),
                provider: "openai".into(),
                model: "gpt-4o-mini".into(),
                thinking: false,
                context_window: Some(128_000),
                pricing: Some(hilo_core::config::TokenPricing {
                    input_per_million: 1.0,
                    output_per_million: 2.0,
                }),
            }],
            s.settings.values.clone(),
        );
        s.endpoint = "cloud".into();
        s.turn_usage = TokenUsage {
            input_tokens: Some(1_200),
            output_tokens: Some(80),
        };
        let text = rendered(&mut s);
        assert!(text.contains("est. cost"));
        assert!(text.contains("~$0.0014"), "{text}");
        assert!(text.contains("~$0.015"), "{text}");
        // Local/unpriced endpoints keep the placeholder.
        s.endpoint = "unpriced".into();
        let rows = status_rows(&s)
            .into_iter()
            .filter_map(|row| match row {
                StatusRow::Pair(pair) if pair.key == "est. cost" => Some(pair.value),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(rows, vec!["—", "—"]);
    }

    #[test]
    fn status_rows_handle_an_empty_session_and_unknown_window() {
        let s = TuiState::from_session(&Session::new(SessionMeta::new(
            PathBuf::from("/repo"),
            "local",
            "qwen",
        )));
        let rows = status_rows(&s);
        let text = rows
            .into_iter()
            .map(|row| match row {
                StatusRow::Section(title) => title.to_string(),
                StatusRow::Pair(row) => format!("{}={}", row.key, row.value),
            })
            .collect::<Vec<_>>()
            .join("\n");
        assert!(text.contains("usage=ctx —"));
        assert!(text.contains("window=unknown"));
        assert!(text.contains("tokens=—"));
        assert!(text.contains("avg / turn=—"));
        assert!(text.contains("state=idle"));
    }
}
