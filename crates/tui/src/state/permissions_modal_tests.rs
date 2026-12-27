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

fn open_state() -> TuiState {
    let mut state = state();
    state.open_permissions_modal(vec![
        ("bash".into(), Risk::Shell),
        ("write".into(), Risk::RepositoryWrite),
    ]);
    state
}

fn press(state: &mut TuiState, code: KeyCode) -> Action {
    state.handle_key(KeyEvent::new(code, KeyModifiers::NONE))
}

#[test]
fn slash_command_opens_permissions_only_without_arguments() {
    let mut state = state();
    state.input = "/permissions".into();
    assert!(matches!(
        press(&mut state, KeyCode::Enter),
        Action::OpenPermissions
    ));

    state.input = "/permissions clear".into();
    assert!(matches!(press(&mut state, KeyCode::Enter), Action::None));
    assert_eq!(state.status, "usage: /permissions");
}

#[test]
fn enter_toggles_policy_rows_and_returns_settings_to_save() {
    let mut state = open_state();
    assert!(matches!(
        press(&mut state, KeyCode::Enter),
        Action::SaveSettings(settings) if !settings.allow_repo_reads
    ));
    assert!(!state.settings.values.allow_repo_reads);
    assert!(
        state
            .permissions_modal
            .as_ref()
            .unwrap()
            .status
            .as_deref()
            .unwrap()
            .contains("saving")
    );

    press(&mut state, KeyCode::Down);
    press(&mut state, KeyCode::Down);
    assert!(matches!(
        press(&mut state, KeyCode::Char(' ')),
        Action::SaveSettings(settings) if settings.auto_approve_shell
    ));
    assert!(state.settings.values.auto_approve_shell);
}

#[test]
fn grants_are_navigable_revocable_and_clearable() {
    let mut state = open_state();
    for _ in 0..PermissionsModal::POLICY_ROWS {
        press(&mut state, KeyCode::Down);
    }
    assert_eq!(state.permissions_modal.as_ref().unwrap().selected, 4);
    assert!(matches!(
        press(&mut state, KeyCode::Delete),
        Action::RevokePermissionGrant { tool, risk }
            if tool == "bash" && risk == Risk::Shell
    ));
    assert!(matches!(
        press(&mut state, KeyCode::Enter),
        Action::RevokePermissionGrant { tool, risk }
            if tool == "bash" && risk == Risk::Shell
    ));
    press(&mut state, KeyCode::Down);
    assert!(matches!(
        press(&mut state, KeyCode::Char('x')),
        Action::RevokePermissionGrant { tool, risk }
            if tool == "write" && risk == Risk::RepositoryWrite
    ));
    assert!(matches!(
        press(&mut state, KeyCode::Char('c')),
        Action::ClearPermissionGrants
    ));
}

#[test]
fn empty_grants_report_clear_noop_and_escape_closes() {
    let mut state = state();
    state.open_permissions_modal(Vec::new());
    assert!(matches!(
        press(&mut state, KeyCode::Char('c')),
        Action::None
    ));
    assert_eq!(
        state.permissions_modal.as_ref().unwrap().status.as_deref(),
        Some("no session grants to clear")
    );

    assert!(!state.transcript_mouse_active());
    press(&mut state, KeyCode::Esc);
    assert!(state.permissions_modal.is_none());
    assert!(state.transcript_mouse_active());
}

#[test]
fn persistent_rules_are_navigable_revocable_and_clearable() {
    let mut state = state();
    state.open_permissions_modal_with_rules(
        vec![("bash".into(), Risk::Shell)],
        vec![("write".into(), Risk::RepositoryWrite)],
    );
    for _ in 0..5 {
        press(&mut state, KeyCode::Down);
    }
    assert_eq!(state.permissions_modal.as_ref().unwrap().selected, 5);
    assert!(matches!(
        press(&mut state, KeyCode::Delete),
        Action::RevokePersistentRule { tool, risk }
            if tool == "write" && risk == Risk::RepositoryWrite
    ));
    assert!(matches!(
        press(&mut state, KeyCode::Enter),
        Action::RevokePersistentRule { tool, risk }
            if tool == "write" && risk == Risk::RepositoryWrite
    ));
    assert!(matches!(
        press(&mut state, KeyCode::Char('C')),
        Action::ClearPersistentRules
    ));
    assert!(matches!(
        press(&mut state, KeyCode::Char('c')),
        Action::ClearPermissionGrants
    ));
}

#[test]
fn empty_persistent_rules_report_clear_noop() {
    let mut state = state();
    state.open_permissions_modal_with_rules(Vec::new(), Vec::new());
    assert!(matches!(
        press(&mut state, KeyCode::Char('C')),
        Action::None
    ));
    assert_eq!(
        state.permissions_modal.as_ref().unwrap().status.as_deref(),
        Some("no persistent rules to clear")
    );
}

#[test]
fn approval_p_key_persists_always_allow() {
    let mut state = state();
    state.apply_event(UiEvent::Approval {
        info: ApprovalInfo {
            request_id: "a1".into(),
            tool_name: "bash".into(),
            risk: "Shell".into(),
            summary: "run".into(),
            arguments: "{}".into(),
            ui_detail: None,
            working_dir: "/repo".into(),
        },
        respond: {
            let (tx, _rx) = tokio::sync::oneshot::channel();
            tx
        },
    });
    assert!(matches!(
        state.handle_key(KeyEvent::new(KeyCode::Char('p'), KeyModifiers::NONE)),
        Action::Approval { request_id, decision: ApprovalDecision::AlwaysAllowPersistent }
            if request_id == "a1"
    ));
}

#[test]
fn sync_grants_clamps_selection_to_remaining_rows() {
    let mut state = open_state();
    for _ in 0..6 {
        press(&mut state, KeyCode::Down);
    }
    assert_eq!(state.permissions_modal.as_ref().unwrap().selected, 5);
    state.refresh_permission_grants(vec![("write".into(), Risk::RepositoryWrite)]);
    let modal = state.permissions_modal.as_ref().unwrap();
    assert_eq!(modal.grants.len(), 1);
    assert_eq!(modal.selected, 4);
    state.refresh_permission_grants(Vec::new());
    assert_eq!(state.permissions_modal.as_ref().unwrap().selected, 3);
}
