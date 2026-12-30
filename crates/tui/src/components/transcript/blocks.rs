//! Cached block construction for transcript entries and empty state.

use std::sync::{Arc, LazyLock};

use ratatui::{
    style::{Color, Style},
    text::{Line, Span},
};

use crate::theme;
use crate::tui::components::logo;
use crate::tui::state::{Speaker, ToolStatus, TranscriptEntry, TuiState};
use crate::tui::widgets::scrollable;

use super::text::{append_entry_nested, append_text};
use crate::tui::components::tool_card;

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
    tool_status: Option<ToolStatus>,
    tool_depth: usize,
    has_payload: bool,
    /// Whether the card's ancestors are open. Toggling a parent re-renders the
    /// children, so visibility belongs in the cache key.
    visible: bool,
}

/// Resolve how a tool card sits in the call tree. Children of a collapsed (or
/// unknown) parent are hidden; a visible card's depth is its recorded depth.
fn nesting_for(entries: &[TranscriptEntry], index: usize) -> tool_card::Nesting {
    let entry = &entries[index];
    if entry.speaker != Speaker::Tool || entry.tool_depth == 0 {
        return tool_card::Nesting::ROOT;
    }
    let mut visible = true;
    let mut parent = entry.tool_parent_id.as_deref();
    while let Some(parent_id) = parent {
        let Some(parent_index) = entries
            .iter()
            .position(|candidate| candidate.tool_call_id.as_deref() == Some(parent_id))
        else {
            break;
        };
        let parent_entry = &entries[parent_index];
        if !parent_entry.expanded {
            visible = false;
            break;
        }
        parent = parent_entry.tool_parent_id.as_deref();
    }
    tool_card::Nesting {
        depth: entry.tool_depth,
        visible,
    }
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

fn entry_visual_key(entry: &TranscriptEntry, visible: bool) -> EntryVisualKey {
    EntryVisualKey {
        revision: entry.revision,
        expanded: entry.expanded,
        tool_status: entry.tool_status,
        tool_depth: entry.tool_depth,
        has_payload: entry.tool_payload.is_some(),
        visible,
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
    // The logo is the first scrollable transcript block, so it scrolls away
    // once the conversation fills the viewport.
    let logo = logo::logo_lines(width as usize);
    let (logo_lines, logo_heights, logo_height) = rendered_lines(logo, width);
    blocks.push(Block {
        owner: None,
        background: None,
        lines: logo_lines,
        heights: logo_heights,
        height: logo_height,
    });
    blocks.push(blank_block());
    for (index, entry) in state.entries.iter().enumerate() {
        if index > 0 {
            blocks.push(blank_block());
        }
        let nesting = nesting_for(&state.entries, index);
        // Hidden children of a collapsed parent occupy no rows.
        if entry.speaker == Speaker::Tool && !nesting.visible {
            blocks.pop();
            continue;
        }
        let key = entry_visual_key(entry, nesting.visible);
        // Running tool cards animate every tick, so recompute only them.
        let running = entry.speaker == Speaker::Tool && entry.tool_status().is_active();
        let cached = if running {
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
                append_entry_nested(&mut rendered, entry, state.tick, width as usize, nesting);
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
                Speaker::Tool => Some(tool_card::background(entry)),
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
            true,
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
    if let Some(subagent) = &state.subagent {
        if !state.entries.is_empty() || !state.streaming.is_empty() {
            blocks.push(blank_block());
        }
        let lines =
            crate::tui::components::subagent::card_lines(subagent, state.tick, width as usize);
        let (lines, heights, height) = rendered_lines(lines, width);
        blocks.push(Block {
            owner: None,
            background: Some(theme::tool_running_background()),
            lines,
            heights,
            height,
        });
    }
    let has_content = !state.entries.is_empty()
        || !state.streaming.is_empty()
        || state.subagent.is_some()
        || (state.show_reasoning && !state.reasoning.is_empty());
    if !has_content {
        let mut lines = vec![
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
