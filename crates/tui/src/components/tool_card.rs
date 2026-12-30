//! Tool card rendering.
//!
//! Each tool call is a slim row: a verb-style summary (`Edit src/app.rs`, `Bash cargo test`), optional change
//! stats, a status label, and a right-aligned elapsed time. Failures surface
//! their first error line collapsed so the transcript reads at a glance.
//!
//! Nested Code Mode host calls are grouped under their parent: children of a
//! collapsed parent are hidden, while an expanded parent shows its subtree
//! indented with a thin vertical trunk.

use super::super::state::{Speaker, ToolPayload, ToolStatus, TranscriptEntry};
use crate::theme;
use crate::tui::state::format_duration;
use crate::tui::widgets::diff_view;
use ratatui::{
    style::{Color, Modifier, Style},
    text::{Line, Span},
};

const SPINNER: [&str; 4] = ["·", "⠋", "⠙", "⠸"];
const MAX_INLINE_OUTPUT: usize = 80;
const BASH_PREVIEW_LINES: usize = 4;

/// How deeply nested a card is and whether its parent chain is open. Cards
/// whose ancestors are collapsed emit nothing, so the visible transcript is a
/// clean tree without indentation for hidden branches.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Nesting {
    pub depth: usize,
    pub visible: bool,
}

impl Nesting {
    pub const ROOT: Self = Self {
        depth: 0,
        visible: true,
    };
}

pub fn append(lines: &mut Vec<Line<'static>>, entry: &TranscriptEntry, tick: usize, width: usize) {
    append_nested(lines, entry, tick, width, Nesting::ROOT);
}

/// Append one tool card at `nesting`. Hidden cards emit nothing.
pub fn append_nested(
    lines: &mut Vec<Line<'static>>,
    entry: &TranscriptEntry,
    tick: usize,
    width: usize,
    nesting: Nesting,
) {
    debug_assert_eq!(entry.speaker, Speaker::Tool);
    if !nesting.visible {
        return;
    }
    let status = entry.tool_status();
    let (tool, args, detail) = split_entry(entry);
    let detail_lines = display_detail(&tool, &detail, status);
    let elapsed = entry
        .tool_elapsed
        .or_else(|| entry.tool_started_at.map(|started| started.elapsed()));
    let bg = background(entry);
    let header = build_header(
        entry,
        nesting,
        &tool,
        &args,
        status,
        &detail_lines,
        elapsed,
        tick,
        width,
        bg,
    );
    lines.push(Line::from(header));
    if tool == "bash" {
        append_bash_body(lines, entry, &detail_lines, nesting.depth, elapsed, bg);
    } else if entry.expanded {
        append_body(lines, entry, &detail_lines, width, nesting.depth, bg);
    }
}

/// Background color for a tool card. Bash uses green for done and red for
/// failed; every other tool gets a neutral card surface that contrasts with
/// the terminal background.
pub(crate) fn background(entry: &TranscriptEntry) -> Color {
    let (tool, _, _) = split_entry(entry);
    if tool == "bash" {
        match entry.tool_status() {
            ToolStatus::Done => theme::tool_done_background(),
            ToolStatus::Failed => theme::tool_error_background(),
            ToolStatus::Cancelled => theme::tool_cancelled_background(),
            ToolStatus::Running | ToolStatus::PendingApproval => theme::tool_running_background(),
        }
    } else {
        theme::diff_background()
    }
}

/// Bash output preview: always show the first `BASH_PREVIEW_LINES` lines, with
/// expansion revealing the rest (capped at `MAX_INLINE_OUTPUT`). The elapsed
/// time is appended as the card's final line instead of sharing the header.
fn append_bash_body(
    lines: &mut Vec<Line<'static>>,
    entry: &TranscriptEntry,
    detail_lines: &[&str],
    depth: usize,
    elapsed: Option<std::time::Duration>,
    bg: Color,
) {
    let indent = body_indent(depth);
    let max_lines = if entry.expanded {
        MAX_INLINE_OUTPUT
    } else {
        BASH_PREVIEW_LINES
    };
    let shown = detail_lines.len().min(max_lines);
    for line in &detail_lines[..shown] {
        lines.push(Line::from(vec![
            Span::styled(indent.clone(), muted_on(bg)),
            Span::styled(
                (*line).to_string(),
                Style::default().fg(theme::body()).bg(bg),
            ),
        ]));
    }
    if detail_lines.len() > shown {
        let hidden = detail_lines.len() - shown;
        let noun = if hidden == 1 { "line" } else { "lines" };
        let suffix = if entry.expanded {
            String::new()
        } else {
            " · expand".to_string()
        };
        lines.push(Line::from(Span::styled(
            format!("{indent}… {hidden} more {noun}{suffix}"),
            muted_on(bg),
        )));
    }
    if let Some(duration) = elapsed {
        lines.push(Line::from(Span::styled(
            format!("{indent}{}", format_duration(duration)),
            muted_on(bg),
        )));
    }
}

/// Body rows for an expanded card: diff payload or text output, each capped at
/// `MAX_INLINE_OUTPUT` lines with an explicit "show more" hint.
fn append_body(
    lines: &mut Vec<Line<'static>>,
    entry: &TranscriptEntry,
    detail_lines: &[&str],
    width: usize,
    depth: usize,
    bg: Color,
) {
    let indent = body_indent(depth);
    if let Some(diff) = entry.diff_detail() {
        let inner_width = width.saturating_sub(indent.chars().count());
        for diff_line in diff_view::render(diff, inner_width) {
            let mut spans = vec![Span::styled(indent.clone(), muted_on(bg))];
            spans.extend(diff_line.spans);
            lines.push(Line::from(spans).style(diff_line.style));
        }
        return;
    }
    if detail_lines.is_empty() {
        return;
    }
    let shown = detail_lines.len().min(MAX_INLINE_OUTPUT);
    for line in &detail_lines[..shown] {
        lines.push(Line::from(vec![
            Span::styled(indent.clone(), muted_on(bg)),
            Span::styled(
                (*line).to_string(),
                Style::default().fg(theme::body()).bg(bg),
            ),
        ]));
    }
    if detail_lines.len() > shown {
        let hidden = detail_lines.len() - shown;
        let noun = if hidden == 1 { "line" } else { "lines" };
        lines.push(Line::from(Span::styled(
            format!("{indent}… {hidden} more {noun} · expand the card to see all lines"),
            muted_on(bg),
        )));
    }
}

fn body_indent(depth: usize) -> String {
    if depth == 0 {
        "  ".to_string()
    } else {
        format!("{}  ", "│ ".repeat(depth))
    }
}

fn muted_on(bg: Color) -> Style {
    Style::default().fg(theme::muted()).bg(bg)
}

fn status_label(
    tool: &str,
    status: ToolStatus,
    elapsed: Option<std::time::Duration>,
    detail_lines: &[&str],
) -> (String, Color, Color) {
    if tool == "bash" {
        let (label, color) = match status {
            ToolStatus::PendingApproval => ("needs approval", theme::warning()),
            ToolStatus::Running => ("running", theme::accent()),
            ToolStatus::Cancelled => ("cancelled by user", theme::warning()),
            ToolStatus::Failed => ("", theme::error()),
            ToolStatus::Done => ("", theme::muted()),
        };
        return (label.to_string(), color, color);
    }
    match status {
        ToolStatus::PendingApproval => {
            ("needs approval".into(), theme::warning(), theme::warning())
        }
        ToolStatus::Running => (
            elapsed
                .map(|d| format!("running {}", format_duration(d)))
                .unwrap_or_else(|| "running".into()),
            theme::warning(),
            theme::accent(),
        ),
        ToolStatus::Cancelled => (
            "cancelled by user".into(),
            theme::warning(),
            theme::warning(),
        ),
        ToolStatus::Failed => {
            let mut parts = Vec::new();
            if let Some(duration) = elapsed {
                parts.push(format_duration(duration));
            }
            // Surface the first meaningful line of the error so failures read
            // without expanding the card.
            if let Some(first) = error_line(detail_lines) {
                parts.push(truncate(first, 60));
            }
            (parts.join(" · "), theme::error(), theme::error())
        }
        ToolStatus::Done => {
            let lines = detail_lines.len();
            let mut parts = Vec::new();
            if let Some(duration) = elapsed {
                parts.push(format_duration(duration));
            }
            if lines > 0 {
                let noun = if lines == 1 { "line" } else { "lines" };
                parts.push(format!("{lines} {noun}"));
            }
            (parts.join(" · "), theme::muted(), theme::muted())
        }
    }
}

/// First meaningful error line: skip the `$ command` echo and the bare
/// `[exit N]` marker. The full output is one expand away.
fn error_line<'a>(detail_lines: &[&'a str]) -> Option<&'a str> {
    detail_lines
        .iter()
        .map(|line| line.trim())
        .find(|line| !line.is_empty() && !line.starts_with("$ ") && !line.starts_with("[exit "))
}

fn truncate(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    if max == 0 {
        return String::new();
    }
    let short: String = text.chars().take(max - 1).collect();
    format!("{short}…")
}

/// Compact `+12 −4` diff stat when the detail contains a unified diff.
fn change_stats(diff: &str) -> Option<String> {
    let mut added = 0usize;
    let mut removed = 0usize;
    let mut in_diff = false;
    for line in diff.lines() {
        if line.starts_with("+++ ") {
            in_diff = true;
        } else if line.starts_with("--- ") {
            continue;
        } else if in_diff && line.starts_with('+') {
            added += 1;
        } else if in_diff && line.starts_with('-') {
            removed += 1;
        }
    }
    if !in_diff || (added == 0 && removed == 0) {
        return None;
    }
    let mut parts = Vec::new();
    if added > 0 {
        parts.push(format!("+{added}"));
    }
    if removed > 0 {
        parts.push(format!("−{removed}"));
    }
    Some(parts.join(" "))
}

/// Split the stored "`tool  {args}\n<preview>`" text into tool name, args, and
/// fallback detail. A typed text payload wins over the text tail: the tail is
/// only a two-line preview for most tools (see `channel.rs`), while the payload
/// carries the full output.
fn split_entry(entry: &TranscriptEntry) -> (String, String, String) {
    let (summary, tail) = entry.text.split_once('\n').unwrap_or((&entry.text, ""));
    let (tool, args) = summary
        .split_once("  ")
        .map(|(name, args)| (name.to_string(), args.to_string()))
        .unwrap_or((summary.to_string(), String::new()));
    let detail = match entry.tool_payload.as_ref() {
        Some(ToolPayload::Text { detail }) => detail.clone(),
        _ => tail.to_string(),
    };
    (tool, args, detail)
}

/// Verb + primary argument shown before the status. The argument is clipped to
/// the header budget so a narrow terminal stays on one row.
fn summarize_tool(tool: &str, args: &str, budget: usize) -> String {
    let arg = |key: &str| tool_arg(args, key);
    let (verb, value) = match tool {
        "write" | "edit" => (title_case(tool), arg("path")),
        "read" => ("Read".to_string(), arg("path")),
        "bash" => (
            "Bash".to_string(),
            arg("command").map(|command| summarize_command(&command)),
        ),
        "web_search" => ("Search".to_string(), arg("query")),
        "web_fetch" => ("Fetch".to_string(), arg("url")),
        "execute" => (
            "Execute".to_string(),
            arg("code").map(|code| summarize_command(code.lines().next().unwrap_or_default())),
        ),
        "" => ("Tool".to_string(), None),
        _ => (tool.to_string(), Some(args.to_string())),
    };
    match value {
        Some(value) if !value.is_empty() => {
            let verb_len = verb.chars().count();
            let room = budget.saturating_sub(verb_len + 1);
            if room < 4 {
                return verb;
            }
            format!("{verb} {}", truncate(&value, room))
        }
        _ => verb,
    }
}

fn title_case(name: &str) -> String {
    let mut chars = name.chars();
    match chars.next() {
        None => String::new(),
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
    }
}

/// Present bash output as the command's result: drop the echoed `$ command`
/// prompt and the success exit marker (`[exit 0]`) that Hilo sends to the
/// model. Non-zero exit codes stay visible so failures explain themselves.
fn display_detail<'a>(tool: &str, detail: &'a str, status: ToolStatus) -> Vec<&'a str> {
    let mut lines: Vec<&str> = detail.lines().collect();
    if tool == "bash" {
        if lines.first().is_some_and(|line| line.starts_with("$ ")) {
            lines.remove(0);
        }
        if status == ToolStatus::Done {
            lines.retain(|line| line.trim() != "[exit 0]");
        }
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

/// Build the header row: summary, optional diff stats, status,
/// and a spinner while running. The row is fitted to `width` so it never wraps
/// onto a second terminal line: the status is measured first, the summary takes
/// the remainder, and a failure drops its error text (not its argument) when
/// the two compete for space.
#[allow(clippy::too_many_arguments)]
fn build_header(
    entry: &TranscriptEntry,
    nesting: Nesting,
    tool: &str,
    args: &str,
    status: ToolStatus,
    detail_lines: &[&str],
    elapsed: Option<std::time::Duration>,
    tick: usize,
    width: usize,
    bg: Color,
) -> Vec<Span<'static>> {
    let prefix_len = nesting.depth * 2;
    let stats = entry.diff_detail().and_then(change_stats);
    let stats_len = stats
        .as_ref()
        .map(|value| value.chars().count() + 2)
        .unwrap_or(0);
    let spinner_len = if status == ToolStatus::Running { 2 } else { 0 };
    let base = width.saturating_sub(prefix_len + stats_len + spinner_len);
    // Bash shows elapsed on the card's last line rather than in the header.
    let status_elapsed = if tool == "bash" { None } else { elapsed };
    let (full_status, status_color, _gutter_color) =
        status_label(tool, status, status_elapsed, detail_lines);
    // Keep the error text when it leaves room for the tool name; otherwise the
    // failure state and the argument win, and the output stays one expand away.
    let status_text = if status == ToolStatus::Failed
        && !full_status.is_empty()
        && full_status.chars().count() + 2 + 16 > base
    {
        bare_status(status).to_string()
    } else {
        full_status
    };
    let summary = summarize_tool(
        tool,
        args,
        base.saturating_sub(status_text.chars().count() + 2),
    );

    let mut spans = Vec::new();
    if nesting.depth > 0 {
        spans.push(Span::styled("│ ".repeat(nesting.depth), muted_on(bg)));
    }
    spans.push(Span::styled(
        summary,
        Style::default()
            .fg(theme::strong())
            .bg(bg)
            .add_modifier(Modifier::BOLD),
    ));
    if let Some(stats) = stats.as_deref() {
        spans.push(Span::styled(format!("  {stats}"), muted_on(bg)));
    }
    if !status_text.is_empty() {
        spans.push(Span::styled(
            format!("  {status_text}"),
            Style::default().fg(status_color).bg(bg),
        ));
    }
    if status == ToolStatus::Running {
        spans.push(Span::styled(
            format!(" {}", SPINNER[tick % SPINNER.len()]),
            Style::default().fg(theme::warning()).bg(bg),
        ));
    }
    spans
}

/// The status shown when there is no room for extra detail.
fn bare_status(status: ToolStatus) -> &'static str {
    match status {
        ToolStatus::PendingApproval => "needs approval",
        ToolStatus::Running => "running",
        ToolStatus::Done | ToolStatus::Failed => "",
        ToolStatus::Cancelled => "cancelled by user",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::state::{ToolPayload, ToolStatus};

    fn render(entry: &TranscriptEntry) -> String {
        render_at(entry, Nesting::ROOT, 80)
    }

    fn render_at(entry: &TranscriptEntry, nesting: Nesting, width: usize) -> String {
        let mut lines = Vec::new();
        append_nested(&mut lines, entry, 0, width, nesting);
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

    fn tool(name: &str, args: &str, status: ToolStatus, detail: &str) -> TranscriptEntry {
        let mut entry = TranscriptEntry::new(Speaker::Tool, format!("{name}  {args}\n{detail}"));
        entry.tool_status = Some(status);
        entry.tool_payload = Some(ToolPayload::Text {
            detail: detail.to_string(),
        });
        entry
    }

    #[test]
    fn bash_header_reads_as_a_command_and_output_stays_hidden_while_collapsed() {
        let mut entry = tool(
            "bash",
            r#"{"command":"printf hello"}"#,
            ToolStatus::Done,
            "$ printf hello\n[exit 0]\nhello",
        );
        entry.tool_elapsed = Some(std::time::Duration::from_millis(120));
        let collapsed = render(&entry);
        assert!(collapsed.contains("Bash printf hello"), "{collapsed}");
        assert!(!collapsed.contains("done"), "{collapsed}");
        assert!(collapsed.contains("  hello"), "{collapsed}");

        entry.expanded = true;
        let expanded = render(&entry);
        assert!(expanded.contains("  hello"), "{expanded}");
        assert!(!expanded.contains("$ printf hello"), "{expanded}");
        assert!(!expanded.contains("[exit 0]"), "{expanded}");
    }

    #[test]
    fn failure_keeps_the_exit_code_and_surfaces_the_error_line() {
        let mut entry = tool(
            "bash",
            r#"{"command":"false"}"#,
            ToolStatus::Failed,
            "$ false\n[exit 1]",
        );
        entry.expanded = true;
        let rendered = render(&entry);
        assert!(rendered.contains("Bash false"), "{rendered}");
        assert!(rendered.contains("[exit 1]"), "{rendered}");
        assert!(!rendered.contains("failed"), "{rendered}");
        assert!(!rendered.contains("$ false"), "{rendered}");

        // A failed bash card previews its output without a status word.
        let collapsed = tool(
            "bash",
            r#"{"command":"cargo test"}"#,
            ToolStatus::Failed,
            "$ cargo test\n[exit 101]\nthread 'main' panicked",
        );
        let rendered = render(&collapsed);
        assert!(!rendered.contains("failed"), "{rendered}");
        assert!(rendered.contains("panicked"), "{rendered}");
    }

    #[test]
    fn cancelled_running_and_pending_states_are_distinct() {
        let cancelled = tool(
            "bash",
            r#"{"command":"sleep 10"}"#,
            ToolStatus::Cancelled,
            "cancelled",
        );
        let rendered = render(&cancelled);
        assert!(rendered.contains("cancelled by user"), "{rendered}");
        assert!(!rendered.contains("failed"), "{rendered}");

        let running = tool("bash", r#"{"command":"sleep 10"}"#, ToolStatus::Running, "");
        assert!(render(&running).contains("running"), "{}", render(&running));

        let pending = tool(
            "bash",
            r#"{"command":"rm -rf x"}"#,
            ToolStatus::PendingApproval,
            "",
        );
        assert!(render(&pending).contains("needs approval"));
    }

    #[test]
    fn edit_and_write_cards_show_path_diff_stats_and_the_diff_when_expanded() {
        let diff = "--- a/src/app.rs\n+++ b/src/app.rs\n@@ -1 +1 @@\n-old\n+new\n+more";
        let mut edit = TranscriptEntry::new(
            Speaker::Tool,
            "edit  {\"path\":\"src/app.rs\"}\nReplaced 1 occurrence(s)",
        );
        edit.tool_status = Some(ToolStatus::Done);
        edit.tool_payload = Some(ToolPayload::Diff {
            path: Some("src/app.rs".into()),
            body: diff.into(),
        });
        let collapsed = render(&edit);
        assert!(collapsed.contains("Edit src/app.rs"), "{collapsed}");
        assert!(collapsed.contains("+2 −1"), "{collapsed}");
        assert!(!collapsed.contains("+new"), "{collapsed}");

        edit.expanded = true;
        let expanded = render(&edit);
        assert!(expanded.contains("+new"), "{expanded}");
        assert!(expanded.contains("+more"), "{expanded}");
    }

    #[test]
    fn search_and_fetch_use_human_summaries() {
        let search = tool(
            "web_search",
            r#"{"query":"ratatui"}"#,
            ToolStatus::Done,
            "3 results",
        );
        assert!(render(&search).contains("Search ratatui"));
        let fetch = tool(
            "web_fetch",
            r#"{"url":"https://example.com"}"#,
            ToolStatus::Done,
            "ok",
        );
        assert!(render(&fetch).contains("Fetch https://example.com"));
    }

    #[test]
    fn long_output_is_capped_with_a_labelled_expander_hint() {
        let detail = (1..=120)
            .map(|line| format!("line {line}"))
            .collect::<Vec<_>>()
            .join("\n");
        let mut entry = tool("read", r#"{"path":"big.txt"}"#, ToolStatus::Done, &detail);
        entry.expanded = true;
        let rendered = render(&entry);
        assert!(rendered.contains("line 80"), "{rendered}");
        assert!(!rendered.contains("line 81"), "{rendered}");
        assert!(rendered.contains("40 more lines"), "{rendered}");
    }

    #[test]
    fn hidden_children_emit_nothing() {
        let child = tool("read", r#"{"path":"a.txt"}"#, ToolStatus::Done, "hello");
        let mut lines = Vec::new();
        append_nested(
            &mut lines,
            &child,
            0,
            80,
            Nesting {
                depth: 1,
                visible: false,
            },
        );
        assert!(lines.is_empty());
    }

    #[test]
    fn nested_children_use_a_trunk_and_depth_indentation() {
        let child = tool("read", r#"{"path":"a.txt"}"#, ToolStatus::Done, "hello");
        let two = render_at(
            &child,
            Nesting {
                depth: 2,
                visible: true,
            },
            80,
        );
        assert!(two.starts_with("│ │ Read a.txt"), "{two}");
        let one = render_at(
            &child,
            Nesting {
                depth: 1,
                visible: true,
            },
            80,
        );
        assert!(one.starts_with("│ Read a.txt"), "{one}");
    }

    #[test]
    fn execute_summarizes_the_first_script_line() {
        let entry = tool(
            "execute",
            r#"{"code":"read(\"a.txt\");\nread(\"b.txt\")"}"#,
            ToolStatus::Running,
            "",
        );
        let rendered = render(&entry);
        assert!(rendered.contains("Execute read(\"a.txt\");"), "{rendered}");
    }

    #[test]
    fn bash_previews_four_lines_and_puts_elapsed_on_the_last_line() {
        let detail = (1..=6)
            .map(|n| format!("[exit 0]\n{n}"))
            .collect::<Vec<_>>()
            .join("\n");
        let mut entry = tool(
            "bash",
            r#"{"command":"seq 1 6"}"#,
            ToolStatus::Done,
            &format!("$ seq 1 6\n{detail}"),
        );
        entry.tool_elapsed = Some(std::time::Duration::from_millis(4300));
        let collapsed = render(&entry);
        let lines: Vec<&str> = collapsed.lines().collect();
        assert!(lines[0].contains("Bash seq 1 6"), "{collapsed}");
        assert!(!lines[0].contains("done"), "{collapsed}");
        assert!(
            !lines[0].contains("4.3s"),
            "elapsed should be on the last line, not the header: {}",
            lines[0]
        );
        assert!(
            !lines[0].contains("lines"),
            "bash headers have no line count: {}",
            lines[0]
        );
        assert!(lines.iter().any(|l| l.trim() == "1"), "{collapsed}");
        assert!(lines.iter().any(|l| l.trim() == "4"), "{collapsed}");
        assert!(!lines.iter().any(|l| l.trim() == "5"), "{collapsed}");
        assert!(collapsed.contains("2 more lines · expand"), "{collapsed}");
        assert_eq!(lines.last().unwrap().trim(), "4.3s", "{collapsed}");

        entry.expanded = true;
        let expanded = render(&entry);
        assert!(expanded.lines().any(|l| l.trim() == "6"), "{expanded}");
        assert_eq!(expanded.lines().last().unwrap().trim(), "4.3s");
    }

    #[test]
    fn tool_cards_paint_a_background_and_bash_uses_status_colors() {
        let done = tool("bash", r#"{"command":"true"}"#, ToolStatus::Done, "ok");
        let failed = tool("bash", r#"{"command":"false"}"#, ToolStatus::Failed, "no");
        let read = tool("read", r#"{"path":"a.txt"}"#, ToolStatus::Done, "hi");
        let render = |entry: &TranscriptEntry| {
            let mut lines = Vec::new();
            append(&mut lines, entry, 0, 80);
            lines
        };
        let done_lines = render(&done);
        assert_eq!(
            done_lines[0].spans[0].style.bg,
            Some(theme::tool_done_background())
        );
        let failed_lines = render(&failed);
        assert_eq!(
            failed_lines[0].spans[0].style.bg,
            Some(theme::tool_error_background())
        );
        let read_lines = render(&read);
        assert_eq!(
            read_lines[0].spans[0].style.bg,
            Some(theme::diff_background())
        );
        assert!(done_lines.iter().all(|line| {
            line.spans
                .iter()
                .all(|span| span.style.bg == Some(theme::tool_done_background()))
        }));
    }

    #[test]
    fn command_summary_stays_on_one_line() {
        assert_eq!(summarize_command("echo hi\necho bye"), "echo hi");
        assert_eq!(summarize_command("   "), "run command");
        let long = "x".repeat(90);
        assert!(summarize_command(&long).ends_with('…'));
    }
}

#[cfg(test)]
mod layout_tests {
    use super::*;
    use crate::tui::state::ToolStatus;

    fn entry() -> TranscriptEntry {
        let mut entry = TranscriptEntry::new(
            Speaker::Tool,
            "bash  {\"command\":\"cargo test --workspace --all-targets\"}\n$ cargo test",
        );
        entry.tool_status = Some(ToolStatus::Done);
        entry.tool_payload = Some(ToolPayload::Text {
            detail: "$ cargo test\nrunning 226 tests".into(),
        });
        entry
    }

    fn header_width(entry: &TranscriptEntry, width: usize) -> usize {
        let mut lines = Vec::new();
        append(&mut lines, entry, 0, width);
        lines[0]
            .spans
            .iter()
            .map(|s| s.content.chars().count())
            .sum()
    }

    #[test]
    fn the_header_always_fits_the_requested_width() {
        for width in [40usize, 60, 80, 120] {
            let rendered = header_width(&entry(), width);
            assert!(
                rendered <= width,
                "header must not exceed {width} columns, got {rendered}"
            );
        }
    }

    #[test]
    fn narrow_terminals_drop_the_right_aligned_elapsed_before_overflowing() {
        let mut model = entry();
        model.tool_elapsed = Some(std::time::Duration::from_secs(2));
        let wide = header_width(&model, 120);
        let narrow = header_width(&model, 40);
        assert!(narrow <= 40, "narrow header overflowed: {narrow}");
        assert!(
            wide >= narrow,
            "wide layout should not be shorter than narrow"
        );
    }

    #[test]
    fn failed_header_fits_40_columns_and_keeps_the_error_text_when_it_can() {
        let mut model = TranscriptEntry::new(
            Speaker::Tool,
            "bash  {\"command\":\"cargo test\"}\n$ cargo test",
        );
        model.tool_status = Some(ToolStatus::Failed);
        model.tool_payload = Some(ToolPayload::Text {
            detail: "$ cargo test\n[exit 101]\nthread 'main' panicked at src/lib.rs:1".into(),
        });

        let row = |width: usize| -> String {
            let mut lines = Vec::new();
            append(&mut lines, &model, 0, width);
            let text: String = lines[0].spans.iter().map(|s| s.content.as_ref()).collect();
            assert!(
                text.chars().count() <= width,
                "row must fit {width} columns: {text:?}"
            );
            text
        };

        // Narrow: the row fits and no failed status word is shown.
        let narrow = row(40);
        assert!(narrow.contains("Bash cargo test"), "{narrow}");
        assert!(!narrow.contains("failed"), "{narrow}");

        // The first error line is visible in the preview body without expanding.
        let mut lines = Vec::new();
        append(&mut lines, &model, 0, 100);
        let body: String = lines
            .iter()
            .flat_map(|line| line.spans.iter())
            .map(|span| span.content.as_ref())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(body.contains("panicked"), "{body}");
    }

    #[test]
    fn very_long_paths_wrap_rather_than_panicking() {
        let mut model = TranscriptEntry::new(
            Speaker::Tool,
            format!("read  {{\"path\":\"{}\"}}", "a/".repeat(80)),
        );
        model.tool_status = Some(ToolStatus::Done);
        let mut lines = Vec::new();
        append(&mut lines, &model, 0, 40);
        assert!(!lines.is_empty());
        let total: usize = lines[0]
            .spans
            .iter()
            .map(|span| span.content.chars().count())
            .sum();
        assert!(total <= 40, "expected wrapping-aware layout, got {total}");
    }
}
