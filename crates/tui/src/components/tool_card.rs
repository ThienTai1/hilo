use super::super::state::{Speaker, TranscriptEntry};
use crate::theme;
use crate::tui::widgets::diff_view;
use ratatui::{
    style::{Color, Modifier, Style},
    text::{Line, Span},
};

const SPINNER: [&str; 4] = ["·", "⠋", "⠙", "⠸"];

pub fn append(lines: &mut Vec<Line<'static>>, entry: &TranscriptEntry, tick: usize, width: usize) {
    let (summary, detail) = entry.text.split_once('\n').unwrap_or((&entry.text, ""));
    let elapsed = entry
        .tool_elapsed
        .or_else(|| entry.tool_started_at.map(|started| started.elapsed()));
    let status = if entry.tool_pending_approval {
        "needs approval".to_string()
    } else if entry.tool_running {
        elapsed
            .map(|duration| format!("running {}", format_duration(duration)))
            .unwrap_or_else(|| "running".into())
    } else if entry.tool_cancelled {
        "cancelled".into()
    } else if entry.tool_error {
        format!(
            "failed{}",
            elapsed
                .map(|duration| format!(" · {}", format_duration(duration)))
                .unwrap_or_default()
        )
    } else {
        let output_lines = detail.lines().count();
        format!(
            "done{}{}",
            elapsed
                .map(|duration| format!(" · {}", format_duration(duration)))
                .unwrap_or_default(),
            if output_lines > 0 {
                format!(" · {output_lines} lines")
            } else {
                String::new()
            }
        )
    };
    let background = if entry.tool_error || entry.tool_cancelled {
        Color::Rgb(75, 38, 38)
    } else if entry.tool_running || entry.tool_pending_approval {
        Color::Rgb(56, 51, 35)
    } else {
        Color::Rgb(38, 65, 45)
    };
    let color = if entry.tool_error || entry.tool_cancelled {
        theme::error()
    } else if entry.tool_pending_approval {
        theme::warning()
    } else {
        theme::muted()
    };
    let summary = summarize_tool(summary);
    let mut header = vec![
        Span::styled(
            if entry.expanded { " ▾ " } else { " ▸ " },
            Style::default().fg(color).bg(background),
        ),
        Span::styled(
            summary.to_owned(),
            Style::default()
                .fg(Color::White)
                .bg(background)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            format!("  {status}"),
            Style::default()
                .fg(if entry.tool_error || entry.tool_cancelled {
                    theme::error()
                } else if entry.tool_pending_approval {
                    theme::warning()
                } else {
                    theme::muted()
                })
                .bg(background),
        ),
        Span::styled(
            if entry.tool_running {
                format!(" {}", SPINNER[tick % SPINNER.len()])
            } else {
                String::new()
            },
            Style::default().fg(theme::warning()).bg(background),
        ),
    ];
    let used = header
        .iter()
        .map(|span| span.content.chars().count())
        .sum::<usize>();
    header.push(Span::styled(
        " ".repeat(width.saturating_sub(used)),
        Style::default().bg(background),
    ));
    lines.push(Line::from(header));
    if entry.expanded {
        if let Some(diff) = &entry.ui_detail {
            lines.extend(diff_view::render(diff, width));
        } else if !detail.is_empty() {
            let output = detail.lines().take(80).collect::<Vec<_>>();
            lines.extend(output.iter().map(|line| {
                Line::from(Span::styled(
                    format!("    {line}"),
                    Style::default().fg(theme::body()),
                ))
            }));
            if detail.lines().count() > output.len() {
                lines.push(Line::from(Span::styled(
                    "    … output truncated; expand or inspect with read",
                    Style::default().fg(theme::muted()),
                )));
            }
        }
    }
    debug_assert_eq!(entry.speaker, Speaker::Tool);
}

fn format_duration(duration: std::time::Duration) -> String {
    if duration.as_secs_f64() < 1.0 {
        format!("{}ms", duration.as_millis())
    } else if duration.as_secs() < 60 {
        format!("{:.1}s", duration.as_secs_f64())
    } else {
        format!(
            "{}m {:02}s",
            duration.as_secs() / 60,
            duration.as_secs() % 60
        )
    }
}

fn summarize_tool(text: &str) -> String {
    let Some((name, args)) = text.split_once("  ") else {
        return text.into();
    };
    match name {
        "read" | "write" | "edit" => match tool_arg(args, "path") {
            Some(path) => format!("{name} · {path}"),
            None => format!("{name} · tool call"),
        },
        "bash" => "bash · run command".into(),
        "web_search" => match tool_arg(args, "query") {
            Some(query) => format!("web_search · {query}"),
            None => "web_search · query".into(),
        },
        "web_fetch" => match tool_arg(args, "url") {
            Some(url) => format!("web_fetch · {url}"),
            None => "web_fetch · URL".into(),
        },
        _ => format!("{name} · tool call"),
    }
}

fn tool_arg(args: &str, key: &str) -> Option<String> {
    serde_json::from_str::<serde_json::Value>(args)
        .ok()
        .and_then(|value| {
            value
                .get(key)
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned)
        })
}
