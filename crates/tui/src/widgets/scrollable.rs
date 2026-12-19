use crate::theme;
use ratatui::{
    Frame,
    layout::Rect,
    style::Style,
    text::Line,
    widgets::{Paragraph, Scrollbar, ScrollbarOrientation, ScrollbarState, Wrap},
};

/// Render transcript lines with a viewport and a scrollbar.
pub fn render(f: &mut Frame, area: Rect, lines: Vec<Line<'static>>, from_bottom: usize) {
    let viewport = Rect {
        width: area.width.saturating_sub(1),
        ..area
    };
    let paragraph = Paragraph::new(lines).wrap(Wrap { trim: false });
    let total = paragraph.line_count(viewport.width);
    let max_scroll = total.saturating_sub(viewport.height as usize);
    let offset = max_scroll.saturating_sub(from_bottom);
    f.render_widget(
        paragraph.scroll((offset.min(u16::MAX as usize) as u16, 0)),
        viewport,
    );

    let mut state = ScrollbarState::new(total).position(offset);
    f.render_stateful_widget(
        Scrollbar::new(ScrollbarOrientation::VerticalRight)
            .thumb_style(Style::default().fg(theme::accent()))
            .track_style(Style::default().fg(theme::muted()))
            .begin_symbol(None)
            .end_symbol(None),
        area,
        &mut state,
    );
}
