use crate::theme;
use ratatui::{
    style::{Modifier, Style},
    text::{Line, Span},
};

use highlight::{Language, render_code_line};
use inline::render_line;
use table::{is_table_row, render_table};

/// Render a small, safe subset of Markdown into styled terminal lines.
///
/// Supported: fenced code blocks with lightweight syntax highlighting,
/// pipe tables with alignment, headings, bullet/numbered/task lists,
/// blockquotes, horizontal rules, inline code, bold, italic, strikethrough,
/// and links. Unknown markup is left as literal text.
pub fn render(text: &str, base: Style) -> Vec<Line<'static>> {
    let raw_lines: Vec<&str> = text.split('\n').collect();
    let mut lines = Vec::new();
    let mut index = 0;
    while index < raw_lines.len() {
        let raw = raw_lines[index];
        let trimmed = raw.trim_start();
        if let Some(fence) = trimmed.strip_prefix("```") {
            let language = fence.trim();
            if !language.is_empty() {
                lines.push(Line::from(Span::styled(
                    format!("  {language}"),
                    Style::default()
                        .fg(theme::muted())
                        .add_modifier(Modifier::ITALIC),
                )));
            }
            let lang = Language::from_tag(language);
            index += 1;
            while index < raw_lines.len() {
                let code_raw = raw_lines[index];
                if code_raw.trim_start().starts_with("```") {
                    index += 1;
                    break;
                }
                lines.push(render_code_line(code_raw, lang));
                index += 1;
            }
            continue;
        }
        if is_table_row(raw)
            && let Some((table_lines, consumed)) = render_table(&raw_lines[index..], base)
        {
            lines.extend(table_lines);
            index += consumed;
            continue;
        }
        lines.push(render_line(raw, base));
        index += 1;
    }

    if lines.is_empty() {
        lines.push(Line::from(""));
    }
    lines
}

mod highlight;
mod inline;
mod table;

#[cfg(test)]
mod tests;
