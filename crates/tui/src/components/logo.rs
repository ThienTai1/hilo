//! New-chat logo. Rendered as the first scrollable transcript block so it
//! scrolls away as the conversation grows instead of staying pinned.

use crate::theme;
use ratatui::{
    style::{Modifier, Style},
    text::{Line, Span},
};

const LOGO_LINES: [&str; 3] = ["█ █ ███ █   ███", "███  █  █   █ █", "█ █ ███ ███ ███"];

/// Logo rows for the transcript width. Falls back to a compact wordmark when
/// the block art would not fit.
pub(crate) fn logo_lines(width: usize) -> Vec<Line<'static>> {
    let style = Style::default()
        .fg(theme::accent())
        .add_modifier(Modifier::BOLD);
    if width < LOGO_LINES[0].chars().count() + 2 {
        return vec![Line::from(Span::styled("  Hilo", style))];
    }
    LOGO_LINES
        .iter()
        .map(|row| Line::from(Span::styled(format!("  {row}"), style)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn logo_uses_block_art_when_wide_enough_and_falls_back_when_narrow() {
        let wide = logo_lines(40);
        assert_eq!(wide.len(), 3);
        let narrow = logo_lines(10);
        assert_eq!(narrow.len(), 1);
        let text: String = narrow[0].spans.iter().map(|s| s.content.as_ref()).collect();
        assert_eq!(text, "  Hilo");
    }
}
