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
    let start = |index: usize| {
        layout
            .regions
            .iter()
            .find(|region| region.entry_index == index)
            .unwrap()
            .start as u16
    };
    assert_eq!(layout.entry_at(5, area.y + start(0)), Some(0));
    assert_eq!(layout.entry_at(5, area.y + start(0) + 1), None);
    assert_eq!(layout.entry_at(5, area.y + start(1)), Some(1));
    // Bash always previews its first output line, so the block is two rows.
    assert_eq!(layout.entry_at(5, area.y + start(1) + 1), Some(1));
    assert_eq!(layout.entry_at(5, area.y + start(1) + 2), None);
    assert_eq!(layout.entry_at(5, area.y + start(2)), Some(2));
    // Outside the transcript area and on the scrollbar column.
    assert_eq!(layout.entry_at(5, area.y - 1), None);
    assert_eq!(
        layout.entry_at(area.x + area.width - 1, area.y + start(1)),
        None
    );
}

#[test]
fn expanding_a_card_shifts_the_hit_regions_below_it() {
    let mut state = state();
    state
        .entries
        .push(TranscriptEntry::new(Speaker::User, "question"));
    state.entries.push(TranscriptEntry::new(
        Speaker::Tool,
        "read\nline one\nline two",
    ));
    state
        .entries
        .push(TranscriptEntry::new(Speaker::Reasoning, "plan\ndetails"));
    let area = Rect::new(0, 2, 80, 20);

    let collapsed = layout(&state, area);
    let tool_start = collapsed
        .regions
        .iter()
        .find(|region| region.entry_index == 1)
        .unwrap()
        .start as u16;
    let reasoning_start = collapsed
        .regions
        .iter()
        .find(|region| region.entry_index == 2)
        .unwrap()
        .start;
    assert_eq!(collapsed.entry_at(5, area.y + tool_start), Some(1));
    assert_eq!(collapsed.entry_at(5, area.y + tool_start + 1), None);

    state.entries[1].expanded = true;
    let expanded = layout(&state, area);
    assert_eq!(expanded.entry_at(5, area.y + tool_start), Some(1));
    assert_eq!(expanded.entry_at(5, area.y + tool_start + 1), Some(1));
    let expanded_reasoning = expanded
        .regions
        .iter()
        .find(|region| region.entry_index == 2)
        .unwrap()
        .start;
    assert!(expanded_reasoning > reasoning_start);
    assert_eq!(
        expanded.entry_at(5, area.y + expanded_reasoning as u16),
        Some(2)
    );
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
    let user_start = scrolled_to_top
        .regions
        .iter()
        .find(|region| region.entry_index == 0)
        .unwrap()
        .start as u16;
    assert!(
        user_start >= short.height,
        "the logo fills the viewport at the top: {user_start}"
    );
    assert_eq!(scrolled_to_top.entry_at(5, short.y), None);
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
    let line_with = |needle: &str| {
        composed
            .lines
            .iter()
            .find(|line| line.spans.iter().any(|span| span.content.contains(needle)))
            .unwrap()
    };
    let user = &line_with("question").spans[0];
    assert_eq!(user.style.bg, Some(theme::user_background()));
    assert_eq!(user.style.fg, Some(theme::strong()));

    let reasoning_header = &line_with("plan").spans[0];
    assert_eq!(
        reasoning_header.style.bg,
        Some(theme::reasoning_background())
    );
    assert_eq!(reasoning_header.style.fg, Some(theme::strong()));

    let reasoning_detail = &line_with("details").spans[0];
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

    state.entries[1].tool_status = Some(crate::tui::state::ToolStatus::Failed);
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

#[test]
fn collapsed_tool_parent_hides_its_nested_children() {
    use crate::tui::state::{ToolPayload, ToolStatus};

    let mut state = state();
    let mut parent =
        TranscriptEntry::new(Speaker::Tool, "execute  {\"code\":\"read(\\\"a.txt\\\")\"}");
    parent.tool_status = Some(ToolStatus::Done);
    parent.tool_call_id = Some("exec_1".into());
    state.entries.push(parent);

    let mut child = TranscriptEntry::new(Speaker::Tool, "read  {\"path\":\"a.txt\"}");
    child.tool_status = Some(ToolStatus::Done);
    child.tool_call_id = Some("read_1".into());
    child.tool_parent_id = Some("exec_1".into());
    child.tool_depth = 1;
    child.tool_payload = Some(ToolPayload::Text {
        detail: "hello".into(),
    });
    state.entries.push(child);

    let area = Rect::new(0, 0, 80, 20);
    // Parent collapsed: the child contributes no rows, so one entry region
    // spans both entries' blocks and the child never renders.
    let collapsed = layout(&state, area);
    assert_eq!(
        collapsed.regions.len(),
        1,
        "child should be hidden: {:?}",
        collapsed.regions
    );
    let text = compose(&state, 80)
        .lines
        .iter()
        .map(|line| {
            line.spans
                .iter()
                .map(|span| span.content.as_ref())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert!(!text.contains("Read a.txt"), "{text}");

    // Expanding the parent reveals the child, indented under the trunk.
    state.entries[0].expanded = true;
    let expanded = layout(&state, area);
    assert_eq!(expanded.regions.len(), 2, "{:?}", expanded.regions);
    let text = compose(&state, 80)
        .lines
        .iter()
        .map(|line| {
            line.spans
                .iter()
                .map(|span| span.content.as_ref())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert!(text.contains("│ Read a.txt"), "{text}");
}

#[test]
fn logo_starts_the_transcript_and_scrolls_away_with_the_conversation() {
    use ratatui::{Terminal, backend::TestBackend};

    let mut state = state();
    let composed = compose(&state, 60);
    let first: String = composed.lines[0]
        .spans
        .iter()
        .map(|span| span.content.as_ref())
        .collect();
    assert!(
        first.contains('█'),
        "expected the logo block first: {first:?}"
    );

    for index in 0..20 {
        state.entries.push(TranscriptEntry::new(
            Speaker::User,
            format!("message {index}"),
        ));
    }
    let area = Rect::new(0, 0, 60, 6);
    let backend = TestBackend::new(60, 6);
    let mut terminal = Terminal::new(backend).unwrap();
    terminal
        .draw(|frame| {
            transcript(frame, area, &mut state);
        })
        .unwrap();
    let buffer = terminal.backend().buffer();
    let text: String = (0..6)
        .flat_map(|y| (0..60).map(move |x| (x, y)))
        .map(|(x, y)| buffer.cell((x, y)).unwrap().symbol())
        .collect();
    assert!(!text.contains("███"), "logo should scroll off: {text}");
    assert!(text.contains("message 19"), "{text}");
}

#[test]
fn reasoning_card_has_no_expand_chevron() {
    let mut state = state();
    state
        .entries
        .push(TranscriptEntry::new(Speaker::Reasoning, "plan\ndetails"));
    let collapsed = compose(&state, 40);
    let text = collapsed
        .lines
        .iter()
        .flat_map(|line| line.spans.iter().map(|span| span.content.as_ref()))
        .collect::<String>();
    assert!(!text.contains('▸'), "no collapsed chevron: {text}");
    assert!(!text.contains('▾'), "no expanded chevron: {text}");
    assert!(text.contains("plan"));

    state.entries[0].expanded = true;
    let expanded = compose(&state, 40);
    let text = expanded
        .lines
        .iter()
        .flat_map(|line| line.spans.iter().map(|span| span.content.as_ref()))
        .collect::<String>();
    assert!(!text.contains('▸'));
    assert!(!text.contains('▾'));
    assert!(text.contains("details"));
}

#[test]
fn running_subagent_renders_as_a_transcript_card_with_dot_animation() {
    use crate::tui::state::SubagentProgressState;
    use std::time::Instant;

    let mut state = state();
    state.subagent = Some(SubagentProgressState {
        prompt: "review workspaces dir".into(),
        role: "explore",
        target: Some("ollama/qwen2.5:latest".into()),
        tools: 1,
        errors: 0,
        started: Instant::now(),
    });
    let text_of = |state: &TuiState| {
        compose(state, 100)
            .lines
            .iter()
            .map(|line| {
                line.spans
                    .iter()
                    .map(|span| span.content.as_ref())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    };
    let text = text_of(&state);
    assert!(text.contains("subagent"), "{text}");
    assert!(!text.contains("[explore]"), "{text}");
    assert!(text.contains("review workspaces dir"), "{text}");
    assert!(text.contains("1 tools"), "{text}");

    // Advancing the tick changes the animated dot glyphs in the header.
    state.tick += 1;
    let next = text_of(&state);
    assert!(state.subagent.is_some());
    assert_ne!(text, next);
}

#[test]
fn running_subagent_card_is_visible_in_rendered_buffer() {
    use crate::tui::state::SubagentProgressState;
    use ratatui::{Terminal, backend::TestBackend};
    use std::time::Instant;

    let mut state = state();
    state.subagent = Some(SubagentProgressState {
        prompt: "review workspaces dir".into(),
        role: "explore",
        target: Some("ollama/qwen2.5:latest".into()),
        tools: 1,
        errors: 0,
        started: Instant::now(),
    });
    let area = Rect::new(0, 0, 80, 10);
    let backend = TestBackend::new(80, 10);
    let mut terminal = Terminal::new(backend).unwrap();
    terminal
        .draw(|frame| {
            transcript(frame, area, &mut state);
        })
        .unwrap();
    let buffer = terminal.backend().buffer();
    let text: String = (0..10)
        .flat_map(|y| (0..80).map(move |x| (x, y)))
        .map(|(x, y)| buffer.cell((x, y)).unwrap().symbol())
        .collect();
    assert!(text.contains("subagent"), "{text}");
    assert!(text.contains("review workspaces"), "{text}");
}
