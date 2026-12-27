use super::*;
use hilo_core::session::{Session, SessionMeta};
use std::path::PathBuf;

fn press(state: &mut TuiState, code: KeyCode) -> Action {
    state.handle_key(KeyEvent::new(code, KeyModifiers::NONE))
}

fn state() -> TuiState {
    TuiState::from_session(&Session::new(SessionMeta::new(
        PathBuf::from("/repo"),
        "local",
        "qwen",
    )))
}

#[test]
fn enter_queues_messages_while_a_turn_is_running() {
    let mut s = state();
    s.running = true;
    s.input = "first follow-up".into();
    assert!(matches!(press(&mut s, KeyCode::Enter), Action::None));
    assert!(s.input.is_empty());
    assert_eq!(s.prompt_queue, vec!["first follow-up".to_string()]);

    s.input = "second follow-up".into();
    press(&mut s, KeyCode::Enter);
    assert_eq!(s.prompt_queue.len(), 2);
    assert!(s.status.contains("2 waiting"));
}

#[test]
fn slash_commands_are_not_queued_while_running() {
    let mut s = state();
    s.running = true;
    s.input = "/compact".into();
    press(&mut s, KeyCode::Enter);
    assert!(s.prompt_queue.is_empty());
    assert_eq!(s.input, "/compact");
    assert!(s.status.contains("wait for the current turn"));
}

#[test]
fn popping_a_queued_prompt_starts_the_next_turn() {
    let mut s = state();
    s.running = true;
    s.input = "next".into();
    press(&mut s, KeyCode::Enter);
    s.running = false;

    let prompt = s.pop_queued_prompt();
    assert_eq!(prompt.as_deref(), Some("next"));
    assert!(s.running);
    assert!(s.turn_started.is_some());
    assert!(
        s.entries
            .iter()
            .any(|e| e.speaker == Speaker::User && e.text == "next")
    );
    assert!(s.prompt_queue.is_empty());
    assert!(s.pop_queued_prompt().is_none());
}

#[test]
fn empty_input_while_running_does_not_queue() {
    let mut s = state();
    s.running = true;
    press(&mut s, KeyCode::Enter);
    assert!(s.prompt_queue.is_empty());
}
