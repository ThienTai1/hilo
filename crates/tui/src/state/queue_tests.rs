use super::*;
use hilo_core::session::{Session, SessionMeta};
use std::path::PathBuf;

fn press(state: &mut TuiState, code: KeyCode) -> Action {
    state.handle_key(KeyEvent::new(code, KeyModifiers::NONE))
}

fn press_alt_enter(state: &mut TuiState) -> Action {
    state.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::ALT))
}

fn state() -> TuiState {
    TuiState::from_session(&Session::new(SessionMeta::new(
        PathBuf::from("/repo"),
        "local",
        "qwen",
    )))
}

#[test]
fn enter_steers_the_running_turn() {
    let mut s = state();
    s.running = true;
    s.input = "first redirect".into();
    let action = press(&mut s, KeyCode::Enter);
    assert!(matches!(action, Action::Steer(prompt) if prompt == "first redirect"));
    assert!(s.input.is_empty());
    assert_eq!(s.pending_steering, vec!["first redirect".to_string()]);
    assert!(s.prompt_queue.is_empty());
    assert!(s.status.contains("sending now"));
    assert!(s.status.contains("interrupting current step"));
    assert_eq!(s.prompt_history, vec!["first redirect".to_string()]);

    s.input = "second redirect".into();
    let action = press(&mut s, KeyCode::Enter);
    assert!(matches!(action, Action::Steer(prompt) if prompt == "second redirect"));
    assert_eq!(s.pending_steering.len(), 2);
    assert!(s.status.contains("2 pending"));
}

#[test]
fn alt_enter_queues_a_follow_up_while_running() {
    let mut s = state();
    s.running = true;
    s.input = "first follow-up".into();
    assert!(matches!(press_alt_enter(&mut s), Action::None));
    assert!(s.input.is_empty());
    assert!(s.pending_steering.is_empty());
    assert_eq!(s.prompt_queue, vec!["first follow-up".to_string()]);

    s.input = "second follow-up".into();
    press_alt_enter(&mut s);
    assert_eq!(s.prompt_queue.len(), 2);
    assert!(
        s.prompt_history.is_empty(),
        "follow-up enters history when sent"
    );
    assert!(s.status.contains("2 waiting"));
}

#[test]
fn alt_enter_still_inserts_a_newline_when_idle() {
    let mut s = state();
    s.input = "line one".into();
    s.cursor = s.input.chars().count();
    assert!(matches!(press_alt_enter(&mut s), Action::None));
    assert_eq!(s.input, "line one\n");
    assert!(s.prompt_queue.is_empty());
    assert!(s.pending_steering.is_empty());
}

#[test]
fn slash_commands_dispatch_immediately_while_running() {
    let mut s = state();
    s.running = true;
    s.input = "/compact".into();
    assert!(matches!(press(&mut s, KeyCode::Enter), Action::Compact(_)));
    assert!(s.pending_steering.is_empty());
    assert!(s.prompt_queue.is_empty());
    assert!(s.input.is_empty());

    s.input = "/help".into();
    assert!(matches!(press_alt_enter(&mut s), Action::None));
    assert!(s.help_open);
    assert!(s.pending_steering.is_empty());
    assert!(s.prompt_queue.is_empty());
    assert!(s.input.is_empty());
}

#[test]
fn popping_a_queued_prompt_starts_the_next_turn() {
    let mut s = state();
    s.running = true;
    s.input = "next".into();
    press_alt_enter(&mut s);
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
fn empty_input_while_running_does_not_steer_or_queue() {
    let mut s = state();
    s.running = true;
    assert!(matches!(press(&mut s, KeyCode::Enter), Action::None));
    assert!(matches!(press_alt_enter(&mut s), Action::None));
    assert!(s.pending_steering.is_empty());
    assert!(s.prompt_queue.is_empty());
}

#[test]
fn delivered_steering_becomes_a_user_entry() {
    let mut s = state();
    s.running = true;
    s.input = "focus on tests".into();
    let action = press(&mut s, KeyCode::Enter);
    assert!(matches!(action, Action::Steer(_)));

    s.apply_event(UiEvent::SteeringDelivered("focus on tests".into()));
    assert!(s.pending_steering.is_empty());
    assert!(
        s.entries
            .iter()
            .any(|entry| entry.speaker == Speaker::User && entry.text == "focus on tests")
    );
    assert!(s.status.contains("sent"));
}

#[test]
fn interrupted_turn_returns_pending_steering_to_the_editor() {
    let mut s = state();
    s.running = true;
    s.input = "keep this direction".into();
    press(&mut s, KeyCode::Enter);
    assert!(s.pending_steering.len() == 1);

    s.settle_pending_steering(true);
    assert!(s.pending_steering.is_empty());
    assert_eq!(s.input, "keep this direction");
    assert!(s.status.contains("returned to editor"));
}

#[test]
fn undelivered_steering_on_normal_finish_becomes_a_follow_up() {
    let mut s = state();
    s.running = true;
    s.input = "late message".into();
    press(&mut s, KeyCode::Enter);

    s.settle_pending_steering(false);
    assert!(s.pending_steering.is_empty());
    assert_eq!(s.prompt_queue, vec!["late message".to_string()]);
}
