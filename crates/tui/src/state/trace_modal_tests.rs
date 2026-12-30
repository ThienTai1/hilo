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

fn record(event: &str) -> hilo_core::trace::TraceRecord {
    hilo_core::trace::parse_line(&format!(
        r#"{{"ts":"2026-12-25T12:34:56.789Z","level":"info","event":"{event}"}}"#
    ))
    .unwrap()
}

#[test]
fn slash_trace_opens_modal_and_keys_scroll_clear_and_close() {
    let mut state = state();
    state.input = "/trace".into();
    assert!(matches!(press(&mut state, KeyCode::Enter), Action::None));
    assert!(state.trace_open);
    assert!(state.trace_follow);
    assert!(!state.transcript_mouse_active());

    for event in ["turn.start", "tool.start", "tool.end"] {
        state.push_trace_record(record(event));
    }
    assert_eq!(state.trace_lines.len(), 3);

    press(&mut state, KeyCode::Up);
    assert!(!state.trace_follow);
    assert_eq!(state.trace_scroll, 1);

    // Live records keep arriving without moving the paused viewport.
    state.push_trace_record(record("turn.end"));
    assert_eq!(state.trace_lines.len(), 4);
    assert_eq!(state.trace_scroll, 1);

    press(&mut state, KeyCode::Char('f'));
    assert!(state.trace_follow);
    assert_eq!(state.trace_scroll, 0);

    press(&mut state, KeyCode::Char('c'));
    assert!(state.trace_lines.is_empty());
    assert!(state.trace_follow);

    press(&mut state, KeyCode::Esc);
    assert!(!state.trace_open);
    assert!(state.transcript_mouse_active());

    state.input = "/trace extra".into();
    assert!(matches!(press(&mut state, KeyCode::Enter), Action::None));
    assert!(!state.trace_open);
}

#[test]
fn trace_modal_caps_buffered_records() {
    let mut state = state();
    state.trace_open = true;
    for index in 0..(TuiState::TRACE_LINE_CAP + 10) {
        state.push_trace_record(record(&format!("event.{index}")));
    }
    assert_eq!(state.trace_lines.len(), TuiState::TRACE_LINE_CAP);
    assert_eq!(state.trace_lines[0].event, "event.10");
}
