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

fn press_mod(state: &mut TuiState, code: KeyCode, modifiers: KeyModifiers) -> Action {
    state.handle_key(KeyEvent::new(code, modifiers))
}

fn type_text(state: &mut TuiState, text: &str) {
    for character in text.chars() {
        press(state, KeyCode::Char(character));
    }
}

fn ctrl(state: &mut TuiState, character: char) {
    press_mod(state, KeyCode::Char(character), KeyModifiers::CONTROL);
}

#[test]
fn typing_run_undoes_and_redoes_as_one_step() {
    let mut state = state();
    type_text(&mut state, "hello");
    assert_eq!(state.input, "hello");
    assert_eq!(state.cursor, 5);

    ctrl(&mut state, 'z');
    assert_eq!(state.input, "");
    assert_eq!(state.cursor, 0);
    assert_eq!(state.status, "undo");

    press_mod(
        &mut state,
        KeyCode::Char('z'),
        KeyModifiers::CONTROL | KeyModifiers::SHIFT,
    );
    assert_eq!(state.input, "hello");
    assert_eq!(state.cursor, 5);
    assert_eq!(state.status, "redo");

    ctrl(&mut state, 'z');
    assert_eq!(state.input, "");
    ctrl(&mut state, 'r');
    assert_eq!(state.input, "hello");

    ctrl(&mut state, 'z');
    type_text(&mut state, "x");
    assert_eq!(state.input, "x");
    ctrl(&mut state, 'r');
    assert_eq!(state.input, "x", "a fresh edit clears the redo stack");
    assert_eq!(state.status, "nothing to redo");
}

#[test]
fn consecutive_deletions_group_but_new_typing_does_not() {
    let mut state = state();
    type_text(&mut state, "abc");
    press(&mut state, KeyCode::Backspace);
    press(&mut state, KeyCode::Backspace);
    assert_eq!(state.input, "a");

    ctrl(&mut state, 'z');
    assert_eq!(state.input, "abc");
    assert_eq!(state.cursor, 3);
    ctrl(&mut state, 'z');
    assert_eq!(state.input, "");
    ctrl(&mut state, 'r');
    assert_eq!(state.input, "abc");
    ctrl(&mut state, 'r');
    assert_eq!(state.input, "a");
}

#[test]
fn cursor_movement_breaks_the_typing_undo_group() {
    let mut state = state();
    type_text(&mut state, "hello");
    press(&mut state, KeyCode::Left);
    press(&mut state, KeyCode::Left);
    assert_eq!(state.cursor, 3);
    type_text(&mut state, "X");
    assert_eq!(state.input, "helXlo");
    assert_eq!(state.cursor, 4);

    ctrl(&mut state, 'z');
    assert_eq!(state.input, "hello");
    assert_eq!(state.cursor, 3);
    ctrl(&mut state, 'z');
    assert_eq!(state.input, "");
}

#[test]
fn word_motion_steps_over_words_punctuation_and_unicode() {
    let mut state = state();
    state.input = "foo bar.baz  qux".into();
    state.cursor = state.input.chars().count();

    press_mod(&mut state, KeyCode::Left, KeyModifiers::CONTROL);
    assert_eq!(state.cursor, 13, "start of qux");
    press_mod(&mut state, KeyCode::Left, KeyModifiers::ALT);
    assert_eq!(state.cursor, 8, "start of baz");
    press_mod(&mut state, KeyCode::Left, KeyModifiers::CONTROL);
    assert_eq!(state.cursor, 7, "the dot is its own punctuation run");
    press_mod(&mut state, KeyCode::Left, KeyModifiers::CONTROL);
    assert_eq!(state.cursor, 4, "start of bar");
    press_mod(&mut state, KeyCode::Left, KeyModifiers::CONTROL);
    assert_eq!(state.cursor, 0, "start of foo");

    press_mod(&mut state, KeyCode::Right, KeyModifiers::CONTROL);
    assert_eq!(state.cursor, 3, "end of foo");
    press_mod(&mut state, KeyCode::Right, KeyModifiers::ALT);
    assert_eq!(state.cursor, 7, "end of bar");
    press_mod(&mut state, KeyCode::Right, KeyModifiers::CONTROL);
    assert_eq!(state.cursor, 8, "end of the dot");
    press_mod(&mut state, KeyCode::Right, KeyModifiers::CONTROL);
    assert_eq!(state.cursor, 11, "end of baz");
    press_mod(&mut state, KeyCode::Right, KeyModifiers::CONTROL);
    assert_eq!(state.cursor, 16, "end of qux");

    state.input = "héllo 世界".into();
    state.cursor = state.input.chars().count();
    press_mod(&mut state, KeyCode::Left, KeyModifiers::CONTROL);
    assert_eq!(state.cursor, 6);
    press_mod(&mut state, KeyCode::Left, KeyModifiers::CONTROL);
    assert_eq!(state.cursor, 0);
    press_mod(&mut state, KeyCode::Right, KeyModifiers::CONTROL);
    assert_eq!(state.cursor, 5);
}

#[test]
fn word_deletion_handles_backward_forward_and_ctrl_w() {
    let mut state = state();
    state.input = "foo bar.baz  qux".into();
    state.cursor = state.input.chars().count();

    press_mod(&mut state, KeyCode::Backspace, KeyModifiers::CONTROL);
    assert_eq!(state.input, "foo bar.baz  ");
    assert_eq!(state.cursor, 13);
    press_mod(&mut state, KeyCode::Backspace, KeyModifiers::ALT);
    assert_eq!(state.input, "foo bar.");
    assert_eq!(state.cursor, 8);
    ctrl(&mut state, 'w');
    assert_eq!(state.input, "foo bar");
    assert_eq!(state.cursor, 7);
    ctrl(&mut state, 'w');
    assert_eq!(state.input, "foo ");
    assert_eq!(state.cursor, 4);

    ctrl(&mut state, 'z');
    assert_eq!(state.input, "foo bar");
    assert_eq!(state.cursor, 7);

    state.input = "foo bar".into();
    state.cursor = 0;
    press_mod(&mut state, KeyCode::Delete, KeyModifiers::CONTROL);
    assert_eq!(state.input, " bar");
    assert_eq!(state.cursor, 0);
    press_mod(&mut state, KeyCode::Delete, KeyModifiers::ALT);
    assert_eq!(state.input, "");
    ctrl(&mut state, 'z');
    assert_eq!(state.input, " bar");
    ctrl(&mut state, 'z');
    assert_eq!(state.input, "foo bar");
}

#[test]
fn plain_delete_removes_forward_and_is_undoable() {
    let mut state = state();
    state.input = "abc".into();
    state.cursor = 1;
    press(&mut state, KeyCode::Delete);
    assert_eq!(state.input, "ac");
    assert_eq!(state.cursor, 1);
    ctrl(&mut state, 'z');
    assert_eq!(state.input, "abc");
    assert_eq!(state.cursor, 1);

    // Delete at the end is a no-op and does not add an undo step.
    state.cursor = 3;
    press(&mut state, KeyCode::Delete);
    assert_eq!(state.input, "abc");
    assert!(state.undo_stack.is_empty());
    assert_eq!(state.redo_stack.len(), 1, "no-op delete kept redo intact");
}

#[test]
fn paste_placeholders_are_atomic_for_delete_and_restored_by_undo() {
    let mut state = state();
    let body = (1..=12)
        .map(|index| format!("line {index:02}"))
        .collect::<Vec<_>>()
        .join("\n");
    state.paste_text(&format!("{body}\n"));
    assert_eq!(state.paste_chunks.len(), 1);
    let token = state.input.clone();

    ctrl(&mut state, 'z');
    assert_eq!(state.input, "");
    assert!(state.paste_chunks.is_empty());
    ctrl(&mut state, 'r');
    assert_eq!(state.input, token);
    assert_eq!(state.paste_chunks.len(), 1);

    press(&mut state, KeyCode::Home);
    press(&mut state, KeyCode::Delete);
    assert_eq!(state.input, "");
    assert!(state.paste_chunks.is_empty());
    ctrl(&mut state, 'z');
    assert_eq!(state.input, token);
    assert_eq!(state.paste_chunks.len(), 1);
    assert!(matches!(press(&mut state, KeyCode::Enter), Action::Submit(prompt) if prompt == body));
    assert!(state.undo_stack.is_empty());
}

#[test]
fn escape_clear_and_history_recall_are_undoable() {
    let mut edit_state = state();
    type_text(&mut edit_state, "hello");
    press(&mut edit_state, KeyCode::Esc);
    assert_eq!(edit_state.input, "");
    ctrl(&mut edit_state, 'z');
    assert_eq!(edit_state.input, "hello");
    assert_eq!(edit_state.cursor, 5);

    let mut history_state = state();
    history_state.prompt_history = vec!["first".into(), "second".into()];
    type_text(&mut history_state, "draft");
    press(&mut history_state, KeyCode::Up);
    assert_eq!(history_state.input, "second");
    ctrl(&mut history_state, 'z');
    assert_eq!(history_state.input, "draft");
    assert_eq!(history_state.cursor, 5);
}

#[test]
fn undo_history_is_bounded_and_starts_fresh_after_submit() {
    let mut state = state();
    for index in 0..(MAX_COMPOSER_UNDO + 20) {
        press(&mut state, KeyCode::Left);
        type_text(&mut state, "x");
        press(&mut state, KeyCode::End);
        let _ = index;
    }
    assert_eq!(state.undo_stack.len(), MAX_COMPOSER_UNDO);

    state.input.clear();
    state.cursor = 0;
    state.clear_composer_undo();
    type_text(&mut state, "hello");
    assert!(
        matches!(press(&mut state, KeyCode::Enter), Action::Submit(prompt) if prompt == "hello")
    );
    ctrl(&mut state, 'z');
    assert_eq!(state.input, "");
    assert_eq!(state.status, "nothing to undo");
}
