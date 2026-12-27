use super::*;
use hilo_core::session::{Session, SessionMeta};
use std::path::PathBuf;

fn press(state: &mut TuiState, code: KeyCode) -> Action {
    state.handle_key(KeyEvent::new(code, KeyModifiers::NONE))
}

fn meta(id: &str, title: Option<&str>, endpoint: &str, model: &str) -> SessionMeta {
    let mut meta = SessionMeta::new(PathBuf::from("/repo"), endpoint, model);
    meta.id = id.into();
    meta.title = title.map(str::to_string);
    meta
}

fn state_with(sessions: Vec<SessionMeta>) -> TuiState {
    let mut state = TuiState::from_session(&Session::new(SessionMeta::new(
        PathBuf::from("/repo"),
        "local",
        "qwen",
    )));
    state.open_session_picker(sessions);
    state
}

#[test]
fn filter_narrows_sessions_and_maps_selection_to_filtered_rows() {
    let mut state = state_with(vec![
        meta("aaaa1111", Some("Fix login bug"), "local", "qwen"),
        meta("bbbb2222", Some("Refactor parser"), "cloud", "gpt-test"),
        meta("cccc3333", None, "cloud", "other-model"),
    ]);
    press(&mut state, KeyCode::Char('/'));
    assert!(state.session_picker_filtering);
    for character in "parser".chars() {
        press(&mut state, KeyCode::Char(character));
    }
    assert_eq!(state.session_filter, "parser");
    let matches: Vec<&str> = state
        .session_picker_matches()
        .into_iter()
        .map(|meta| meta.id.as_str())
        .collect();
    assert_eq!(matches, vec!["bbbb2222"]);
    assert!(
        matches!(press(&mut state, KeyCode::Enter), Action::None),
        "Enter while typing filter exits filter mode without resuming"
    );
    assert!(!state.session_picker_filtering);
    assert!(state.session_picker_open);
    assert!(matches!(
        press(&mut state, KeyCode::Enter),
        Action::ResumeSession(id) if id == "bbbb2222"
    ));

    // Matching endpoint/model and clearing with Ctrl+U.
    let mut state = state_with(vec![
        meta("aaaa1111", Some("Alpha"), "local", "qwen"),
        meta("bbbb2222", Some("Beta"), "cloud", "gpt-test"),
    ]);
    press(&mut state, KeyCode::Char('/'));
    for character in "gpt".chars() {
        press(&mut state, KeyCode::Char(character));
    }
    assert_eq!(state.session_picker_len(), 1);
    for _ in 0..3 {
        press(&mut state, KeyCode::Backspace);
    }
    assert_eq!(state.session_filter, "");
    assert_eq!(state.session_picker_len(), 2);
    press(&mut state, KeyCode::Char('x'));
    state.handle_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
    assert!(state.session_filter.is_empty());
    assert!(state.session_picker_filtering);
    press(&mut state, KeyCode::Esc);
    assert!(!state.session_picker_filtering);
    assert!(state.session_picker_open);
    press(&mut state, KeyCode::Esc);
    assert!(!state.session_picker_open);
}

#[test]
fn picker_navigation_supports_home_end_and_paging_with_filter() {
    let sessions = (0..12)
        .map(|index| {
            meta(
                &format!("{:08}", index),
                Some(&format!("session {index}")),
                "local",
                "qwen",
            )
        })
        .collect();
    let mut state = state_with(sessions);
    state.session_filter = "session 1".into();
    assert_eq!(state.session_picker_len(), 3);
    press(&mut state, KeyCode::End);
    assert_eq!(state.session_picker_selected, 2);
    press(&mut state, KeyCode::Home);
    assert_eq!(state.session_picker_selected, 0);
    press(&mut state, KeyCode::PageDown);
    assert_eq!(state.session_picker_selected, 2);
    press(&mut state, KeyCode::PageUp);
    assert_eq!(state.session_picker_selected, 0);
    press(&mut state, KeyCode::Down);
    assert!(matches!(
        press(&mut state, KeyCode::Enter),
        Action::ResumeSession(id) if id == "00000010"
    ));
}

#[test]
fn delete_in_filtered_picker_targets_visible_session_and_clamps_after_reload() {
    let mut state = state_with(vec![
        meta("aaaa1111", Some("Alpha"), "local", "qwen"),
        meta("bbbb2222", Some("Beta"), "local", "qwen"),
    ]);
    state.session_filter = "beta".into();
    assert!(matches!(
        press(&mut state, KeyCode::Char('d')),
        Action::None
    ));
    assert_eq!(state.session_delete_confirm.as_deref(), Some("bbbb2222"));
    press(&mut state, KeyCode::Char('y'));
    state.reload_session_picker(vec![meta("aaaa1111", Some("Alpha"), "local", "qwen")]);
    assert_eq!(state.session_picker_len(), 0);
    assert_eq!(state.session_picker_selected, 0);
    assert!(state.session_picker_open);
    press(&mut state, KeyCode::Enter);
    assert!(matches!(press(&mut state, KeyCode::Enter), Action::None));
}

#[test]
fn rename_in_picker_targets_the_selected_saved_session() {
    let mut state = state_with(vec![
        meta("aaaa1111", Some("Alpha"), "local", "qwen"),
        meta("bbbb2222", Some("Beta"), "local", "qwen"),
    ]);
    state.session_filter = "beta".into();
    assert!(matches!(
        press(&mut state, KeyCode::Char('r')),
        Action::None
    ));
    assert_eq!(state.rename_target.as_deref(), Some("bbbb2222"));
    let dialog = state.rename.as_ref().expect("rename dialog opens");
    assert_eq!(dialog.input, "Beta");
    for _ in 0..4 {
        press(&mut state, KeyCode::Backspace);
    }
    for character in "Gamma".chars() {
        press(&mut state, KeyCode::Char(character));
    }
    assert!(matches!(
        press(&mut state, KeyCode::Enter),
        Action::RenameSavedSession { id, title } if id == "bbbb2222" && title == "Gamma"
    ));
    assert!(state.rename.is_none());
    assert!(state.rename_target.is_none());
    assert!(state.session_picker_open);

    // Cancel keeps the picker open and clears the target.
    press(&mut state, KeyCode::Char('r'));
    assert!(state.rename.is_some());
    press(&mut state, KeyCode::Esc);
    assert!(state.rename.is_none());
    assert!(state.rename_target.is_none());
    assert!(state.session_picker_open);
}
