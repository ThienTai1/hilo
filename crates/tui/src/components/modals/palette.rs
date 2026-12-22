#![allow(unused_imports)]

use super::super::super::state::TuiState;
use crate::theme;
use hilo_core::auth::AuthPrompt;
use ratatui::{
    Frame,
    layout::{Alignment, Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, Paragraph, Wrap},
};
pub(crate) fn palette(f: &mut Frame, input: Rect, s: &TuiState) {
    let suggestions = s.suggestions();
    if suggestions.is_empty() {
        return;
    }
    let height = (suggestions.len() as u16 + 2).min(9);
    let area = Rect {
        x: input.x,
        y: input.y.saturating_sub(height),
        width: input.width.min(64),
        height,
    };
    f.render_widget(Clear, area);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(theme::accent()))
        .title(s.palette_title());
    let inner = block.inner(area);
    f.render_widget(block, area);
    let visible = inner.height as usize;
    let selected = s.palette_selected.min(suggestions.len() - 1);
    let start = window_start(selected, suggestions.len(), visible);
    let lines = suggestions
        .iter()
        .enumerate()
        .skip(start)
        .take(visible.max(1))
        .map(|(i, item)| {
            let selected = i == selected;
            let style = if selected {
                Style::default()
                    .fg(theme::on_accent())
                    .bg(theme::accent())
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(theme::body())
            };
            Line::from(vec![
                Span::styled(
                    format!("{} {:<14}", if selected { "›" } else { " " }, item.label),
                    style,
                ),
                Span::styled(
                    item.detail.clone(),
                    if selected {
                        style
                    } else {
                        Style::default().fg(theme::muted())
                    },
                ),
            ])
        })
        .collect::<Vec<_>>();
    f.render_widget(Paragraph::new(lines), inner);
}

/// Keep the highlighted suggestion inside the visible palette window.
fn window_start(selected: usize, total: usize, visible: usize) -> usize {
    if total == 0 || visible == 0 {
        return 0;
    }
    selected
        .min(total - 1)
        .saturating_sub(visible.saturating_sub(1))
}

#[cfg(test)]
mod tests {
    use super::window_start;

    #[test]
    fn palette_window_follows_the_selection() {
        assert_eq!(window_start(0, 12, 7), 0);
        assert_eq!(window_start(6, 12, 7), 0);
        assert_eq!(window_start(7, 12, 7), 1);
        assert_eq!(window_start(11, 12, 7), 5);
        assert_eq!(window_start(20, 12, 7), 5);
        assert_eq!(window_start(3, 0, 7), 0);
        assert_eq!(window_start(3, 12, 0), 0);
    }
}
