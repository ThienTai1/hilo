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
    let status = if entry.tool_running {
        "running"
    } else if entry.tool_error {
        "failed"
    } else {
        "done"
    };
    let background = if entry.tool_error {
        Color::Rgb(75, 38, 38)
    } else if entry.tool_running {
        Color::Rgb(56, 51, 35)
    } else {
        Color::Rgb(38, 65, 45)
    };
    let color = if entry.tool_error {
        theme::error()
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
                .fg(if entry.tool_error {
                    theme::error()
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
