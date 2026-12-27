//! Cached block construction for transcript entries and empty state.

use std::sync::{Arc, LazyLock};

use ratatui::{
    style::{Color, Style},
    text::{Line, Span},
};

use crate::theme;
use crate::tui::state::{Speaker, TranscriptEntry, TuiState};
use crate::tui::widgets::scrollable;

use super::text::{append_entry, append_text};

/// Cached rendering for one transcript entry. Tool cards that are still
/// running are rendered fresh each frame because they show a spinner and
/// elapsed time; every other entry is only re-rendered when its content or
/// presentation flags change or the transcript width changes.
pub(super) struct CachedEntry {
    key: EntryVisualKey,
    pub(super) lines: Arc<[Line<'static>]>,
    heights: Arc<[usize]>,
    height: usize,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct EntryVisualKey {
    revision: u64,
    expanded: bool,
    tool_running: bool,
    tool_error: bool,
    tool_pending_approval: bool,
    tool_cancelled: bool,
    tool_depth: usize,
    has_ui_detail: bool,
}

/// Per-state transcript render cache. Lives behind a `RefCell` on [`TuiState`]
/// so render helpers can keep their `&TuiState` signature.
#[derive(Default)]
pub(crate) struct TranscriptCache {
    pub(super) width: u16,
    pub(super) entries: Vec<CachedEntry>,
}

impl TranscriptCache {
    pub(crate) fn invalidate(&mut self) {
        self.entries.clear();
    }
}

pub(super) struct Block {
    pub(super) owner: Option<usize>,
    pub(super) background: Option<Color>,
    pub(super) lines: Arc<[Line<'static>]>,
    pub(super) heights: Arc<[usize]>,
    pub(super) height: usize,
}

fn entry_visual_key(entry: &TranscriptEntry) -> EntryVisualKey {
    EntryVisualKey {
        revision: entry.revision,
        expanded: entry.expanded,
        tool_running: entry.tool_running,
        tool_error: entry.tool_error,
        tool_pending_approval: entry.tool_pending_approval,
        tool_cancelled: entry.tool_cancelled,
        tool_depth: entry.tool_depth,
        has_ui_detail: entry.ui_detail.is_some(),
    }
}

pub(super) fn rendered_lines(
    lines: Vec<Line<'static>>,
    width: u16,
) -> (Arc<[Line<'static>]>, Arc<[usize]>, usize) {
    let heights: Vec<usize> = lines
        .iter()
        .map(|line| scrollable::line_height(line, width))
        .collect();
    let height = heights.iter().sum();
    (Arc::from(lines), Arc::from(heights), height)
}

pub(super) fn blank_block() -> Block {
    static LINES: LazyLock<Arc<[Line<'static>]>> = LazyLock::new(|| Arc::from([Line::from("")]));
    static HEIGHTS: LazyLock<Arc<[usize]>> = LazyLock::new(|| Arc::from([1usize]));
    Block {
        owner: None,
        background: None,
        lines: Arc::clone(&LINES),
        heights: Arc::clone(&HEIGHTS),
        height: 1,
    }
}

pub(super) fn text_block(
    speaker: Speaker,
    text: &str,
    expanded: bool,
    width: u16,
    owner: Option<usize>,
    background: Option<Color>,
) -> Block {
    let mut lines = Vec::new();
    append_text(&mut lines, speaker, text, expanded, width as usize);
    let (lines, heights, height) = rendered_lines(lines, width);
    Block {
        owner,
        background,
        lines,
        heights,
        height,
    }
}

pub(super) fn build_blocks(state: &TuiState, width: u16) -> Vec<Block> {
    let mut cache = state.transcript_cache.borrow_mut();
    if cache.width != width {
        cache.entries.clear();
        cache.width = width;
    }
    cache.entries.truncate(state.entries.len());
    let mut blocks = Vec::new();
    for (index, entry) in state.entries.iter().enumerate() {
        if index > 0 {
            blocks.push(blank_block());
        }
        let key = entry_visual_key(entry);
        // Running tool cards animate every tick, so recompute only them.
        let cached = if entry.tool_running {
            None
        } else {
            cache
                .entries
                .get(index)
                .filter(|cached| cached.key == key)
                .map(|cached| {
                    (
                        Arc::clone(&cached.lines),
                        Arc::clone(&cached.heights),
                        cached.height,
                    )
                })
        };
        let (lines, heights, height) = match cached {
            Some(cached) => cached,
            None => {
                let mut rendered = Vec::new();
                append_entry(&mut rendered, entry, state.tick, width as usize);
                let (lines, heights, height) = rendered_lines(rendered, width);
                let updated = CachedEntry {
                    key,
                    lines: Arc::clone(&lines),
                    heights: Arc::clone(&heights),
                    height,
                };
                if index == cache.entries.len() {
                    cache.entries.push(updated);
                } else {
                    cache.entries[index] = updated;
                }
                (lines, heights, height)
            }
        };
        let background = if state.is_entry_selected(index) {
            Some(theme::selection_background())
        } else {
            match entry.speaker {
                Speaker::User => Some(theme::user_background()),
                Speaker::Reasoning => Some(theme::reasoning_background()),
                _ => None,
            }
        };
        blocks.push(Block {
            owner: Some(index),
            background,
            lines,
            heights,
            height,
        });
    }
    if state.show_reasoning && !state.reasoning.is_empty() {
        blocks.push(text_block(
            Speaker::Reasoning,
            &state.reasoning,
            false,
            width,
            None,
            Some(theme::reasoning_background()),
        ));
    }
    if !state.streaming.is_empty() {
        blocks.push(text_block(
            Speaker::Assistant,
            &state.streaming,
            false,
            width,
            None,
            None,
        ));
    }
    if blocks.is_empty() {
        let mut lines = vec![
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
        if state.context_files.is_empty() {
            lines.push(Line::from(Span::styled(
                "  No project instruction files loaded",
                Style::default().fg(theme::muted()),
            )));
        } else {
            lines.extend(state.context_files.iter().map(|file| {
                Line::from(Span::styled(
                    format!("  {file}"),
                    Style::default().fg(theme::muted()),
                ))
            }));
        }
        let (lines, heights, height) = rendered_lines(lines, width);
        blocks.push(Block {
            owner: None,
            background: None,
            lines,
            heights,
            height,
        });
    }
    blocks
}
