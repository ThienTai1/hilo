use super::*;
use hilo_core::session::{Session, SessionMeta, SessionMetrics};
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
fn slash_status_and_alias_open_modal_only_without_arguments() {
    let mut state = state();
    state.input = "/status".into();
    assert!(matches!(press(&mut state, KeyCode::Enter), Action::None));
    assert!(state.status_open);
    assert!(!state.transcript_mouse_active());

    press(&mut state, KeyCode::Down);
    press(&mut state, KeyCode::Down);
    press(&mut state, KeyCode::PageDown);
    assert_eq!(state.status_scroll, 10);
    press(&mut state, KeyCode::Up);
    assert_eq!(state.status_scroll, 9);
    press(&mut state, KeyCode::Esc);
    assert!(!state.status_open);
    assert!(state.transcript_mouse_active());

    state.input = "/metrics".into();
    press(&mut state, KeyCode::Enter);
    assert!(state.status_open);
    press(&mut state, KeyCode::Char('q'));
    assert!(!state.status_open);

    state.input = "/status extra".into();
    assert!(matches!(press(&mut state, KeyCode::Enter), Action::None));
    assert!(!state.status_open);
    assert_eq!(state.status, "usage: /status");
}

#[test]
fn status_palette_completion_lists_the_command() {
    let mut state = state();
    state.input = "/sta".into();
    let suggestions = state.suggestions();
    assert!(
        suggestions
            .iter()
            .any(|suggestion| suggestion.label == "/status")
    );
}

#[test]
fn finish_accumulates_session_metrics_and_restores_them() {
    let mut state = state();
    state.running = true;
    state.turn_started = Some(Instant::now());
    state.finish(Ok(TurnOutcome {
        text: "done".into(),
        tool_calls: 2,
        usage: TokenUsage {
            input_tokens: Some(500),
            output_tokens: Some(40),
        },
        total_usage: TokenUsage {
            input_tokens: Some(900),
            output_tokens: Some(60),
        },
        context_tokens: Some(500),
        elapsed: Duration::from_millis(2_400),
    }));
    assert!(state.status.contains("2 tool call(s)"));
    assert!(state.status.contains("↑900 ↓60"));
    assert_eq!(state.session_metrics.turns, 1);
    assert_eq!(state.session_metrics.tool_calls, 2);
    assert_eq!(state.session_metrics.input_tokens, 900);
    assert_eq!(state.session_metrics.output_tokens, 60);
    assert_eq!(state.session_metrics.elapsed_ms, 2_400);
    assert_eq!(state.turn_tool_calls, 2);

    state.running = true;
    state.turn_started = Some(Instant::now());
    state.finish(Ok(TurnOutcome {
        text: "again".into(),
        tool_calls: 1,
        usage: TokenUsage::default(),
        total_usage: TokenUsage {
            input_tokens: Some(600),
            output_tokens: Some(50),
        },
        context_tokens: Some(700),
        elapsed: Duration::from_millis(1_100),
    }));
    assert_eq!(state.session_metrics.turns, 2);
    assert_eq!(state.session_metrics.tool_calls, 3);
    assert_eq!(state.session_metrics.input_tokens, 1_500);
    assert_eq!(state.session_metrics.output_tokens, 110);
    assert_eq!(state.session_metrics.elapsed_ms, 3_500);

    let mut session = Session::new(SessionMeta::new(PathBuf::from("/repo"), "local", "qwen"));
    session.meta.metrics = state.session_metrics.clone();
    let restored = TuiState::from_session(&session);
    assert_eq!(restored.session_metrics, state.session_metrics);
}

#[test]
fn default_subagent_outcome_does_not_create_a_fake_turn() {
    let mut state = state();
    state.running = true;
    state.finish(Ok(TurnOutcome::default()));
    assert_eq!(state.session_metrics, SessionMetrics::default());
}

#[test]
fn live_turn_tool_count_tracks_pending_and_started_cards_once() {
    let mut state = state();
    state.pending_tool("call_1", "bash", r#"{"command":"echo hi"}"#);
    assert_eq!(state.turn_tool_calls, 1);
    state.start_tool("call_1", "bash", r#"{"command":"echo hi"}"#);
    assert_eq!(state.turn_tool_calls, 1);
    state.finish_tool("call_1", "bash", false, "ok", None);
    assert_eq!(state.turn_tool_calls, 1);
    state.start_tool("call_2", "read", r#"{"path":"a"}"#);
    assert_eq!(state.turn_tool_calls, 2);
}

#[test]
fn token_summary_handles_partial_usage() {
    assert_eq!(token_summary(&TokenUsage::default()), None);
    assert_eq!(
        token_summary(&TokenUsage {
            input_tokens: None,
            output_tokens: Some(80),
        })
        .as_deref(),
        Some("↓80")
    );
    assert_eq!(
        token_summary(&TokenUsage {
            input_tokens: Some(1_200),
            output_tokens: None,
        })
        .as_deref(),
        Some("↑1.2k")
    );
}
