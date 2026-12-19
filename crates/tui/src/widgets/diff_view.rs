use crate::theme;
use ratatui::{
    style::{Color, Style},
    text::{Line, Span},
};

/// Render a unified diff with added and removed lines highlighted.
pub fn render(diff: &str, width: usize) -> Vec<Line<'static>> {
    diff.lines()
        .map(|line| {
            let color = if line.starts_with('+') && !line.starts_with("+++") {
                theme::assistant()
            } else if line.starts_with('-') && !line.starts_with("---") {
                theme::error()
            } else if line.starts_with("@@") {
                theme::accent()
            } else {
                theme::body()
            };
            let content = format!("    {line}");
            let padded = format!(
                "{content}{}",
                " ".repeat(width.saturating_sub(content.chars().count()))
            );
            Line::from(Span::styled(
                padded,
                Style::default().fg(color).bg(Color::Rgb(35, 39, 43)),
            ))
        })
        .collect()
}
