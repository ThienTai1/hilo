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

#[test]
fn nested_code_mode_events_keep_parent_and_depth_on_the_child_card() {
    let mut state = state();
    let child_scope = ToolScope {
        parent_id: Some("exec_1".into()),
        depth: 1,
    };
    state.apply_event(UiEvent::ToolStart {
        id: "exec_1".into(),
        name: "execute".into(),
        args: r#"{"code":"read(\"a.txt\")"}"#.into(),
        scope: ToolScope::root(),
    });
    state.apply_event(UiEvent::ToolPending {
        id: "read_1".into(),
        name: "read".into(),
        args: r#"{"path":"a.txt"}"#.into(),
        scope: child_scope.clone(),
    });
    state.apply_event(UiEvent::ToolStart {
        id: "read_1".into(),
        name: "read".into(),
        args: r#"{"path":"a.txt"}"#.into(),
        scope: child_scope.clone(),
    });
    state.apply_event(UiEvent::ToolResult {
        id: "read_1".into(),
        name: "read".into(),
        is_error: false,
        preview: "hello".into(),
        ui_detail: None,
        scope: child_scope.clone(),
    });
    state.apply_event(UiEvent::ToolResult {
        id: "exec_1".into(),
        name: "execute".into(),
        is_error: false,
        preview: "hello".into(),
        ui_detail: None,
        scope: ToolScope::root(),
    });

    let tools: Vec<&TranscriptEntry> = state
        .entries
        .iter()
        .filter(|entry| entry.speaker == Speaker::Tool)
        .collect();
    assert_eq!(tools.len(), 2);
    assert_eq!(tools[0].tool_call_id.as_deref(), Some("exec_1"));
    assert_eq!(tools[0].tool_depth, 0);
    assert_eq!(tools[0].tool_parent_id, None);
    assert!(!tools[0].tool_status().is_active());
    assert_eq!(tools[1].tool_call_id.as_deref(), Some("read_1"));
    assert_eq!(tools[1].tool_depth, 1);
    assert_eq!(tools[1].tool_parent_id.as_deref(), Some("exec_1"));
    assert!(!tools[1].tool_status().is_active());
    assert_ne!(tools[1].tool_status(), ToolStatus::PendingApproval);
}

#[test]
fn pending_nested_card_is_reused_when_execution_starts() {
    let mut state = state();
    let child_scope = ToolScope {
        parent_id: Some("exec_1".into()),
        depth: 1,
    };
    state.pending_tool_in(
        "bash_1",
        "bash",
        r#"{"command":"echo hi"}"#,
        child_scope.clone(),
    );
    state.start_tool_in(
        "bash_1",
        "bash",
        r#"{"command":"echo hi"}"#,
        child_scope.clone(),
    );
    let tools: Vec<&TranscriptEntry> = state
        .entries
        .iter()
        .filter(|entry| entry.speaker == Speaker::Tool)
        .collect();
    assert_eq!(tools.len(), 1);
    assert_eq!(tools[0].tool_status(), ToolStatus::Running);
    assert_ne!(tools[0].tool_status(), ToolStatus::PendingApproval);
    assert_eq!(tools[0].tool_depth, 1);
    assert_eq!(tools[0].tool_parent_id.as_deref(), Some("exec_1"));
}
