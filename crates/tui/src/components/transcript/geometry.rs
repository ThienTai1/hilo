//! Transcript layout geometry and test composition types.

#[cfg(test)]
use ratatui::text::Line;
use ratatui::{layout::Rect, style::Color};

/// Visual row range occupied by one transcript entry in content coordinates
/// (before viewport scrolling).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct EntryRegion {
    pub entry_index: usize,
    pub start: usize,
    pub end: usize,
}

/// Visual row range that should be painted with a card background across the
/// full content width.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct BackgroundRegion {
    pub start: usize,
    pub end: usize,
    pub color: Color,
}

/// Last rendered transcript geometry, used to map mouse coordinates to the
/// entry actually drawn under the pointer instead of assuming one row per
/// entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TranscriptLayout {
    pub area: Rect,
    pub offset: usize,
    pub regions: Vec<EntryRegion>,
    pub background_regions: Vec<BackgroundRegion>,
}

impl TranscriptLayout {
    /// Resolve a terminal cell to the transcript entry occupying that cell.
    pub(crate) fn entry_at(&self, column: u16, row: u16) -> Option<usize> {
        let content_width = self.area.width.saturating_sub(1);
        if column < self.area.x
            || column >= self.area.x.saturating_add(content_width)
            || row < self.area.y
            || row >= self.area.y.saturating_add(self.area.height)
        {
            return None;
        }
        let visual_row = self.offset.checked_add((row - self.area.y) as usize)?;
        self.regions
            .iter()
            .find(|region| visual_row >= region.start && visual_row < region.end)
            .map(|region| region.entry_index)
    }
}

#[cfg(test)]
pub(super) struct Composed {
    pub(super) lines: Vec<Line<'static>>,
    pub(super) owners: Vec<Option<usize>>,
}
