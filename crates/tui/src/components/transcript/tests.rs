//! Transcript layout, rendering, search highlight, and cache tests.

use super::highlight::{highlight_search, match_ranges};
use super::render::compose;
use super::*;
use crate::tui::state::{Speaker, TranscriptEntry, TuiState};
use hilo_core::session::{Session, SessionMeta};
use ratatui::layout::Rect;
use std::path::PathBuf;
use std::sync::Arc;

use crate::theme;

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
fn live_reasoning_stream_stays_expanded_as_more_lines_arrive() {
    let mut state = state();
    state.show_reasoning = true;
    state.push_reasoning("plan\nfirst detail");
    let composed = compose(&state, 60);
    let text: Vec<String> = composed
        .lines
        .iter()
        .map(|line| {
            line.spans
                .iter()
                .map(|span| span.content.as_ref())
                .collect()
        })
        .collect();
    assert!(text.iter().any(|line| line.contains("plan")), "{text:?}");
    assert!(
        text.iter().any(|line| line.contains("first detail")),
        "{text:?}"
    );

    state.push_reasoning("\nsecond detail");
    let composed = compose(&state, 60);
    let text: Vec<String> = composed
        .lines
        .iter()
        .map(|line| {
            line.spans
                .iter()
                .map(|span| span.content.as_ref())
                .collect()
        })
        .collect();
    assert!(
        text.iter().any(|line| line.contains("second detail")),
        "{text:?}"
    );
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
    assert_eq!(user.style.bg, Some(theme::user_background()));
    assert_eq!(user.style.fg, Some(theme::strong()));

    // Lines: user 0, separator 1, reasoning header 2, detail 3.
    let reasoning_header = &composed.lines[2].spans[0];
    assert_eq!(
        reasoning_header.style.bg,
        Some(theme::reasoning_background())
    );
    assert_eq!(reasoning_header.style.fg, Some(theme::strong()));

    let reasoning_detail = &composed.lines[3].spans[0];
    assert_eq!(
        reasoning_detail.style.bg,
        Some(theme::reasoning_background())
    );
    assert_eq!(reasoning_detail.style.fg, Some(theme::strong()));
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
            .any(|region| region.color == theme::reasoning_background())
    );
    assert!(
        layout
            .background_regions
            .iter()
            .any(|region| region.color == theme::user_background())
    );

    let backend = TestBackend::new(width, height);
    let mut terminal = Terminal::new(backend).unwrap();
    terminal
        .draw(|frame| {
            transcript(frame, area, &mut state);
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
#[test]
fn transcript_cache_reuses_unchanged_entries_and_refreshes_mutated_ones() {
    let mut state = state();
    state
        .entries
        .push(TranscriptEntry::new(Speaker::User, "question"));
    state.entries.push(TranscriptEntry::new(
        Speaker::Tool,
        "bash\n{\"command\":\"echo hi\"}",
    ));
    let area = Rect::new(0, 0, 60, 10);

    let _ = layout(&state, area);
    let user_lines = Arc::clone(&state.transcript_cache.borrow().entries[0].lines);
    let tool_lines = Arc::clone(&state.transcript_cache.borrow().entries[1].lines);

    let _ = layout(&state, area);
    let cache = state.transcript_cache.borrow();
    assert!(Arc::ptr_eq(&user_lines, &cache.entries[0].lines));
    assert!(Arc::ptr_eq(&tool_lines, &cache.entries[1].lines));
    drop(cache);

    state.entries[1].tool_error = true;
    let _ = layout(&state, area);
    let cache = state.transcript_cache.borrow();
    assert!(Arc::ptr_eq(&user_lines, &cache.entries[0].lines));
    assert!(!Arc::ptr_eq(&tool_lines, &cache.entries[1].lines));
}

#[test]
fn search_highlights_text_and_marks_the_active_match() {
    let mut state = state();
    state
        .entries
        .push(TranscriptEntry::new(Speaker::User, "first needle"));
    state
        .entries
        .push(TranscriptEntry::new(Speaker::Assistant, "second needle"));
    state.search_query = "NEEDLE".into();
    state.search_matches = vec![0, 1];
    state.search_match_index = 1;
    let mut composed = compose(&state, 60);
    highlight_search(&mut composed, &state);
    let line_for = |needle: &str| {
        composed
            .lines
            .iter()
            .find(|line| line.spans.iter().any(|span| span.content.contains(needle)))
            .unwrap()
    };
    let first = line_for("needle");
    let first_hit = first
        .spans
        .iter()
        .find(|span| span.content.eq_ignore_ascii_case("needle"))
        .unwrap();
    assert_eq!(first_hit.style.bg, Some(theme::warning()));
    assert_eq!(first_hit.style.fg, Some(theme::on_accent()));

    // The active match is the second entry; its highlighted word uses accent.
    let highlighted: Vec<_> = composed
        .lines
        .iter()
        .flat_map(|line| line.spans.iter())
        .filter(|span| span.content.eq_ignore_ascii_case("needle"))
        .collect();
    assert_eq!(highlighted.len(), 2);
    assert!(
        highlighted
            .iter()
            .any(|span| span.style.bg == Some(theme::accent()))
    );
}

#[test]
fn rendering_consumes_search_scroll_target_and_brings_entry_into_view() {
    use ratatui::{Terminal, backend::TestBackend};

    let mut state = state();
    for index in 0..20 {
        state.entries.push(TranscriptEntry::new(
            Speaker::User,
            format!("message {index}"),
        ));
    }
    state.scroll_from_bottom = 0;
    state.search_query = "message 4".into();
    state.search_matches = vec![4];
    state.search_match_index = 0;
    state.scroll_to_entry = Some(4);
    let backend = TestBackend::new(60, 8);
    let mut terminal = Terminal::new(backend).unwrap();
    terminal
        .draw(|frame| {
            let area = Rect::new(0, 0, 60, 6);
            transcript(frame, area, &mut state);
        })
        .unwrap();
    assert!(state.scroll_to_entry.is_none());
    assert!(
        state.scroll_from_bottom > 0,
        "the matched entry should scroll the view away from the bottom"
    );
    let layout = layout(&state, Rect::new(0, 0, 60, 6));
    let region = layout
        .regions
        .iter()
        .find(|region| region.entry_index == 4)
        .unwrap();
    assert!(region.end > layout.offset);
    assert!(region.start < layout.offset + 6);
}

#[test]
fn assistant_markdown_tables_render_in_transcript() {
    let mut state = state();
    state.entries.push(TranscriptEntry::new(
        Speaker::Assistant,
        "| Name | Count |\n| --- | ---: |\n| a | 42 |",
    ));
    let composed = compose(&state, 80);
    let texts: Vec<String> = composed
        .lines
        .iter()
        .map(|line| {
            line.spans
                .iter()
                .map(|span| span.content.as_ref())
                .collect()
        })
        .collect();
    assert!(texts.iter().any(|text| text.starts_with('┌')), "{texts:?}");
    assert!(texts.iter().any(|text| text.contains("Name")));
    assert!(texts.iter().any(|text| text.contains("42")));
    assert!(texts.iter().any(|text| text.starts_with('└')), "{texts:?}");
}

#[test]
fn match_ranges_are_case_insensitive_and_non_overlapping() {
    assert_eq!(match_ranges("Needle needle NEEDLE", "needle").len(), 3);
    assert_eq!(match_ranges("aaaa", "aa"), vec![(0, 2), (2, 4)]);
    assert!(match_ranges("hello", "").is_empty());
    assert!(match_ranges("hello", "xyz").is_empty());
}
