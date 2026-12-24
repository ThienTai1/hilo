use crate::theme;
use ratatui::{
    style::{Modifier, Style},
    text::{Line, Span},
};

/// Render a unified diff with line-number gutters, colored additions and
/// removals, accented hunk headers, and full-width row backgrounds.
pub fn render(diff: &str, width: usize) -> Vec<Line<'static>> {
    let mut lines = Vec::new();
    let mut old_line: Option<u64> = None;
    let mut new_line: Option<u64> = None;
    let mut in_hunk = false;

    for line in diff.lines() {
        if line.starts_with("@@") {
            if let Some((old, new)) = parse_hunk_header(line) {
                old_line = Some(old);
                new_line = Some(new);
                in_hunk = true;
            }
            lines.push(padded_line(
                width,
                None,
                line,
                Style::default()
                    .fg(theme::accent())
                    .bg(theme::diff_background())
                    .add_modifier(Modifier::BOLD),
                Some("  "),
            ));
            continue;
        }

        let is_file_header = line.starts_with("diff --git ")
            || line.starts_with("index ")
            || line.starts_with("new file mode ")
            || line.starts_with("deleted file mode ")
            || line.starts_with("similarity index ")
            || line.starts_with("rename from ")
            || line.starts_with("rename to ")
            || line.starts_with("Binary files ")
            || line.starts_with("--- ")
            || line.starts_with("+++ ");

        if is_file_header {
            lines.push(padded_line(
                width,
                None,
                line,
                Style::default()
                    .fg(theme::muted())
                    .bg(theme::diff_background())
                    .add_modifier(Modifier::BOLD),
                Some("  "),
            ));
            continue;
        }

        if line.starts_with("\\ No newline") {
            lines.push(padded_line(
                width,
                None,
                line,
                Style::default()
                    .fg(theme::muted())
                    .bg(theme::diff_background()),
                Some("  "),
            ));
            continue;
        }

        if !in_hunk {
            lines.push(padded_line(
                width,
                None,
                line,
                Style::default()
                    .fg(theme::body())
                    .bg(theme::diff_background()),
                Some("    "),
            ));
            continue;
        }

        let (gutter, content_style, prefix) = if let Some(rest) = line.strip_prefix('+') {
            let gutter = (None, new_line);
            new_line = new_line.map(|n| n.saturating_add(1));
            (
                gutter,
                Style::default()
                    .fg(theme::assistant())
                    .bg(theme::diff_background()),
                format!("+{rest}"),
            )
        } else if let Some(rest) = line.strip_prefix('-') {
            let gutter = (old_line, None);
            old_line = old_line.map(|n| n.saturating_add(1));
            (
                gutter,
                Style::default()
                    .fg(theme::error())
                    .bg(theme::diff_background()),
                format!("-{rest}"),
            )
        } else if line.starts_with(' ') {
            let gutter = (old_line, new_line);
            old_line = old_line.map(|n| n.saturating_add(1));
            new_line = new_line.map(|n| n.saturating_add(1));
            (
                gutter,
                Style::default()
                    .fg(theme::body())
                    .bg(theme::diff_background()),
                line.to_string(),
            )
        } else {
            (
                (old_line, new_line),
                Style::default()
                    .fg(theme::muted())
                    .bg(theme::diff_background()),
                line.to_string(),
            )
        };

        lines.push(padded_line(
            width,
            Some(gutter),
            &prefix,
            content_style,
            None,
        ));
    }
    lines
}

fn parse_hunk_header(line: &str) -> Option<(u64, u64)> {
    let inside = line.split("@@").nth(1)?.trim();
    let mut parts = inside.split_whitespace();
    let old = parts.next()?.strip_prefix('-')?;
    let new = parts.next()?.strip_prefix('+')?;
    let old_start = old.split(',').next()?.parse().ok()?;
    let new_start = new.split(',').next()?.parse().ok()?;
    Some((old_start, new_start))
}

fn padded_line(
    width: usize,
    gutter: Option<(Option<u64>, Option<u64>)>,
    content: &str,
    style: Style,
    indent: Option<&str>,
) -> Line<'static> {
    let background = theme::diff_background();
    let mut spans = Vec::new();
    let used;
    if let Some((old, new)) = gutter {
        let old_text = old
            .map(|n| format!("{n:>4}"))
            .unwrap_or_else(|| "    ".into());
        let new_text = new
            .map(|n| format!("{n:>4}"))
            .unwrap_or_else(|| "    ".into());
        let gutter_text = format!("{old_text} {new_text} │ ");
        let gutter_width = gutter_text.chars().count();
        let available = width.saturating_sub(gutter_width);
        let clipped = fit_width(content, available);
        let content_width = clipped.chars().count();
        used = gutter_width + content_width;
        spans.push(Span::styled(
            gutter_text,
            Style::default().fg(theme::muted()).bg(background),
        ));
        spans.push(Span::styled(clipped, style));
    } else {
        let indent = indent.unwrap_or("");
        let prefix_width = indent.chars().count();
        let available = width.saturating_sub(prefix_width);
        let clipped = fit_width(content, available);
        let content_width = clipped.chars().count();
        used = prefix_width + content_width;
        if prefix_width > 0 {
            spans.push(Span::styled(
                indent.to_string(),
                Style::default().bg(background),
            ));
        }
        spans.push(Span::styled(clipped, style));
    }
    if width > used {
        spans.push(Span::styled(
            " ".repeat(width - used),
            Style::default().bg(background),
        ));
    }
    Line::from(spans)
}

/// Truncate text to at most `width` display characters, adding an ellipsis
/// when clipped.
fn fit_width(text: &str, width: usize) -> String {
    if width == 0 {
        return String::new();
    }
    if text.chars().count() <= width {
        return text.to_string();
    }
    if width == 1 {
        return "…".into();
    }
    let mut out: String = text.chars().take(width - 1).collect();
    out.push('…');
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
    fn highlights_added_removed_and_hunk_headers() {
        let diff = "--- a/src/main.rs\n+++ b/src/main.rs\n@@ -10,2 +20,3 @@ fn main()\n context\n-old\n+new\n+extra\n";
        let lines = render(diff, 60);
        let text: Vec<String> = lines.iter().map(plain).collect();
        assert!(text[0].contains("--- a/src/main.rs"));
        assert!(text[2].contains("@@ -10,2 +20,3 @@"));
        assert!(text[3].contains("10") && text[3].contains("20"));
        assert!(text[3].contains(" context"));
        assert!(text[4].contains("11") && text[4].contains("-old"));
        assert!(text[4].contains('┼') || text[4].contains('│'));
        assert!(text[5].contains("+new"));
        assert!(text[6].contains("+extra"));
        // Added lines are green, removed lines red, hunk headers accent.
        let removed = &lines[4];
        assert!(
            removed
                .spans
                .iter()
                .any(|span| span.content.contains("-old") && span.style.fg == Some(theme::error()))
        );
        let added = &lines[5];
        assert!(
            added
                .spans
                .iter()
                .any(|span| span.content.contains("+new")
                    && span.style.fg == Some(theme::assistant()))
        );
        let hunk = &lines[2];
        assert!(
            hunk.spans
                .iter()
                .any(|span| span.content.contains("@@") && span.style.fg == Some(theme::accent()))
        );
        // Every row has the same display width.
        let widths: std::collections::HashSet<usize> =
            text.iter().map(|line| line.chars().count()).collect();
        assert_eq!(widths.len(), 1);
        assert_eq!(*widths.iter().next().unwrap(), 60);
    }

    #[test]
    fn advances_new_line_numbers_through_added_lines() {
        let diff = "@@ -1,1 +1,3 @@\n keep\n+one\n+two\n";
        let lines = render(diff, 50);
        let text: Vec<String> = lines.iter().map(plain).collect();
        assert!(text[2].contains("2") && text[2].contains("+one"));
        assert!(text[3].contains("3") && text[3].contains("+two"));
    }
}
