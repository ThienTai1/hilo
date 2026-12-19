use super::super::state::{Speaker, TranscriptEntry, TuiState};
use crate::theme;
use crate::tui::{
    components::tool_card,
    widgets::{markdown, scrollable},
};
use ratatui::{
    Frame,
    layout::Rect,
    style::{Color, Modifier, Style},
    text::{Line, Span},
};

pub(crate) fn transcript(f: &mut Frame, area: Rect, state: &TuiState) {
    let mut lines = Vec::new();
    for (index, entry) in state.entries.iter().enumerate() {
        if index > 0 {
            lines.push(Line::from(""));
        }
        append_entry(
            &mut lines,
            entry,
            state.tick,
            area.width.saturating_sub(1) as usize,
        );
    }
    if state.show_reasoning && !state.reasoning.is_empty() {
        append_entry(
            &mut lines,
            &TranscriptEntry::new(Speaker::Reasoning, state.reasoning.clone()),
            state.tick,
            area.width.saturating_sub(1) as usize,
        );
    }
    if !state.streaming.is_empty() {
        append_entry(
            &mut lines,
            &TranscriptEntry::new(Speaker::Assistant, state.streaming.clone()),
            state.tick,
            area.width.saturating_sub(1) as usize,
        );
    }
    if lines.is_empty() {
        lines.extend([
            Line::from(""),
            Line::from(Span::styled(
                " Ask about this project, make a change, or run a check.",
                Style::default().fg(theme::body()),
            )),
            Line::from(""),
            Line::from(Span::styled(
                "[Context]",
                Style::default().fg(theme::warning()),
            )),
        ]);
        if state.context_files.is_empty() {
            lines.push(Line::from(Span::styled(
                "  No project instruction files loaded",
                Style::default().fg(theme::muted()),
            )));
        } else {
            lines.extend(state.context_files.iter().map(|file| {
                Line::from(Span::styled(
                    format!("  {file}"),
                    Style::default().fg(theme::muted()),
                ))
            }));
        }
    }
    scrollable::render(f, area, lines, state.scroll_from_bottom);
}

fn append_entry(
    lines: &mut Vec<Line<'static>>,
    entry: &TranscriptEntry,
    tick: usize,
    width: usize,
) {
    if entry.speaker == Speaker::Tool {
        tool_card::append(lines, entry, tick, width);
        return;
    }
    let (label, color) = match entry.speaker {
        Speaker::User => ("", theme::accent()),
        Speaker::Assistant => ("", theme::assistant()),
        Speaker::Reasoning => ("", theme::muted()),
        Speaker::System => ("info", theme::muted()),
        Speaker::Error => ("error", theme::error()),
        Speaker::Tool => unreachable!(),
    };
    if entry.speaker == Speaker::Reasoning {
        let (summary, detail) = entry.text.split_once('\n').unwrap_or((&entry.text, ""));
        let marker = if entry.expanded { "▾" } else { "▸" };
        lines.push(Line::from(vec![
            Span::styled(format!(" {marker} "), Style::default().fg(color)),
            Span::styled(
                summary.to_owned(),
                Style::default().fg(color).add_modifier(Modifier::BOLD),
            ),
        ]));
        if entry.expanded && !detail.is_empty() {
            lines.extend(detail.lines().map(|line| {
                Line::from(Span::styled(
                    format!("    {line}"),
                    Style::default().fg(theme::body()),
                ))
            }));
        }
        return;
    }
    for (index, text) in entry.text.lines().enumerate() {
        let prefix = if index == 0 {
            format!("  {label:<5} ")
        } else {
            "         ".into()
        };
        if entry.speaker == Speaker::Assistant {
            lines.extend(markdown::render(text, Style::default().fg(theme::body())));
        } else if entry.speaker == Speaker::User {
            let content = format!(" {text} ");
            let padded = format!(
                "{content}{}",
                " ".repeat(width.saturating_sub(content.chars().count()))
            );
            lines.push(Line::from(Span::styled(
                padded,
                Style::default().fg(Color::White).bg(Color::Rgb(45, 55, 64)),
            )));
        } else {
            lines.push(Line::from(vec![
                Span::styled(
                    prefix,
                    Style::default().fg(color).add_modifier(Modifier::BOLD),
                ),
                Span::styled(text.to_owned(), Style::default().fg(Color::White)),
            ]));
        }
    }
}
