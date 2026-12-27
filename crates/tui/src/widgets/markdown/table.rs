//! Pipe table parsing, alignment, sizing, and rendering.

use crate::theme;
use ratatui::{
    style::{Modifier, Style},
    text::{Line, Span},
};

use super::inline::inline_spans;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Alignment {
    Left,
    Center,
    Right,
}

pub(super) fn is_table_row(raw: &str) -> bool {
    let trimmed = raw.trim();
    trimmed.starts_with('|') && trimmed.contains('|')
}

fn split_table_cells(raw: &str) -> Vec<String> {
    let trimmed = raw.trim();
    let inner = trimmed
        .strip_prefix('|')
        .unwrap_or(trimmed)
        .strip_suffix('|')
        .unwrap_or(trimmed.strip_prefix('|').unwrap_or(trimmed));
    inner
        .split('|')
        .map(|cell| cell.trim().to_string())
        .collect()
}

fn parse_separator_cells(raw: &str) -> Option<Vec<Alignment>> {
    if !is_table_row(raw) {
        return None;
    }
    let cells = split_table_cells(raw);
    if cells.is_empty() {
        return None;
    }
    let mut alignments = Vec::with_capacity(cells.len());
    for cell in cells {
        let compact: String = cell.chars().filter(|c| !c.is_whitespace()).collect();
        if compact.len() < 3
            || !compact.chars().all(|c| c == '-' || c == ':')
            || !compact.contains('-')
        {
            return None;
        }
        let left = compact.starts_with(':');
        let right = compact.ends_with(':');
        alignments.push(match (left, right) {
            (true, true) => Alignment::Center,
            (false, true) => Alignment::Right,
            _ => Alignment::Left,
        });
    }
    Some(alignments)
}

pub(super) fn render_table(raw_lines: &[&str], base: Style) -> Option<(Vec<Line<'static>>, usize)> {
    if raw_lines.len() < 2 {
        return None;
    }
    let alignments = parse_separator_cells(raw_lines[1])?;
    let header_cells = split_table_cells(raw_lines[0]);
    let columns = header_cells.len().max(alignments.len()).min(12);
    if columns == 0 {
        return None;
    }
    let mut rows: Vec<Vec<String>> = vec![pad_cells(header_cells, columns)];
    let mut consumed = 2;
    while consumed < raw_lines.len() && is_table_row(raw_lines[consumed]) {
        let trimmed = raw_lines[consumed].trim();
        if parse_separator_cells(trimmed).is_some() {
            break;
        }
        rows.push(pad_cells(split_table_cells(raw_lines[consumed]), columns));
        consumed += 1;
    }
    let alignments = pad_alignments(alignments, columns);

    // Render cells once so widths match what is actually drawn.
    let header_style = base.fg(theme::accent()).add_modifier(Modifier::BOLD);
    let header_spans: Vec<Vec<Span<'static>>> = rows[0]
        .iter()
        .map(|cell| inline_spans(cell, header_style))
        .collect();
    let body_spans: Vec<Vec<Vec<Span<'static>>>> = rows[1..]
        .iter()
        .map(|row| row.iter().map(|cell| inline_spans(cell, base)).collect())
        .collect();

    const MAX_COLUMN_WIDTH: usize = 36;
    let mut widths = vec![1usize; columns];
    for (column, spans) in header_spans.iter().enumerate() {
        widths[column] = widths[column].max(spans_width(spans).min(MAX_COLUMN_WIDTH));
    }
    for row in &body_spans {
        for (column, spans) in row.iter().enumerate() {
            widths[column] = widths[column].max(spans_width(spans).min(MAX_COLUMN_WIDTH));
        }
    }

    let border_style = Style::default().fg(theme::muted());
    let mut lines = Vec::with_capacity(rows.len() + 3);
    lines.push(table_rule('┌', '┬', '┐', &widths, border_style));
    lines.push(table_row(
        &header_spans,
        &widths,
        &alignments,
        row_style_for(header_style),
        border_style,
    ));
    lines.push(table_rule('├', '┼', '┤', &widths, border_style));
    for row in &body_spans {
        lines.push(table_row(
            row,
            &widths,
            &alignments,
            row_style_for(base),
            border_style,
        ));
    }
    lines.push(table_rule('└', '┴', '┘', &widths, border_style));
    Some((lines, consumed))
}

/// Style used for padding and fills within a table row.
fn row_style_for(style: Style) -> Style {
    style
}

fn pad_cells(mut cells: Vec<String>, columns: usize) -> Vec<String> {
    cells.resize(columns, String::new());
    cells.truncate(columns);
    cells
}

fn pad_alignments(mut alignments: Vec<Alignment>, columns: usize) -> Vec<Alignment> {
    alignments.resize(columns, Alignment::Left);
    alignments.truncate(columns);
    alignments
}

fn spans_width(spans: &[Span<'static>]) -> usize {
    spans.iter().map(|span| span.content.chars().count()).sum()
}

fn table_rule(
    left: char,
    middle: char,
    right: char,
    widths: &[usize],
    style: Style,
) -> Line<'static> {
    let mut text = String::new();
    text.push(left);
    for (index, width) in widths.iter().enumerate() {
        if index > 0 {
            text.push(middle);
        }
        text.push_str(&"─".repeat(width + 2));
    }
    text.push(right);
    Line::from(Span::styled(text, style))
}

fn table_row(
    cells: &[Vec<Span<'static>>],
    widths: &[usize],
    alignments: &[Alignment],
    cell_style: Style,
    border_style: Style,
) -> Line<'static> {
    let mut spans = Vec::new();
    for (column, width) in widths.iter().enumerate() {
        spans.push(Span::styled(
            if column == 0 { "│ " } else { " │ " },
            border_style,
        ));
        let cell = cells.get(column).map(Vec::as_slice).unwrap_or(&[]);
        let mut cell_spans = cell.to_vec();
        let width_used = spans_width(&cell_spans);
        if width_used > *width {
            cell_spans = truncate_spans(&cell_spans, *width);
        }
        let used = spans_width(&cell_spans).min(*width);
        let padding = width.saturating_sub(used);
        let (before, after) = match alignments.get(column).copied().unwrap_or(Alignment::Left) {
            Alignment::Left => (0, padding),
            Alignment::Right => (padding, 0),
            Alignment::Center => (padding / 2, padding - padding / 2),
        };
        if before > 0 {
            spans.push(Span::styled(" ".repeat(before), cell_style));
        }
        spans.extend(cell_spans);
        if after > 0 {
            spans.push(Span::styled(" ".repeat(after), cell_style));
        }
    }
    spans.push(Span::styled(" │", border_style));
    Line::from(spans)
}

fn truncate_spans(spans: &[Span<'static>], width: usize) -> Vec<Span<'static>> {
    if width == 0 {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut remaining = width;
    for span in spans {
        if remaining == 0 {
            break;
        }
        let length = span.content.chars().count();
        if length <= remaining {
            out.push(span.clone());
            remaining -= length;
        } else {
            let mut text: String = span
                .content
                .chars()
                .take(remaining.saturating_sub(1))
                .collect();
            if remaining > 0 {
                text.push('…');
            }
            out.push(Span::styled(text, span.style));
            remaining = 0;
        }
    }
    out
}
