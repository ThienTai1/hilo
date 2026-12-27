//! Markdown rendering tests for blocks, inline markup, and tables.

use super::inline::render_line;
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
        line.spans
            .iter()
            .any(|span| span.content == "be bold"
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
