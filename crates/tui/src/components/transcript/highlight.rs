//! Search-hit highlighting over transcript spans and visible lines.

use ratatui::{style::Modifier, text::Span};

#[cfg(test)]
use super::geometry::Composed;
use crate::theme;
#[cfg(test)]
use crate::tui::state::TuiState;

/// Paint case-insensitive search hits over a flattened composition. Used by
/// transcript tests; the live path highlights only visible lines.
#[cfg(test)]
pub(super) fn highlight_search(composed: &mut Composed, state: &TuiState) {
    let query = state.search_query.trim();
    if query.is_empty() {
        return;
    }
    let current = state.search_matches.get(state.search_match_index).copied();
    for (line, owner) in composed.lines.iter_mut().zip(composed.owners.iter()) {
        let Some(index) = *owner else {
            continue;
        };
        if state.search_matches.binary_search(&index).is_err() {
            continue;
        }
        line.spans = highlight_spans(
            std::mem::take(&mut line.spans),
            query,
            current == Some(index),
        );
    }
}

pub(super) fn highlight_spans(
    spans: Vec<Span<'static>>,
    query: &str,
    current: bool,
) -> Vec<Span<'static>> {
    let mut out = Vec::new();
    for span in spans {
        let style = span.style;
        let content = span.content.into_owned();
        let ranges = match_ranges(&content, query);
        if ranges.is_empty() {
            out.push(Span::styled(content, style));
            continue;
        }
        let hit_style = style
            .fg(theme::on_accent())
            .bg(if current {
                theme::accent()
            } else {
                theme::warning()
            })
            .add_modifier(Modifier::BOLD);
        let mut cursor = 0;
        for (start, end) in ranges {
            if cursor < start {
                out.push(Span::styled(content[cursor..start].to_string(), style));
            }
            out.push(Span::styled(content[start..end].to_string(), hit_style));
            cursor = end;
        }
        if cursor < content.len() {
            out.push(Span::styled(content[cursor..].to_string(), style));
        }
    }
    out
}

/// Case-insensitive match byte ranges, using per-character lowercase folding.
pub(super) fn match_ranges(text: &str, query: &str) -> Vec<(usize, usize)> {
    let needle: Vec<String> = query
        .chars()
        .map(|character| character.to_lowercase().collect())
        .collect();
    if needle.is_empty() {
        return Vec::new();
    }
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let mut ranges = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let mut matched = 0;
        let mut j = i;
        while matched < needle.len() && j < chars.len() {
            let lower: String = chars[j].1.to_lowercase().collect();
            if lower == needle[matched] {
                matched += 1;
                j += 1;
            } else {
                break;
            }
        }
        if matched == needle.len() {
            let start = chars[i].0;
            let end = chars.get(j).map(|(byte, _)| *byte).unwrap_or(text.len());
            ranges.push((start, end));
            i = j;
        } else {
            i += 1;
        }
    }
    ranges
}
