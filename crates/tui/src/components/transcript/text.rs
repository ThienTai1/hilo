//! Text, divider, and tool-entry line composition.

use ratatui::{
    style::{Modifier, Style},
    text::{Line, Span},
};

use crate::theme;
use crate::tui::components::tool_card;
use crate::tui::state::{Speaker, TranscriptEntry};
use crate::tui::widgets::markdown;

pub(super) fn append_entry(
    lines: &mut Vec<Line<'static>>,
    entry: &TranscriptEntry,
    tick: usize,
    width: usize,
) {
    if entry.speaker == Speaker::Tool {
        tool_card::append(lines, entry, tick, width);
        return;
    }
    append_text(lines, entry.speaker, &entry.text, entry.expanded, width);
}

pub(super) fn append_text(
    lines: &mut Vec<Line<'static>>,
    speaker: Speaker,
    text: &str,
    expanded: bool,
    width: usize,
) {
    if speaker == Speaker::Divider {
        let label = format!(" {} ", text.trim());
        let label_width = label.chars().count();
        let target = width.max(label_width + 2);
        let remaining = target - label_width;
        let left = remaining / 2;
        let right = remaining - left;
        lines.push(Line::from(vec![
            Span::styled("─".repeat(left), Style::default().fg(theme::muted())),
            Span::styled(
                label,
                Style::default()
                    .fg(theme::muted())
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled("─".repeat(right), Style::default().fg(theme::muted())),
        ]));
        return;
    }
    let (label, color) = match speaker {
        Speaker::User => ("", theme::accent()),
        Speaker::Assistant => ("", theme::assistant()),
        Speaker::Reasoning => ("", theme::muted()),
        Speaker::System => ("info", theme::muted()),
        Speaker::Error => ("error", theme::error()),
        Speaker::Divider | Speaker::Tool => unreachable!(),
    };
    if speaker == Speaker::Reasoning {
        let (summary, detail) = text.split_once('\n').unwrap_or((text, ""));
        let marker = if expanded { "▾" } else { "▸" };
        lines.push(Line::from(Span::styled(
            format!(" {marker} {summary}"),
            Style::default()
                .fg(theme::strong())
                .bg(theme::reasoning_background())
                .add_modifier(Modifier::BOLD),
        )));
        if expanded && !detail.is_empty() {
            lines.extend(detail.lines().map(|line| {
                Line::from(Span::styled(
                    format!("    {line}"),
                    Style::default()
                        .fg(theme::strong())
                        .bg(theme::reasoning_background()),
                ))
            }));
        }
        return;
    }
    if speaker == Speaker::Assistant {
        let lines_in_text: Vec<&str> = text.lines().collect();
        if !lines_in_text.is_empty() {
            lines.extend(markdown::render(
                &lines_in_text.join("\n"),
                Style::default().fg(theme::body()),
            ));
        }
        return;
    }
    for (index, line_text) in text.lines().enumerate() {
        let prefix = if index == 0 {
            format!("  {label:<5} ")
        } else {
            "         ".into()
        };
        if speaker == Speaker::User {
            lines.push(Line::from(Span::styled(
                format!(" {line_text} "),
                Style::default()
                    .fg(theme::strong())
                    .bg(theme::user_background()),
            )));
        } else {
            lines.push(Line::from(vec![
                Span::styled(
                    prefix,
                    Style::default().fg(color).add_modifier(Modifier::BOLD),
                ),
                Span::styled(line_text.to_owned(), Style::default().fg(theme::strong())),
            ]));
        }
    }
}
