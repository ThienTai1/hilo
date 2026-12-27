use super::*;
use hilo_core::session::{Session, SessionMeta};
use std::path::PathBuf;

fn state() -> TuiState {
    TuiState::from_session(&Session::new(SessionMeta::new(
        PathBuf::from("/repo"),
        "local",
        "qwen",
    )))
}

fn press(state: &mut TuiState, code: KeyCode) -> Action {
    state.handle_key(KeyEvent::new(code, KeyModifiers::NONE))
}

#[test]
fn normalizes_line_endings_tabs_controls_and_trailing_newlines() {
    assert_eq!(
        normalize_pasted_text("a\r\nb\rc\td\u{7}e\n\n"),
        "a\nb\nc    de"
    );
    assert_eq!(normalize_pasted_text(""), "");
    assert_eq!(normalize_pasted_text("\r\n"), "");
}

#[test]
fn small_paste_inserts_at_cursor_and_preserves_newlines() {
    let mut state = state();
    state.input = "hello world".into();
    state.cursor = 5;
    state.paste_text(" big\r\nline");
    assert_eq!(state.input, "hello big\nline world");
    assert_eq!(state.cursor, 14);
    assert!(state.paste_chunks.is_empty());
}

#[test]
fn large_paste_becomes_a_placeholder_and_expands_on_submit() {
    let mut state = state();
    let body = (1..=12)
        .map(|index| format!("line {index:02}"))
        .collect::<Vec<_>>()
        .join("\n");
    state.paste_text(&format!("{body}\n"));
    assert_eq!(state.paste_chunks.len(), 1);
    assert!(state.input.starts_with("[Pasted text #1 · 12 lines"));
    assert!(state.input.chars().count() < 80);
    assert!(state.status.contains("expands on send"));

    let action = press(&mut state, KeyCode::Enter);
    assert!(matches!(action, Action::Submit(prompt) if prompt == body));
    assert!(state.input.is_empty());
    assert!(state.paste_chunks.is_empty());
}

#[test]
fn large_paste_steered_while_running_expands_before_steering() {
    let mut state = state();
    state.running = true;
    let body = "x".repeat(LARGE_PASTE_CHARS + 50);
    state.paste_text(&body);
    assert_eq!(state.paste_chunks.len(), 1);
    assert!(
        matches!(press(&mut state, KeyCode::Enter), Action::Steer(prompt) if prompt == body),
        "running Enter steers rather than submits"
    );
    assert_eq!(state.pending_steering, vec![body]);
    assert!(state.prompt_queue.is_empty());
    assert!(state.input.is_empty());
    assert!(state.paste_chunks.is_empty());
}

#[test]
fn backspace_removes_a_placeholder_atomically_and_escape_clears_it() {
    let mut state = state();
    let body = "z".repeat(LARGE_PASTE_CHARS + 1);
    state.paste_text(&body);
    assert!(state.input.starts_with("[Pasted text #1"));
    press(&mut state, KeyCode::Char('!'));
    assert!(state.input.ends_with('!'));
    press(&mut state, KeyCode::Backspace);
    assert!(state.input.starts_with("[Pasted text #1"));
    press(&mut state, KeyCode::Backspace);
    assert!(state.input.is_empty());
    assert!(state.paste_chunks.is_empty());

    state.paste_text(&body);
    assert_eq!(state.paste_chunks.len(), 1);
    press(&mut state, KeyCode::Esc);
    assert!(state.input.is_empty());
    assert!(state.paste_chunks.is_empty());
}

#[test]
fn oversized_paste_is_ignored_with_a_status_message() {
    let mut state = state();
    let huge = "a".repeat(MAX_PASTE_CHARS + 1);
    state.paste_text(&huge);
    assert!(state.input.is_empty());
    assert!(state.paste_chunks.is_empty());
    assert!(state.status.contains("exceeds"));
}

#[test]
fn paste_routes_to_active_single_line_text_fields() {
    // Rename dialog preserves cursor position and flattens newlines.
    let mut rename_state = state();
    rename_state.input = "/rename".into();
    press(&mut rename_state, KeyCode::Enter);
    press(&mut rename_state, KeyCode::Left);
    rename_state.paste_text("big\r\nname");
    let rename = rename_state.rename.as_ref().expect("rename dialog open");
    assert_eq!(rename.input, "big name");
    assert_eq!(rename.cursor, 8);

    // Session picker filter accepts pasted text only while filtering.
    let mut picker_state = state();
    let mut meta = SessionMeta::new(PathBuf::from("/repo"), "local", "qwen");
    meta.id = "aaaa1111".into();
    meta.title = Some("Needle session".into());
    picker_state.open_session_picker(vec![meta]);
    picker_state.paste_text("Needle");
    assert!(picker_state.session_filter.is_empty());
    press(&mut picker_state, KeyCode::Char('/'));
    picker_state.paste_text("Needle\r\n");
    assert_eq!(picker_state.session_filter, "Needle");
    assert_eq!(picker_state.session_picker_len(), 1);

    // Search prompt receives flattened text and updates live matches.
    let mut search_state = state();
    search_state.entries.push(TranscriptEntry::new(
        Speaker::Assistant,
        "find the needle here",
    ));
    search_state.input = "/find".into();
    press(&mut search_state, KeyCode::Enter);
    assert!(search_state.search_open);
    search_state.paste_text("need\r\nle");
    assert_eq!(search_state.search_query, "need le");
    assert!(search_state.search_matches.is_empty());

    // Settings text editing accepts text, number editing keeps digits only.
    let mut settings_state = state();
    settings_state.input = "/settings".into();
    press(&mut settings_state, KeyCode::Enter);
    assert!(settings_state.settings.open);
    press(&mut settings_state, KeyCode::Enter);
    settings_state.paste_text("gpt\r\n4");
    assert_eq!(settings_state.settings.editing.as_deref(), Some("gpt 4"));
    press(&mut settings_state, KeyCode::Esc);
    let numeric_row = settings_state
        .settings
        .rows()
        .iter()
        .position(|row| row.label == "max tool iterations per turn (0 = unlimited)")
        .unwrap();
    for _ in 0..numeric_row {
        press(&mut settings_state, KeyCode::Down);
    }
    press(&mut settings_state, KeyCode::Enter);
    settings_state.paste_text("x42\r\n7");
    assert_eq!(settings_state.settings.editing.as_deref(), Some("0427"));
}

#[test]
fn paste_is_ignored_while_non_text_modals_are_open() {
    let mut state = state();
    state.status_open = true;
    state.paste_text("ignored");
    assert!(state.input.is_empty());
    assert!(state.paste_chunks.is_empty());
}
