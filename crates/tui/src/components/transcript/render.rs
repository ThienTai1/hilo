//! Transcript layout, visible-line collection, rendering, and backgrounds.

use ratatui::{Frame, layout::Rect, style::Style, text::Line};

use crate::tui::state::TuiState;
use crate::tui::widgets::scrollable;

use super::blocks::{Block, build_blocks};
#[cfg(test)]
use super::geometry::Composed;
use super::geometry::{BackgroundRegion, EntryRegion, TranscriptLayout};
use super::highlight::highlight_spans;

pub(super) fn layout_blocks(
    blocks: &[Block],
    area: Rect,
    from_bottom: usize,
) -> (TranscriptLayout, scrollable::Viewport) {
    let mut regions = Vec::new();
    let mut background_regions = Vec::new();
    let mut current: Option<EntryRegion> = None;
    let mut current_background: Option<BackgroundRegion> = None;
    let mut total = 0usize;
    for block in blocks {
        let height = block.height;
        match block.owner {
            Some(entry_index) => match &mut current {
                Some(region) if region.entry_index == entry_index => region.end += height,
                _ => {
                    if let Some(region) = current.take() {
                        regions.push(region);
                    }
                    current = Some(EntryRegion {
                        entry_index,
                        start: total,
                        end: total + height,
                    });
                }
            },
            None => {
                if let Some(region) = current.take() {
                    regions.push(region);
                }
            }
        }
        match block.background {
            Some(color) => match &mut current_background {
                Some(region) if region.color == color => region.end += height,
                _ => {
                    if let Some(region) = current_background.take() {
                        background_regions.push(region);
                    }
                    current_background = Some(BackgroundRegion {
                        start: total,
                        end: total + height,
                        color,
                    });
                }
            },
            None => {
                if let Some(region) = current_background.take() {
                    background_regions.push(region);
                }
            }
        }
        total += height;
    }
    if let Some(region) = current.take() {
        regions.push(region);
    }
    if let Some(region) = current_background.take() {
        background_regions.push(region);
    }
    let max_scroll = total.saturating_sub(area.height as usize);
    let offset = max_scroll.saturating_sub(from_bottom);
    let viewport = scrollable::Viewport { total, offset };
    let layout = TranscriptLayout {
        area,
        offset,
        regions,
        background_regions,
    };
    (layout, viewport)
}

/// Collect only the logical lines intersecting the visible row range. Wrapped
/// lines are handled with `scroll_y` rows into the first collected line, so
/// scrolling a huge transcript never asks Ratatui to wrap all history.
pub(super) fn visible_lines(
    blocks: &[Block],
    view_start: usize,
    view_end: usize,
    state: &TuiState,
) -> (Vec<Line<'static>>, usize) {
    let query = state.search_query.trim();
    let current = state.search_matches.get(state.search_match_index).copied();
    let highlight = !query.is_empty();
    let mut lines = Vec::new();
    let mut scroll_y = 0usize;
    let mut first = true;
    let mut block_start = 0usize;
    for block in blocks {
        let block_end = block_start.saturating_add(block.height);
        if block_end <= view_start {
            block_start = block_end;
            continue;
        }
        if block_start >= view_end {
            break;
        }
        let mut line_start = block_start;
        for (line, &line_height) in block.lines.iter().zip(block.heights.iter()) {
            let line_end = line_start.saturating_add(line_height);
            if line_end > view_start && line_start < view_end {
                if first {
                    scroll_y = view_start.saturating_sub(line_start);
                    first = false;
                }
                let mut line = line.clone();
                if highlight
                    && let Some(index) = block.owner
                    && state.search_matches.binary_search(&index).is_ok()
                {
                    line.spans = highlight_spans(
                        std::mem::take(&mut line.spans),
                        query,
                        current == Some(index),
                    );
                }
                lines.push(line);
            }
            line_start = line_end;
            if line_start >= view_end {
                break;
            }
        }
        block_start = block_end;
    }
    (lines, scroll_y)
}

#[cfg(test)]
pub(crate) fn layout(state: &TuiState, area: Rect) -> TranscriptLayout {
    let blocks = build_blocks(state, area.width.saturating_sub(1));
    layout_blocks(&blocks, area, state.scroll_from_bottom).0
}

#[cfg(test)]
pub(super) fn compose(state: &TuiState, width: u16) -> Composed {
    let blocks = build_blocks(state, width);
    let mut lines = Vec::new();
    let mut owners = Vec::new();
    for block in blocks {
        let count = block.lines.len();
        lines.extend(block.lines.iter().cloned());
        owners.extend(std::iter::repeat_n(block.owner, count));
    }
    Composed { lines, owners }
}

pub(crate) fn transcript(f: &mut Frame, area: Rect, state: &mut TuiState) -> TranscriptLayout {
    let width = area.width.saturating_sub(1);
    let blocks = build_blocks(state, width);
    let (mut layout, mut viewport) = layout_blocks(&blocks, area, state.scroll_from_bottom);
    if let Some(index) = state.scroll_to_entry.take()
        && let Some(region) = layout
            .regions
            .iter()
            .find(|region| region.entry_index == index)
    {
        let visible = area.height as usize;
        let max_scroll = viewport.total.saturating_sub(visible);
        let desired = region.start.saturating_sub(visible / 3).min(max_scroll);
        let from_bottom = max_scroll.saturating_sub(desired);
        if from_bottom != state.scroll_from_bottom {
            state.scroll_from_bottom = from_bottom;
            (layout, viewport) = layout_blocks(&blocks, area, state.scroll_from_bottom);
        }
    }
    let view_start = viewport.offset;
    let view_end = view_start.saturating_add(area.height as usize);
    let (lines, scroll_y) = visible_lines(&blocks, view_start, view_end, state);
    scrollable::render(f, area, lines, scroll_y, viewport);
    paint_backgrounds(f, area, &layout);
    layout
}

pub(super) fn paint_backgrounds(f: &mut Frame, area: Rect, layout: &TranscriptLayout) {
    let width = area.width.saturating_sub(1);
    if width == 0 || area.height == 0 {
        return;
    }
    let view_start = layout.offset;
    let view_end = view_start.saturating_add(area.height as usize);
    for region in &layout.background_regions {
        let start = region.start.max(view_start);
        let end = region.end.min(view_end);
        if start >= end {
            continue;
        }
        let rect = Rect {
            x: area.x,
            y: area.y + (start - view_start) as u16,
            width,
            height: (end - start) as u16,
        };
        f.buffer_mut()
            .set_style(rect, Style::default().bg(region.color));
    }
}
