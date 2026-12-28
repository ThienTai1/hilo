//! Small, dependency-free block parser for rendering assistant answers in the
//! desktop transcript. It intentionally covers the common Markdown blocks
//! (headings, fenced code, lists, quotes, rules) without trying to be a full
//! CommonMark implementation.

/// One visual block derived from assistant Markdown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Block {
    Paragraph(String),
    Heading {
        level: u8,
        text: String,
    },
    Code {
        lang: Option<String>,
        lines: Vec<String>,
    },
    Bullet {
        indent: usize,
        text: String,
    },
    Quote(String),
    Rule,
}

/// Parse assistant text into renderable blocks.
pub fn parse(text: &str) -> Vec<Block> {
    let mut blocks = Vec::new();
    let mut paragraph = Vec::new();
    let mut code: Option<(Option<String>, Vec<String>)> = None;

    fn flush_paragraph(blocks: &mut Vec<Block>, paragraph: &mut Vec<String>) {
        if !paragraph.is_empty() {
            blocks.push(Block::Paragraph(paragraph.join("\n")));
            paragraph.clear();
        }
    }

    for line in text.lines() {
        let trimmed = line.trim_start();
        if let Some((_, code_lines)) = code.as_mut() {
            if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
                let (lang, lines) = code.take().expect("code fence open");
                blocks.push(Block::Code { lang, lines });
            } else {
                code_lines.push(line.to_string());
            }
            continue;
        }
        if let Some(rest) = trimmed
            .strip_prefix("```")
            .or_else(|| trimmed.strip_prefix("~~~"))
        {
            flush_paragraph(&mut blocks, &mut paragraph);
            let lang = rest.trim();
            code = Some(((!lang.is_empty()).then(|| lang.to_string()), Vec::new()));
            continue;
        }
        if trimmed.trim().is_empty() {
            flush_paragraph(&mut blocks, &mut paragraph);
            continue;
        }
        if let Some((level, heading)) = heading(trimmed) {
            flush_paragraph(&mut blocks, &mut paragraph);
            blocks.push(Block::Heading {
                level,
                text: heading.to_string(),
            });
            continue;
        }
        if is_rule(trimmed) {
            flush_paragraph(&mut blocks, &mut paragraph);
            blocks.push(Block::Rule);
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix('>') {
            flush_paragraph(&mut blocks, &mut paragraph);
            let rest = rest.strip_prefix(' ').unwrap_or(rest).trim_end();
            blocks.push(Block::Quote(rest.to_string()));
            continue;
        }
        if let Some(bullet) = bullet(line) {
            flush_paragraph(&mut blocks, &mut paragraph);
            blocks.push(bullet);
            continue;
        }
        paragraph.push(line.trim_end().to_string());
    }
    if let Some((lang, lines)) = code {
        blocks.push(Block::Code { lang, lines });
    }
    flush_paragraph(&mut blocks, &mut paragraph);
    blocks
}

fn heading(line: &str) -> Option<(u8, &str)> {
    let hashes = line.chars().take_while(|ch| *ch == '#').count();
    if hashes == 0 || hashes > 6 {
        return None;
    }
    let rest = line[hashes..].strip_prefix(' ')?;
    let text = rest.trim().trim_end_matches('#').trim();
    (!text.is_empty()).then_some((hashes as u8, text))
}

fn is_rule(line: &str) -> bool {
    let compact: String = line.chars().filter(|ch| !ch.is_whitespace()).collect();
    compact.len() >= 3
        && (compact.chars().all(|ch| ch == '-')
            || compact.chars().all(|ch| ch == '*')
            || compact.chars().all(|ch| ch == '_'))
}

fn bullet(line: &str) -> Option<Block> {
    let indent = line.chars().take_while(|ch| *ch == ' ').count() / 2;
    let trimmed = line.trim_start();
    let rest = trimmed
        .strip_prefix("- ")
        .or_else(|| trimmed.strip_prefix("* "))
        .or_else(|| trimmed.strip_prefix("+ "))?;
    if rest.trim().is_empty() {
        return None;
    }
    Some(Block::Bullet {
        indent,
        text: rest.trim_end().to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_headings_paragraphs_and_lists() {
        let blocks = parse("# Title\n\nFirst line\nsecond line\n\n- one\n  - nested\n- two\n");
        assert_eq!(
            blocks,
            vec![
                Block::Heading {
                    level: 1,
                    text: "Title".into()
                },
                Block::Paragraph("First line\nsecond line".into()),
                Block::Bullet {
                    indent: 0,
                    text: "one".into()
                },
                Block::Bullet {
                    indent: 1,
                    text: "nested".into()
                },
                Block::Bullet {
                    indent: 0,
                    text: "two".into()
                },
            ]
        );
    }

    #[test]
    fn parses_fenced_code_and_keeps_contents() {
        let blocks = parse("before\n```rust\nfn main() {\n    println!(\"hi\");\n}\n```\nafter");
        assert_eq!(
            blocks,
            vec![
                Block::Paragraph("before".into()),
                Block::Code {
                    lang: Some("rust".into()),
                    lines: vec![
                        "fn main() {".into(),
                        "    println!(\"hi\");".into(),
                        "}".into(),
                    ],
                },
                Block::Paragraph("after".into()),
            ]
        );
    }

    #[test]
    fn parses_quotes_and_rules() {
        let blocks = parse("> note\n---\nplain");
        assert_eq!(
            blocks,
            vec![
                Block::Quote("note".into()),
                Block::Rule,
                Block::Paragraph("plain".into()),
            ]
        );
    }

    #[test]
    fn unclosed_fence_still_renders_code() {
        let blocks = parse("```\nline 1\nline 2");
        assert_eq!(
            blocks,
            vec![Block::Code {
                lang: None,
                lines: vec!["line 1".into(), "line 2".into()]
            }]
        );
    }
}
