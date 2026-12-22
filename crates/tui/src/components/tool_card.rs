use super::super::state::{Speaker, TranscriptEntry};
use crate::theme;
use crate::tui::widgets::diff_view;
use ratatui::{
    style::{Modifier, Style},
    text::{Line, Span},
};

const SPINNER: [&str; 4] = ["·", "⠋", "⠙", "⠸"];

pub fn append(lines: &mut Vec<Line<'static>>, entry: &TranscriptEntry, tick: usize, width: usize) {
    let (summary, detail) = entry.text.split_once('\n').unwrap_or((&entry.text, ""));
    let tool = summary
        .split_once("  ")
        .map(|(name, _)| name)
        .unwrap_or(summary);
    let detail_lines = display_detail(tool, detail, entry.tool_error);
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
        "cancelled by user".into()
    } else if entry.tool_error {
        format!(
            "failed{}",
            elapsed
                .map(|duration| format!(" · {}", format_duration(duration)))
                .unwrap_or_default()
        )
    } else {
        let output_lines = detail_lines.len();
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
    let background = if entry.tool_cancelled {
        theme::tool_cancelled_background()
    } else if entry.tool_error {
        theme::tool_error_background()
    } else if entry.tool_running || entry.tool_pending_approval {
        theme::tool_running_background()
    } else {
        theme::tool_done_background()
    };
    let color = if entry.tool_cancelled || entry.tool_pending_approval {
        theme::warning()
    } else if entry.tool_error {
        theme::error()
    } else {
        theme::muted()
    };
    let summary = summarize_tool(summary);
    let mut header = Vec::new();
    if entry.tool_depth > 0 {
        let mut prefix = String::new();
        for _ in 1..entry.tool_depth {
            prefix.push_str("  │ ");
        }
        prefix.push_str("  ├─ ");
        header.push(Span::styled(
            prefix,
            Style::default().fg(theme::muted()).bg(background),
        ));
    } else {
        header.push(Span::styled(
            if entry.expanded { " ▾ " } else { " ▸ " },
            Style::default().fg(color).bg(background),
        ));
    }
    if entry.tool_depth > 0 {
        header.push(Span::styled(
            if entry.expanded { "▾ " } else { "▸ " },
            Style::default().fg(color).bg(background),
        ));
    }
    header.extend([
        Span::styled(
            summary.to_owned(),
            Style::default()
                .fg(theme::strong())
                .bg(background)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            format!("  {status}"),
            Style::default()
                .fg(if entry.tool_cancelled || entry.tool_pending_approval {
                    theme::warning()
                } else if entry.tool_error {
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
    ]);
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
        } else if !detail_lines.is_empty() {
            let output = detail_lines.iter().take(80).collect::<Vec<_>>();
            lines.extend(output.iter().map(|line| {
                Line::from(Span::styled(
                    format!("{}    {line}", "  ".repeat(entry.tool_depth)),
                    Style::default().fg(theme::body()),
                ))
            }));
            if detail_lines.len() > output.len() {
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
        "bash" => match tool_arg(args, "command") {
            Some(command) => format!("bash · {}", summarize_command(&command)),
            None => "bash · run command".into(),
        },
        "web_search" => match tool_arg(args, "query") {
            Some(query) => format!("web_search · {query}"),
            None => "web_search · query".into(),
        },
        "web_fetch" => match tool_arg(args, "url") {
            Some(url) => format!("web_fetch · {url}"),
            None => "web_fetch · URL".into(),
        },
        "execute" => match tool_arg(args, "code") {
            Some(code) => {
                let first = code.lines().next().unwrap_or_default().trim();
                format!("execute · {}", summarize_command(first))
            }
            None => "execute · script".into(),
        },
        _ => format!("{name} · tool call"),
    }
}

/// Present bash output like a terminal transcript: keep the echoed command,
/// but hide the success exit marker (`[exit 0]`) that Hilo sends to the model.
/// Non-zero exit codes stay visible so failures explain themselves.
fn display_detail<'a>(tool: &str, detail: &'a str, is_error: bool) -> Vec<&'a str> {
    let mut lines: Vec<&str> = detail.lines().collect();
    if tool == "bash" && !is_error && lines.get(1).is_some_and(|line| line.trim() == "[exit 0]") {
        lines.remove(1);
    }
    lines
}

fn summarize_command(command: &str) -> String {
    let line = command.lines().next().unwrap_or_default().trim();
    if line.is_empty() {
        return "run command".into();
    }
    let mut summary = line.chars().take(72).collect::<String>();
    if line.chars().count() > 72 {
        summary.push('…');
    }
    summary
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

#[cfg(test)]
mod tests {
    use super::*;

    fn render(entry: &TranscriptEntry) -> String {
        let mut lines = Vec::new();
        append(&mut lines, entry, 0, 80);
        lines
            .iter()
            .map(|line| {
                line.spans
                    .iter()
                    .map(|span| span.content.as_ref())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn bash_card_shows_the_command_and_hides_the_success_exit_marker() {
        let mut entry = TranscriptEntry::new(
            Speaker::Tool,
            "bash  {\"command\":\"printf hello\"}\n$ printf hello\n[exit 0]\nhello",
        );
        entry.expanded = true;
        let rendered = render(&entry);
        assert!(rendered.contains("bash · printf hello"));
        assert!(rendered.contains("$ printf hello"));
        assert!(rendered.contains("hello"));
        assert!(!rendered.contains("[exit 0]"));
    }

    #[test]
    fn bash_card_keeps_a_failure_exit_code() {
        let mut entry = TranscriptEntry::new(
            Speaker::Tool,
            "bash  {\"command\":\"false\"}\n$ false\n[exit 1]",
        );
        entry.expanded = true;
        entry.tool_error = true;
        let rendered = render(&entry);
        assert!(rendered.contains("[exit 1]"));
    }

    #[test]
    fn cancelled_bash_card_is_distinct_from_failed() {
        let mut entry = TranscriptEntry::new(
            Speaker::Tool,
            "bash  {\"command\":\"sleep 10\"}\n$ sleep 10\n[exit 130]",
        );
        entry.tool_cancelled = true;
        let rendered = render(&entry);
        assert!(rendered.contains("cancelled by user"));
        assert!(!rendered.contains("failed"));
    }

    #[test]
    fn command_summary_stays_on_one_line() {
        assert_eq!(summarize_command("echo hi\necho bye"), "echo hi");
        assert_eq!(summarize_command("   "), "run command");
        let long = "x".repeat(90);
        assert!(summarize_command(&long).ends_with('…'));
    }
    #[test]
    fn execute_card_summarizes_the_script_and_nested_calls_are_indented() {
        let mut parent = TranscriptEntry::new(
            Speaker::Tool,
            "execute  {\"code\":\"read(\\\"a.txt\\\");\\nread(\\\"b.txt\\\")\"}",
        );
        parent.tool_running = true;
        let rendered = render(&parent);
        assert!(rendered.contains("▸ execute · read(\"a.txt\");"));

        let mut child = TranscriptEntry::new(Speaker::Tool, "read  {\"path\":\"a.txt\"}");
        child.tool_depth = 1;
        child.tool_running = true;
        let rendered = render(&child);
        assert!(rendered.contains("  ├─ ▸ read · a.txt"));
        assert!(!rendered.starts_with(" ▸"));
    }

    #[test]
    fn deeper_nested_calls_repeat_the_tree_trunk() {
        let mut child = TranscriptEntry::new(Speaker::Tool, "bash  {\"command\":\"echo hi\"}");
        child.tool_depth = 2;
        let rendered = render(&child);
        assert!(rendered.contains("  │   ├─ ▸ bash · echo hi"));
    }
}
