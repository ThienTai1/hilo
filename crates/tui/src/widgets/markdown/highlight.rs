//! Fenced code block syntax highlighting for supported languages.

use crate::theme;
use ratatui::{
    style::{Modifier, Style},
    text::{Line, Span},
};

use super::inline::flush;

fn code_style() -> Style {
    Style::default()
        .fg(theme::code())
        .bg(theme::code_background())
}

// ---------------------------------------------------------------------------
// Fenced code highlighting
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Language {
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
    pub(super) fn from_tag(tag: &str) -> Self {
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

pub(super) fn render_code_line(raw: &str, language: Language) -> Line<'static> {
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
