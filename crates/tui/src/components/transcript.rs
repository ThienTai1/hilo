use super::super::state::{Speaker, TranscriptEntry, TuiState};
use crate::theme;
use crate::tui::{
    components::tool_card,
    widgets::{markdown, scrollable},
};
use ratatui::{
    Frame,
    layout::Rect,
    style::{Color, Modifier, Style},
    text::{Line, Span},
};

const USER_MESSAGE_BACKGROUND: Color = Color::Rgb(20, 45, 85);
const REASONING_BACKGROUND: Color = Color::Rgb(60, 60, 64);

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

struct Composed {
    lines: Vec<Line<'static>>,
    owners: Vec<Option<usize>>,
    backgrounds: Vec<Option<Color>>,
}

fn compose(state: &TuiState, width: u16) -> Composed {
    let mut lines = Vec::new();
    let mut owners: Vec<Option<usize>> = Vec::new();
    let mut backgrounds: Vec<Option<Color>> = Vec::new();
    for (index, entry) in state.entries.iter().enumerate() {
        if index > 0 {
            lines.push(Line::from(""));
            owners.push(None);
            backgrounds.push(None);
        }
        let start = lines.len();
        append_entry(&mut lines, entry, state.tick, width as usize);
        let produced = lines.len() - start;
        owners.extend(std::iter::repeat_n(Some(index), produced));
        let background = if state.is_entry_selected(index) {
            Some(Color::Rgb(72, 75, 96))
        } else {
            match entry.speaker {
                Speaker::User => Some(USER_MESSAGE_BACKGROUND),
                Speaker::Reasoning => Some(REASONING_BACKGROUND),
                _ => None,
            }
        };
        backgrounds.extend(std::iter::repeat_n(background, produced));
    }
    if state.show_reasoning && !state.reasoning.is_empty() {
        let start = lines.len();
        append_entry(
            &mut lines,
            &TranscriptEntry::new(Speaker::Reasoning, state.reasoning.clone()),
            state.tick,
            width as usize,
        );
        owners.extend(std::iter::repeat_n(None, lines.len() - start));
        backgrounds.extend(std::iter::repeat_n(
            Some(REASONING_BACKGROUND),
            lines.len() - start,
        ));
    }
    if !state.streaming.is_empty() {
        let start = lines.len();
        append_entry(
            &mut lines,
            &TranscriptEntry::new(Speaker::Assistant, state.streaming.clone()),
            state.tick,
            width as usize,
        );
        owners.extend(std::iter::repeat_n(None, lines.len() - start));
        backgrounds.extend(std::iter::repeat_n(None, lines.len() - start));
    }
    if lines.is_empty() {
        let placeholder = [
            Line::from(""),
            Line::from(Span::styled(
                " Ask about this project, make a change, or run a check.",
                Style::default().fg(theme::body()),
            )),
            Line::from(""),
            Line::from(Span::styled(
                "[Context]",
                Style::default().fg(theme::warning()),
            )),
        ];
        lines.extend(placeholder);
        owners.extend(std::iter::repeat_n(None, 4));
        backgrounds.extend(std::iter::repeat_n(None, 4));
        if state.context_files.is_empty() {
            lines.push(Line::from(Span::styled(
                "  No project instruction files loaded",
                Style::default().fg(theme::muted()),
            )));
            owners.push(None);
            backgrounds.push(None);
        } else {
            lines.extend(state.context_files.iter().map(|file| {
                Line::from(Span::styled(
                    format!("  {file}"),
                    Style::default().fg(theme::muted()),
                ))
            }));
            owners.extend(std::iter::repeat_n(None, state.context_files.len()));
            backgrounds.extend(std::iter::repeat_n(None, state.context_files.len()));
        }
    }
    Composed {
        lines,
        owners,
        backgrounds,
    }
}

fn layout_composed(
    composed: &Composed,
    area: Rect,
    from_bottom: usize,
) -> (TranscriptLayout, scrollable::Viewport) {
    let width = area.width.saturating_sub(1);
    let mut regions = Vec::new();
    let mut background_regions = Vec::new();
    let mut current: Option<EntryRegion> = None;
    let mut current_background: Option<BackgroundRegion> = None;
    let mut total = 0usize;
    for ((line, owner), background) in composed
        .lines
        .iter()
        .zip(composed.owners.iter().copied())
        .zip(composed.backgrounds.iter().copied())
    {
        let height = scrollable::line_height(line, width);
        match owner {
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
        match background {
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

#[cfg(test)]
pub(crate) fn layout(state: &TuiState, area: Rect) -> TranscriptLayout {
    let composed = compose(state, area.width.saturating_sub(1));
    layout_composed(&composed, area, state.scroll_from_bottom).0
}

pub(crate) fn transcript(f: &mut Frame, area: Rect, state: &TuiState) -> TranscriptLayout {
    let composed = compose(state, area.width.saturating_sub(1));
    let (layout, viewport) = layout_composed(&composed, area, state.scroll_from_bottom);
    scrollable::render(f, area, composed.lines, viewport);
    paint_backgrounds(f, area, &layout);
    layout
}

fn paint_backgrounds(f: &mut Frame, area: Rect, layout: &TranscriptLayout) {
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

fn append_entry(
    lines: &mut Vec<Line<'static>>,
    entry: &TranscriptEntry,
    tick: usize,
    width: usize,
) {
    if entry.speaker == Speaker::Tool {
        tool_card::append(lines, entry, tick, width);
        return;
    }
    if entry.speaker == Speaker::Divider {
        let label = format!(" {} ", entry.text.trim());
        let label_width = label.chars().count();
        let target = width.max(label_width + 2);
        let remaining = target - label_width;
        let left = remaining / 2;
        let right = remaining - left;
        lines.push(Line::from(vec![
            Span::styled("─".repeat(left), Style::default().fg(theme::muted())),
            Span::styled(
                label,
                Style::default()
                    .fg(theme::muted())
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled("─".repeat(right), Style::default().fg(theme::muted())),
        ]));
        return;
    }
    let (label, color) = match entry.speaker {
        Speaker::User => ("", theme::accent()),
        Speaker::Assistant => ("", theme::assistant()),
        Speaker::Reasoning => ("", theme::muted()),
        Speaker::System => ("info", theme::muted()),
        Speaker::Error => ("error", theme::error()),
        Speaker::Divider | Speaker::Tool => unreachable!(),
    };
    if entry.speaker == Speaker::Reasoning {
        let (summary, detail) = entry.text.split_once('\n').unwrap_or((&entry.text, ""));
        let marker = if entry.expanded { "▾" } else { "▸" };
        lines.push(Line::from(Span::styled(
            format!(" {marker} {summary}"),
            Style::default()
                .fg(Color::White)
                .bg(REASONING_BACKGROUND)
                .add_modifier(Modifier::BOLD),
        )));
        if entry.expanded && !detail.is_empty() {
            lines.extend(detail.lines().map(|line| {
                Line::from(Span::styled(
                    format!("    {line}"),
                    Style::default().fg(Color::White).bg(REASONING_BACKGROUND),
                ))
            }));
        }
        return;
    }
    for (index, text) in entry.text.lines().enumerate() {
        let prefix = if index == 0 {
            format!("  {label:<5} ")
        } else {
            "         ".into()
        };
        if entry.speaker == Speaker::Assistant {
            lines.extend(markdown::render(text, Style::default().fg(theme::body())));
        } else if entry.speaker == Speaker::User {
            lines.push(Line::from(Span::styled(
                format!(" {text} "),
                Style::default()
                    .fg(Color::White)
                    .bg(USER_MESSAGE_BACKGROUND),
            )));
        } else {
            lines.push(Line::from(vec![
                Span::styled(
                    prefix,
                    Style::default().fg(color).add_modifier(Modifier::BOLD),
                ),
                Span::styled(text.to_owned(), Style::default().fg(Color::White)),
            ]));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hilo_core::session::{Session, SessionMeta};
    use ratatui::layout::Rect;
    use std::path::PathBuf;

    fn state() -> TuiState {
        TuiState::from_session(&Session::new(SessionMeta::new(
            PathBuf::from("/repo"),
            "local",
            "qwen",
        )))
    }

    #[test]
    fn compaction_divider_spans_the_transcript_width() {
        let mut state = state();
        state.entries.push(TranscriptEntry::new(
            Speaker::Divider,
            "Compaction - 100K in - 1K out",
        ));
        let composed = compose(&state, 48);
        let line = composed
            .lines
            .iter()
            .find(|line| {
                line.spans
                    .iter()
                    .any(|span| span.content.contains("Compaction - 100K in - 1K out"))
            })
            .expect("divider line");
        let text: String = line
            .spans
            .iter()
            .map(|span| span.content.as_ref())
            .collect();
        assert!(text.contains("Compaction - 100K in - 1K out"));
        assert!(text.starts_with('─') && text.ends_with('─'));
        assert_eq!(text.chars().count(), 48);
    }

    #[test]
    fn click_maps_to_the_entry_drawn_under_the_pointer() {
        let mut state = state();
        state
            .entries
            .push(TranscriptEntry::new(Speaker::User, "question"));
        state
            .entries
            .push(TranscriptEntry::new(Speaker::Tool, "bash\necho hi"));
        state
            .entries
            .push(TranscriptEntry::new(Speaker::Reasoning, "plan\ndetails"));
        let area = Rect::new(0, 2, 80, 20);
        let layout = layout(&state, area);
        // Rows: user 0, separator 1, tool 2, separator 3, reasoning 4.
        assert_eq!(layout.entry_at(5, area.y), Some(0));
        assert_eq!(layout.entry_at(5, area.y + 1), None);
        assert_eq!(layout.entry_at(5, area.y + 2), Some(1));
        assert_eq!(layout.entry_at(5, area.y + 3), None);
        assert_eq!(layout.entry_at(5, area.y + 4), Some(2));
        // Outside the transcript area and on the scrollbar column.
        assert_eq!(layout.entry_at(5, area.y - 1), None);
        assert_eq!(layout.entry_at(area.x + area.width - 1, area.y + 2), None);
    }

    #[test]
    fn expanding_a_card_shifts_the_hit_regions_below_it() {
        let mut state = state();
        state
            .entries
            .push(TranscriptEntry::new(Speaker::User, "question"));
        state.entries.push(TranscriptEntry::new(
            Speaker::Tool,
            "bash\nline one\nline two",
        ));
        state
            .entries
            .push(TranscriptEntry::new(Speaker::Reasoning, "plan\ndetails"));
        let area = Rect::new(0, 2, 80, 20);

        let collapsed = layout(&state, area);
        assert_eq!(collapsed.entry_at(5, area.y + 4), Some(2));

        state.entries[1].expanded = true;
        let expanded = layout(&state, area);
        assert_eq!(expanded.entry_at(5, area.y + 2), Some(1));
        assert_eq!(expanded.entry_at(5, area.y + 3), Some(1));
        assert_eq!(expanded.entry_at(5, area.y + 4), Some(1));
        assert_eq!(expanded.entry_at(5, area.y + 6), Some(2));
    }

    #[test]
    fn wrapped_and_scrolled_content_maps_to_the_visible_entry() {
        let mut state = state();
        state.entries.push(TranscriptEntry::new(
            Speaker::User,
            "this is a long question that wraps across several lines",
        ));
        state
            .entries
            .push(TranscriptEntry::new(Speaker::Tool, "bash\necho hi"));
        let tall = Rect::new(0, 2, 20, 20);
        let top = layout(&state, tall);
        let tool = top
            .regions
            .iter()
            .find(|region| region.entry_index == 1)
            .unwrap();
        assert!(
            tool.start > 2,
            "the wrapped user line should span multiple rows"
        );
        assert_eq!(top.entry_at(5, tall.y + tool.start as u16), Some(1));

        let short = Rect::new(0, 2, 20, 4);
        let bottom = layout(&state, short);
        assert!(bottom.offset > 0);
        let visible = bottom
            .regions
            .iter()
            .find(|region| {
                region.end > bottom.offset && region.start < bottom.offset + short.height as usize
            })
            .unwrap();
        let screen_row = (visible.start.max(bottom.offset) - bottom.offset) as u16 + short.y;
        assert_eq!(bottom.entry_at(5, screen_row), Some(visible.entry_index));

        state.scroll_from_bottom = 100;
        let scrolled_to_top = layout(&state, short);
        assert_eq!(scrolled_to_top.offset, 0);
        assert_eq!(scrolled_to_top.entry_at(5, short.y), Some(0));
    }

    #[test]
    fn user_and_reasoning_cards_use_background_colors() {
        let mut state = state();
        state
            .entries
            .push(TranscriptEntry::new(Speaker::User, "question"));
        let mut reasoning = TranscriptEntry::new(Speaker::Reasoning, "plan\ndetails");
        reasoning.expanded = true;
        state.entries.push(reasoning);

        let composed = compose(&state, 40);
        let user = &composed.lines[0].spans[0];
        assert_eq!(user.style.bg, Some(USER_MESSAGE_BACKGROUND));
        assert_eq!(user.style.fg, Some(Color::White));

        // Lines: user 0, separator 1, reasoning header 2, detail 3.
        let reasoning_header = &composed.lines[2].spans[0];
        assert_eq!(reasoning_header.style.bg, Some(REASONING_BACKGROUND));
        assert_eq!(reasoning_header.style.fg, Some(Color::White));

        let reasoning_detail = &composed.lines[3].spans[0];
        assert_eq!(reasoning_detail.style.bg, Some(REASONING_BACKGROUND));
        assert_eq!(reasoning_detail.style.fg, Some(Color::White));
    }

    #[test]
    fn card_backgrounds_fill_wrapped_rows_to_the_content_width() {
        use ratatui::{Terminal, backend::TestBackend};

        let mut state = state();
        state.entries.push(TranscriptEntry::new(
            Speaker::Reasoning,
            "a deliberately long thinking summary that wraps across several rows",
        ));
        state.entries.push(TranscriptEntry::new(
            Speaker::User,
            "this is a long user message that also wraps across several rows",
        ));
        state.entries.push(TranscriptEntry::new(
            Speaker::Reasoning,
            "another long thinking summary that wraps across multiple rows",
        ));

        let width = 24;
        let height = 20;
        let area = Rect::new(0, 0, width, height);
        let layout = layout(&state, area);
        assert!(
            layout
                .background_regions
                .iter()
                .any(|region| region.color == REASONING_BACKGROUND)
        );
        assert!(
            layout
                .background_regions
                .iter()
                .any(|region| region.color == USER_MESSAGE_BACKGROUND)
        );

        let backend = TestBackend::new(width, height);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| {
                transcript(frame, area, &state);
            })
            .unwrap();
        let buffer = terminal.backend().buffer();

        let view_end = layout.offset + height as usize;
        for region in &layout.background_regions {
            let start = region.start.max(layout.offset);
            let end = region.end.min(view_end);
            assert!(start < end, "card background should intersect the viewport");
            for row in start..end {
                for column in 0..width - 1 {
                    let cell = buffer.cell((column, (row - layout.offset) as u16)).unwrap();
                    assert_eq!(
                        cell.bg, region.color,
                        "row {row} column {column} should have the card background"
                    );
                }
            }
        }
    }
}
