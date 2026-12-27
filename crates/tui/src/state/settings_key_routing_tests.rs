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
fn settings_navigation_wins_over_composer_history_and_transcript_focus() {
    let mut state = state();
    state.prompt_history = vec!["old prompt".into()];
    state.settings.open = true;
    state.settings.selected = 3;

    press(&mut state, KeyCode::Up);
    assert_eq!(state.settings.selected, 2);
    assert!(state.input.is_empty(), "settings must not recall history");
    assert_eq!(state.history_index, None);

    press(&mut state, KeyCode::Down);
    assert_eq!(state.settings.selected, 3);
    assert!(state.input.is_empty());
    assert_eq!(state.history_index, None);

    // A focusable transcript entry must not steal navigation either.
    state.prompt_history.clear();
    state
        .entries
        .push(TranscriptEntry::new(Speaker::Tool, "read file"));
    state.settings.selected = 4;
    press(&mut state, KeyCode::Up);
    assert_eq!(state.settings.selected, 3);
    assert!(!state.transcript_focus);
}

#[test]
fn settings_still_handles_escape_save_and_edit_clear() {
    let mut state = state();
    state.settings.open = true;
    state.settings.selected = 0;
    state.settings.editing = Some("example".into());
    let _ = state.handle_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
    assert_eq!(state.settings.editing.as_deref(), Some(""));

    state.settings.editing = None;
    state.settings.values.base_url = "http://localhost:11434".into();
    let action = state.handle_key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL));
    assert!(matches!(action, Action::SaveSettings(_)));

    press(&mut state, KeyCode::Esc);
    assert!(!state.settings.open);
}
