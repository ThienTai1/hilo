use crate::theme;
use ratatui::{
    style::{Modifier, Style},
    text::{Line, Span},
};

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

fn render_line(raw: &str, base: Style) -> Line<'static> {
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

fn inline_spans(text: &str, base: Style) -> Vec<Span<'static>> {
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

fn flush(buffer: &mut String, spans: &mut Vec<Span<'static>>, style: Style) {
    if !buffer.is_empty() {
        spans.push(Span::styled(std::mem::take(buffer), style));
    }
}

fn inline_code_style() -> Style {
    Style::default()
        .fg(theme::warning())
        .add_modifier(Modifier::BOLD)
}

fn code_style() -> Style {
    Style::default()
        .fg(theme::code())
        .bg(theme::code_background())
}

// ---------------------------------------------------------------------------
// Fenced code highlighting
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Language {
    Rust,
    Python,
    JavaScript,
    Json,
    Toml,
    Shell,
    Go,
    C,
    Sql,
    Generic,
}

impl Language {
    fn from_tag(tag: &str) -> Self {
        let tag = tag
            .split_whitespace()
            .next()
            .unwrap_or_default()
            .to_ascii_lowercase();
        match tag.as_str() {
            "rust" | "rs" => Language::Rust,
            "python" | "py" => Language::Python,
            "js" | "javascript" | "jsx" | "ts" | "typescript" | "tsx" => Language::JavaScript,
            "json" | "jsonc" => Language::Json,
            "toml" => Language::Toml,
            "bash" | "sh" | "shell" | "zsh" | "fish" => Language::Shell,
            "go" | "golang" => Language::Go,
            "c" | "h" | "cc" | "cpp" | "c++" | "cxx" | "hpp" => Language::C,
            "sql" => Language::Sql,
            _ => Language::Generic,
        }
    }

    fn comment_style(self) -> CommentStyle {
        match self {
            Language::Rust | Language::JavaScript | Language::Go | Language::C => {
                CommentStyle::SlashAndBlock
            }
            Language::Python | Language::Shell | Language::Toml => CommentStyle::Hash,
            Language::Sql => CommentStyle::DashDash,
            Language::Json | Language::Generic => CommentStyle::None,
        }
    }

    fn keywords(self) -> &'static [&'static str] {
        match self {
            Language::Rust => &[
                "as", "async", "await", "break", "const", "continue", "crate", "dyn", "else",
                "enum", "extern", "false", "fn", "for", "if", "impl", "in", "let", "loop", "match",
                "mod", "move", "mut", "pub", "ref", "return", "self", "Self", "static", "struct",
                "super", "trait", "true", "type", "unsafe", "use", "where", "while", "Some",
                "None", "Ok", "Err",
            ],
            Language::Python => &[
                "False", "None", "True", "and", "as", "assert", "async", "await", "break", "class",
                "continue", "def", "del", "elif", "else", "except", "finally", "for", "from",
                "global", "if", "import", "in", "is", "lambda", "nonlocal", "not", "or", "pass",
                "raise", "return", "self", "try", "while", "with", "yield",
            ],
            Language::JavaScript => &[
                "async",
                "await",
                "break",
                "case",
                "catch",
                "class",
                "const",
                "continue",
                "default",
                "delete",
                "do",
                "else",
                "enum",
                "export",
                "extends",
                "false",
                "finally",
                "for",
                "from",
                "function",
                "if",
                "implements",
                "import",
                "in",
                "instanceof",
                "interface",
                "let",
                "new",
                "null",
                "of",
                "private",
                "protected",
                "public",
                "readonly",
                "return",
                "static",
                "super",
                "switch",
                "this",
                "throw",
                "true",
                "try",
                "type",
                "typeof",
                "undefined",
                "var",
                "void",
                "while",
                "yield",
            ],
            Language::Json => &["true", "false", "null"],
            Language::Toml => &["true", "false"],
            Language::Shell => &[
                "case", "do", "done", "elif", "else", "esac", "export", "fi", "for", "function",
                "if", "in", "local", "readonly", "return", "then", "until", "while",
            ],
            Language::Go => &[
                "break",
                "case",
                "chan",
                "const",
                "continue",
                "default",
                "defer",
                "else",
                "fallthrough",
                "false",
                "for",
                "func",
                "go",
                "goto",
                "if",
                "import",
                "interface",
                "map",
                "nil",
                "package",
                "range",
                "return",
                "select",
                "struct",
                "switch",
                "true",
                "type",
                "var",
            ],
            Language::C => &[
                "auto", "break", "case", "char", "const", "continue", "default", "do", "double",
                "else", "enum", "extern", "false", "float", "for", "goto", "if", "inline", "int",
                "long", "nullptr", "register", "restrict", "return", "short", "signed", "sizeof",
                "static", "struct", "switch", "true", "typedef", "union", "unsigned", "void",
                "volatile", "while",
            ],
            Language::Sql => &[
                "all", "alter", "and", "as", "asc", "between", "by", "case", "create", "delete",
                "desc", "distinct", "drop", "else", "end", "false", "from", "group", "having",
                "index", "inner", "insert", "into", "is", "join", "key", "left", "like", "limit",
                "not", "null", "on", "or", "order", "outer", "primary", "right", "select", "set",
                "table", "then", "true", "union", "update", "values", "when", "where",
            ],
            Language::Generic => &[],
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CommentStyle {
    SlashAndBlock,
    Hash,
    DashDash,
    None,
}

fn render_code_line(raw: &str, language: Language) -> Line<'static> {
    let plain_style = code_style();
    let keyword_style = code_style()
        .fg(theme::warning())
        .add_modifier(Modifier::BOLD);
    let string_style = code_style().fg(theme::assistant());
    let comment_style = code_style()
        .fg(theme::muted())
        .add_modifier(Modifier::ITALIC);
    let number_style = code_style().fg(theme::link());
    let function_style = code_style().fg(theme::accent());

    let chars: Vec<char> = raw.chars().collect();
    let mut spans: Vec<Span<'static>> = Vec::new();
    let mut buffer = String::from("  ");
    let mut index = 0;

    while index < chars.len() {
        let character = chars[index];
        let next = chars.get(index + 1).copied();

        // Comments.
        let comment_start = match language.comment_style() {
            CommentStyle::SlashAndBlock => {
                (character == '/' && next == Some('/'))
                    || (character == '/'
                        && next == Some('*')
                        && matching_block_end(&chars, index).is_some())
            }
            CommentStyle::Hash => character == '#',
            CommentStyle::DashDash => character == '-' && next == Some('-'),
            CommentStyle::None => false,
        };
        if comment_start {
            let end = if character == '/' && next == Some('*') {
                matching_block_end(&chars, index).map(|close| close + 2)
            } else {
                None
            }
            .unwrap_or(chars.len());
            flush(&mut buffer, &mut spans, plain_style);
            let comment: String = chars[index..end].iter().collect();
            spans.push(Span::styled(comment, comment_style));
            index = end;
            continue;
        }

        // Strings.
        if matches!(character, '"' | '\'' | '`')
            && !is_lifetime_apostrophe(&chars, index, language)
            && let Some(close) = matching_quote(&chars, index, character)
        {
            flush(&mut buffer, &mut spans, plain_style);
            let string: String = chars[index..=close].iter().collect();
            spans.push(Span::styled(string, string_style));
            index = close + 1;
            continue;
        }

        // Numbers.
        if character.is_ascii_digit() && (index == 0 || !is_ident_char(chars[index - 1])) {
            flush(&mut buffer, &mut spans, plain_style);
            let mut end = index + 1;
            while end < chars.len()
                && (chars[end].is_ascii_alphanumeric() || matches!(chars[end], '.' | '_' | '\''))
            {
                end += 1;
            }
            let number: String = chars[index..end].iter().collect();
            spans.push(Span::styled(number, number_style));
            index = end;
            continue;
        }

        // Identifiers, keywords, and function calls.
        if is_ident_start(character) {
            let mut end = index + 1;
            while end < chars.len() && is_ident_char(chars[end]) {
                end += 1;
            }
            let word: String = chars[index..end].iter().collect();
            let style = if language.keywords().contains(&word.as_str()) {
                Some(keyword_style)
            } else if chars
                .get(end..)
                .and_then(|rest| rest.iter().find(|c| !c.is_whitespace()))
                == Some(&'(')
            {
                Some(function_style)
            } else {
                None
            };
            if let Some(style) = style {
                flush(&mut buffer, &mut spans, plain_style);
                spans.push(Span::styled(word, style));
            } else {
                buffer.push_str(&word);
            }
            index = end;
            continue;
        }

        buffer.push(character);
        index += 1;
    }
    flush(&mut buffer, &mut spans, plain_style);
    if spans.is_empty() {
        spans.push(Span::styled(String::new(), plain_style));
    }
    Line::from(spans)
}

fn is_ident_start(character: char) -> bool {
    character.is_alphabetic() || character == '_'
}

fn is_ident_char(character: char) -> bool {
    character.is_alphanumeric() || character == '_'
}

fn is_lifetime_apostrophe(chars: &[char], index: usize, language: Language) -> bool {
    if language != Language::Rust || chars[index] != '\'' {
        return false;
    }
    // `'a` lifetime: apostrophe followed by an identifier and no closing quote.
    chars.get(index + 1).is_some_and(|c| is_ident_start(*c))
        && !chars[index + 1..].iter().skip(1).any(|c| *c == '\'')
}

fn matching_block_end(chars: &[char], start: usize) -> Option<usize> {
    let mut index = start + 2;
    while index + 1 < chars.len() {
        if chars[index] == '*' && chars[index + 1] == '/' {
            return Some(index);
        }
        index += 1;
    }
    None
}

fn matching_quote(chars: &[char], start: usize, quote: char) -> Option<usize> {
    let mut index = start + 1;
    while index < chars.len() {
        if chars[index] == '\\' {
            index += 2;
            continue;
        }
        if chars[index] == quote {
            return Some(index);
        }
        index += 1;
    }
    None
}

// ---------------------------------------------------------------------------
// Pipe tables
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Alignment {
    Left,
    Center,
    Right,
}

fn is_table_row(raw: &str) -> bool {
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

fn render_table(raw_lines: &[&str], base: Style) -> Option<(Vec<Line<'static>>, usize)> {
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

#[cfg(test)]
mod tests {
    use super::*;

    fn plain(line: &Line<'static>) -> String {
        line.spans
            .iter()
            .map(|span| span.content.as_ref())
            .collect()
    }

    #[test]
    fn renders_headings_and_lists() {
        let lines = render("# Title\n- one\n1. two", Style::default());
        assert_eq!(plain(&lines[0]), "Title");
        assert_eq!(plain(&lines[1]), "• one");
        assert_eq!(plain(&lines[2]), "1. two");
        assert!(
            lines[0].spans[0]
                .style
                .add_modifier
                .contains(Modifier::BOLD)
        );
    }

    #[test]
    fn renders_fenced_code_without_parsing_markup() {
        let lines = render("```rust\nlet x = *y;\n```", Style::default());
        assert_eq!(plain(&lines[0]), "  rust");
        assert_eq!(plain(&lines[1]), "  let x = *y;");
        assert_eq!(
            lines[1].spans[0].style.bg,
            Some(crate::theme::code_background())
        );
    }

    #[test]
    fn highlights_code_keywords_strings_comments_and_numbers() {
        let lines = render(
            "```rust\nfn main() { let x = \"hi\"; // note 42\n```",
            Style::default(),
        );
        let code = &lines[1];
        assert_eq!(plain(code), "  fn main() { let x = \"hi\"; // note 42");
        let style_of = |needle: &str| {
            code.spans
                .iter()
                .find(|span| span.content.contains(needle))
                .map(|span| span.style)
                .unwrap()
        };
        assert_eq!(style_of("fn").fg, Some(theme::warning()));
        assert_eq!(style_of("\"hi\"").fg, Some(theme::assistant()));
        assert_eq!(style_of("// note").fg, Some(theme::muted()));
        assert_eq!(style_of("main").fg, Some(theme::accent()));
        for span in &code.spans {
            assert_eq!(span.style.bg, Some(theme::code_background()));
        }
    }

    #[test]
    fn highlights_python_comments_and_strings() {
        let lines = render("```python\n# comment\nx = 'a' + 1\n```", Style::default());
        assert!(lines[1].spans.iter().any(
            |span| span.content.contains("# comment") && span.style.fg == Some(theme::muted())
        ));
        assert_eq!(plain(&lines[2]), "  x = 'a' + 1");
        assert!(
            lines[2]
                .spans
                .iter()
                .any(|span| span.content == "'a'" && span.style.fg == Some(theme::assistant()))
        );
    }

    #[test]
    fn renders_tables_with_alignment_and_styles() {
        let lines = render(
            "| Name | Count | Note |\n| :--- | ---: | :---: |\n| a | 42 | **ok** |\n| long | 7 | x |",
            Style::default(),
        );
        let texts: Vec<String> = lines.iter().map(plain).collect();
        assert!(texts[0].starts_with('┌'));
        assert!(texts[1].contains("Name"));
        assert!(texts[1].contains("Count"));
        assert!(texts[2].starts_with('├'));
        assert!(texts[3].contains("a"));
        assert!(texts[4].contains("long"));
        assert!(texts.last().unwrap().starts_with('└'));
        // Same widths on every rendered row.
        let widths: std::collections::HashSet<usize> =
            texts.iter().map(|text| text.chars().count()).collect();
        assert_eq!(widths.len(), 1);
        // Header is bold/accent, separator cells are right/center aligned.
        assert!(
            lines[1]
                .spans
                .iter()
                .any(|span| span.content.contains("Name")
                    && span.style.add_modifier.contains(Modifier::BOLD))
        );
        let count_header_end = texts[1].find("Count").unwrap() + "Count".len();
        let count_row_end = texts[3].find("42").unwrap() + "42".len();
        assert_eq!(count_header_end, count_row_end);
    }

    #[test]
    fn table_detection_requires_a_separator_row() {
        let lines = render("| a | b |\n| c | d |", Style::default());
        assert_eq!(plain(&lines[0]), "| a | b |");
        assert_eq!(plain(&lines[1]), "| c | d |");
    }

    #[test]
    fn renders_inline_code_and_bold() {
        let line = render_line("use `cargo test` and **be bold**", Style::default());
        let text = plain(&line);
        assert_eq!(text, "use cargo test and be bold");
        assert!(
            line.spans
                .iter()
                .any(|span| span.content == "cargo test" && span.style.fg == Some(theme::warning()))
        );
        assert!(
            line.spans.iter().any(|span| span.content == "be bold"
                && span.style.add_modifier.contains(Modifier::BOLD))
        );
    }

    #[test]
    fn renders_links_and_blockquotes() {
        let line = render_line("> see [docs](https://example.com)", Style::default());
        let text = plain(&line);
        assert!(text.contains("docs"));
        assert!(text.contains("https://example.com"));
    }

    #[test]
    fn leaves_unmatched_markup_literal() {
        let line = render_line("a * b ` c", Style::default());
        assert_eq!(plain(&line), "a * b ` c");
    }
}
