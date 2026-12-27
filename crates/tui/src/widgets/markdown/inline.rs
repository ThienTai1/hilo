//! Inline Markdown spans, headings, lists, quotes, rules, and links.

use crate::theme;
use ratatui::{
    style::{Modifier, Style},
    text::{Line, Span},
};

pub(super) fn render_line(raw: &str, base: Style) -> Line<'static> {
    let trimmed = raw.trim_start();

    if trimmed.is_empty() {
        return Line::from("");
    }

    if let Some(line) = heading(trimmed, base) {
        return line;
    }

    if is_horizontal_rule(trimmed) {
        return Line::from(Span::styled(
            "────────────────────",
            Style::default().fg(theme::muted()),
        ));
    }

    if let Some(rest) = trimmed.strip_prefix('>') {
        let rest = rest.strip_prefix(' ').unwrap_or(rest);
        let mut spans = vec![Span::styled("│ ", Style::default().fg(theme::muted()))];
        spans.extend(inline_spans(
            rest,
            base.fg(theme::muted()).add_modifier(Modifier::ITALIC),
        ));
        return Line::from(spans);
    }

    if let Some((prefix, rest)) = list_item(trimmed) {
        let mut spans = vec![Span::styled(
            prefix,
            Style::default()
                .fg(theme::accent())
                .add_modifier(Modifier::BOLD),
        )];
        spans.extend(inline_spans(rest, base));
        return Line::from(spans);
    }

    Line::from(inline_spans(raw, base))
}

fn heading(text: &str, base: Style) -> Option<Line<'static>> {
    let hashes = text
        .chars()
        .take_while(|character| *character == '#')
        .count();
    if !(1..=6).contains(&hashes) || text.chars().nth(hashes) != Some(' ') {
        return None;
    }
    let rest = text[hashes + 1..].trim();
    if rest.is_empty() {
        return None;
    }
    let style = base.fg(theme::accent()).add_modifier(Modifier::BOLD);
    Some(Line::from(Span::styled(rest.to_string(), style)))
}

fn is_horizontal_rule(text: &str) -> bool {
    let compact: String = text.chars().filter(|character| *character != ' ').collect();
    compact.len() >= 3
        && (compact.chars().all(|character| character == '-')
            || compact.chars().all(|character| character == '*')
            || compact.chars().all(|character| character == '_'))
}

fn list_item(text: &str) -> Option<(String, &str)> {
    for marker in ["- ", "* ", "+ "] {
        if let Some(rest) = text.strip_prefix(marker) {
            let rest = rest.trim_start();
            if let Some(task) = rest.strip_prefix("[ ] ") {
                return Some(("☐ ".to_string(), task));
            }
            if let Some(task) = rest
                .strip_prefix("[x] ")
                .or_else(|| rest.strip_prefix("[X] "))
            {
                return Some(("☑ ".to_string(), task));
            }
            return Some(("• ".to_string(), rest));
        }
    }

    let digits = text
        .chars()
        .take_while(|character| character.is_ascii_digit())
        .count();
    if digits > 0 {
        let rest = &text[digits..];
        if let Some(rest) = rest.strip_prefix(". ").or_else(|| rest.strip_prefix(") ")) {
            let number = &text[..digits];
            return Some((format!("{number}. "), rest));
        }
    }

    None
}

pub(super) fn inline_spans(text: &str, base: Style) -> Vec<Span<'static>> {
    let characters: Vec<char> = text.chars().collect();
    let mut spans = Vec::new();
    let mut buffer = String::new();
    let mut index = 0;

    while index < characters.len() {
        match characters[index] {
            '`' => {
                if let Some(end) = find_char(&characters, index + 1, '`') {
                    flush(&mut buffer, &mut spans, base);
                    let code: String = characters[index + 1..end].iter().collect();
                    spans.push(Span::styled(code, inline_code_style()));
                    index = end + 1;
                } else {
                    buffer.push('`');
                    index += 1;
                }
            }
            '*' if characters.get(index + 1) == Some(&'*') => {
                if let Some(end) = find_pair(&characters, index + 2, '*', '*') {
                    flush(&mut buffer, &mut spans, base);
                    let content: String = characters[index + 2..end].iter().collect();
                    spans.push(Span::styled(content, base.add_modifier(Modifier::BOLD)));
                    index = end + 2;
                } else {
                    buffer.push('*');
                    index += 1;
                }
            }
            marker @ ('*' | '_') => {
                if let Some(end) = find_char(&characters, index + 1, marker) {
                    flush(&mut buffer, &mut spans, base);
                    let content: String = characters[index + 1..end].iter().collect();
                    spans.push(Span::styled(content, base.add_modifier(Modifier::ITALIC)));
                    index = end + 1;
                } else {
                    buffer.push(marker);
                    index += 1;
                }
            }
            '~' if characters.get(index + 1) == Some(&'~') => {
                if let Some(end) = find_pair(&characters, index + 2, '~', '~') {
                    flush(&mut buffer, &mut spans, base);
                    let content: String = characters[index + 2..end].iter().collect();
                    spans.push(Span::styled(
                        content,
                        base.add_modifier(Modifier::CROSSED_OUT),
                    ));
                    index = end + 2;
                } else {
                    buffer.push('~');
                    index += 1;
                }
            }
            '[' => {
                if let Some((label, url, next)) = parse_link(&characters, index) {
                    flush(&mut buffer, &mut spans, base);
                    spans.push(Span::styled(
                        label,
                        base.fg(theme::link()).add_modifier(Modifier::UNDERLINED),
                    ));
                    spans.push(Span::styled(format!(" ({url})"), base.fg(theme::muted())));
                    index = next;
                } else {
                    buffer.push('[');
                    index += 1;
                }
            }
            character => {
                buffer.push(character);
                index += 1;
            }
        }
    }

    flush(&mut buffer, &mut spans, base);
    if spans.is_empty() {
        spans.push(Span::styled(String::new(), base));
    }
    spans
}

fn parse_link(characters: &[char], start: usize) -> Option<(String, String, usize)> {
    let close = find_char(characters, start + 1, ']')?;
    if characters.get(close + 1) != Some(&'(') {
        return None;
    }
    let url_end = find_char(characters, close + 2, ')')?;
    let label: String = characters[start + 1..close].iter().collect();
    let url: String = characters[close + 2..url_end].iter().collect();
    Some((label, url, url_end + 1))
}

fn find_char(characters: &[char], start: usize, needle: char) -> Option<usize> {
    characters[start..]
        .iter()
        .position(|character| *character == needle)
        .map(|offset| start + offset)
}

fn find_pair(characters: &[char], start: usize, first: char, second: char) -> Option<usize> {
    let mut index = start;
    while index + 1 < characters.len() {
        if characters[index] == first && characters[index + 1] == second {
            return Some(index);
        }
        index += 1;
    }
    None
}

pub(super) fn flush(buffer: &mut String, spans: &mut Vec<Span<'static>>, style: Style) {
    if !buffer.is_empty() {
        spans.push(Span::styled(std::mem::take(buffer), style));
    }
}

fn inline_code_style() -> Style {
    Style::default()
        .fg(theme::warning())
        .add_modifier(Modifier::BOLD)
}
