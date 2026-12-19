use ratatui::{
    Frame,
    layout::Rect,
    style::Style,
    text::Line,
    widgets::{Paragraph, Scrollbar, ScrollbarOrientation, ScrollbarState, Wrap},
};

/// Computed vertical scroll metrics for wrapped transcript content.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Viewport {
    pub total: usize,
    pub offset: usize,
}

/// Number of terminal rows one logical line occupies after wrapping.
pub(crate) fn line_height(line: &Line<'static>, width: u16) -> usize {
    Paragraph::new(line.clone())
        .wrap(Wrap { trim: false })
        .line_count(width)
}

/// Render transcript lines with a viewport and a scrollbar.
pub(crate) fn render(f: &mut Frame, area: Rect, lines: Vec<Line<'static>>, metrics: Viewport) {
    let content = Rect {
        width: area.width.saturating_sub(1),
        ..area
    };
    let paragraph = Paragraph::new(lines).wrap(Wrap { trim: false });
    f.render_widget(
        paragraph.scroll((metrics.offset.min(u16::MAX as usize) as u16, 0)),
        content,
    );

    let mut state = ScrollbarState::new(metrics.total).position(metrics.offset);
    f.render_stateful_widget(
        Scrollbar::new(ScrollbarOrientation::VerticalRight)
            .thumb_style(Style::default().fg(crate::theme::accent()))
            .track_style(Style::default().fg(crate::theme::muted()))
            .begin_symbol(None)
            .end_symbol(None),
        area,
        &mut state,
    );
}
