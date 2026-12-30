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
fn cancelled_bash_result_is_marked_cancelled_not_failed() {
    let mut s = state();
    s.start_tool("call_1", "bash", r#"{"command":"sleep 10"}"#);
    s.finish_tool(
        "call_1",
        "bash",
        true,
        "tool call cancelled by user; the tool was interrupted and did not complete",
        None,
    );
    let entry = &s.entries[0];
    assert_eq!(entry.tool_status(), ToolStatus::Cancelled);
    assert_eq!(entry.tool_command.as_deref(), Some("sleep 10"));
}

#[test]
fn r_loads_a_cancelled_bash_command_into_the_composer() {
    let mut s = state();
    s.start_tool("call_1", "bash", r#"{"command":"sleep 10"}"#);
    s.finish_tool("call_1", "bash", true, "tool call cancelled by user", None);
    s.transcript_focus = true;
    s.focused_entry = 0;

    assert!(matches!(press(&mut s, KeyCode::Char('r')), Action::None));
    assert_eq!(s.input, "sleep 10");
    assert_eq!(s.cursor, 8);
    assert!(!s.transcript_focus);
    assert!(s.status.contains("press Enter to retry"));
}

#[test]
fn r_only_retries_failed_or_cancelled_bash_cards() {
    let mut s = state();
    s.start_tool("call_1", "bash", r#"{"command":"echo ok"}"#);
    s.finish_tool("call_1", "bash", false, "done", None);
    s.transcript_focus = true;
    s.focused_entry = 0;
    press(&mut s, KeyCode::Char('r'));
    assert!(s.input.is_empty());
    assert!(s.status.contains("only failed or cancelled"));

    s.finish_tool("call_1", "bash", true, "boom", None);
    press(&mut s, KeyCode::Char('r'));
    assert_eq!(s.input, "echo ok");
}

#[test]
fn resumed_session_restores_bash_commands_for_retry() {
    let mut session = Session::new(SessionMeta::new(PathBuf::from("/repo"), "local", "qwen"));
    session.entries.push(hilo_core::session::SessionEntry::new(
        None,
        EntryKind::Assistant {
            content: String::new(),
            tool_calls: vec![hilo_core::provider::ToolCall {
                id: "call_1".into(),
                name: "bash".into(),
                arguments: serde_json::json!({ "command": "make test" }),
            }],
        },
    ));
    session.entries.push(hilo_core::session::SessionEntry::new(
        None,
        EntryKind::ToolResult {
            tool_call_id: "call_1".into(),
            tool_name: "bash".into(),
            content: "tool call cancelled by user; the tool was interrupted and did not complete"
                .into(),
            is_error: true,
        },
    ));
    let mut s = TuiState::from_session(&session);
    let entry = s
        .entries
        .iter()
        .find(|entry| entry.speaker == Speaker::Tool)
        .unwrap();
    assert_eq!(entry.tool_command.as_deref(), Some("make test"));
    assert_eq!(entry.tool_status(), ToolStatus::Cancelled);
    s.transcript_focus = true;
    s.focused_entry = s
        .entries
        .iter()
        .position(|entry| entry.speaker == Speaker::Tool)
        .unwrap();
    press(&mut s, KeyCode::Char('r'));
    assert_eq!(s.input, "make test");
}
