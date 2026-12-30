use super::*;
use hilo_core::session::{Session, SessionMeta};
use hilo_core::update::UpdateOutcome;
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
fn update_command_requests_a_self_update_only_without_arguments() {
    let mut state = state();
    state.input = "/update".into();
    assert!(matches!(press(&mut state, KeyCode::Enter), Action::Update));
    assert!(state.input.is_empty());

    state.input = "/update extra".into();
    assert!(matches!(press(&mut state, KeyCode::Enter), Action::None));
    assert_eq!(state.status, "usage: /update");
}

#[test]
fn update_palette_completion_lists_the_command() {
    let mut state = state();
    state.input = "/upd".into();
    assert!(
        state
            .suggestions()
            .iter()
            .any(|suggestion| suggestion.label == "/update")
    );
}

#[test]
fn update_progress_and_success_update_status_and_transcript() {
    let mut state = state();
    state.update_busy = true;
    state.apply_event(UiEvent::UpdateProgress("Compiling hilo v0.2.0".into()));
    assert_eq!(state.status, "Compiling hilo v0.2.0");

    state.apply_event(UiEvent::UpdateFinished(Ok(UpdateOutcome {
        repo_root: PathBuf::from("/repo"),
        binary: PathBuf::from("/usr/local/bin/hilo"),
        previous_commit: Some("aaaaaaaaaaaaaaaa".into()),
        commit: Some("0123456789abcdef".into()),
        changed: true,
        release_tag: None,
    })));
    assert!(!state.update_busy);
    assert!(state.status.contains("0123456"));
    assert!(state.status.contains("/usr/local/bin/hilo"));
    assert!(
        state
            .entries
            .iter()
            .any(|entry| entry.speaker == Speaker::System
                && entry.text.contains("updated Hilo to 0123456"))
    );
}

#[test]
fn undo_command_requests_a_checkpoint_restore_only_without_arguments() {
    let mut state = state();
    state.input = "/undo".into();
    assert!(matches!(press(&mut state, KeyCode::Enter), Action::Undo));
    assert!(state.input.is_empty());

    state.input = "/undo extra".into();
    assert!(matches!(press(&mut state, KeyCode::Enter), Action::None));
    assert_eq!(state.status, "usage: /undo");
}

#[test]
fn undo_palette_completion_lists_the_command() {
    let mut state = state();
    state.input = "/und".into();
    assert!(
        state
            .suggestions()
            .iter()
            .any(|suggestion| suggestion.label == "/undo")
    );
}

#[test]
fn init_pin_and_unpin_commands_validate_arguments() {
    let mut state = state();
    state.input = "/init".into();
    assert!(matches!(
        press(&mut state, KeyCode::Enter),
        Action::InitInstructions
    ));
    state.input = "/init now".into();
    assert!(matches!(press(&mut state, KeyCode::Enter), Action::None));
    assert_eq!(state.status, "usage: /init");

    state.input = "/pin".into();
    assert!(matches!(press(&mut state, KeyCode::Enter), Action::None));
    assert_eq!(state.status, "usage: /pin <path>");
    state.input = "/pin src/lib.rs".into();
    assert!(matches!(
        press(&mut state, KeyCode::Enter),
        Action::PinFile(path) if path == "src/lib.rs"
    ));

    state.input = "/unpin".into();
    assert!(matches!(press(&mut state, KeyCode::Enter), Action::None));
    assert_eq!(state.status, "usage: /unpin <path>");
    state.input = "/unpin src/lib.rs".into();
    assert!(matches!(
        press(&mut state, KeyCode::Enter),
        Action::UnpinFile(path) if path == "src/lib.rs"
    ));
}

#[test]
fn context_command_palette_suggestions_include_init_pin_and_unpin() {
    for command in ["/init", "/pin", "/unpin"] {
        let mut state = state();
        state.input = command[..2].into();
        assert!(
            state
                .suggestions()
                .iter()
                .any(|suggestion| suggestion.label == command),
            "missing suggestion for {command}"
        );
    }
}

#[test]
fn update_failure_is_shown_as_an_error_entry() {
    let mut state = state();
    state.update_busy = true;
    state.apply_event(UiEvent::UpdateFinished(Err(HiloError::Update(
        "source checkout has uncommitted changes".into(),
    ))));
    assert!(!state.update_busy);
    assert!(state.status.contains("update error"));
    assert!(
        state
            .entries
            .iter()
            .any(|entry| entry.speaker == Speaker::Error
                && entry.text.contains("uncommitted changes"))
    );
}
fn sample_task(
    id: &str,
    status: hilo_core::subagent::SubagentTaskStatus,
    output: Option<&str>,
) -> SubagentTaskSummary {
    SubagentTaskSummary {
        id: id.into(),
        prompt: format!("prompt for {id}"),
        endpoint: Some("local".into()),
        model: Some("qwen".into()),
        status,
        elapsed: Duration::from_millis(1200),
        output: output.map(str::to_string),
        error: None,
    }
}

#[test]
fn subagent_command_parses_background_endpoint_and_model() {
    let mut state = state();
    state.input = "/subagent --bg @local/qwen summarize the repo".into();
    match press(&mut state, KeyCode::Enter) {
        Action::RunSubagent {
            prompt,
            endpoint,
            model,
            background,
        } => {
            assert_eq!(prompt, "summarize the repo");
            assert_eq!(endpoint.as_deref(), Some("local"));
            assert_eq!(model.as_deref(), Some("qwen"));
            assert!(background);
        }
        _ => panic!("unexpected action"),
    }
    assert!(!state.running, "background runs do not block the composer");

    state.input = "/subagent @remote inspect".into();
    match press(&mut state, KeyCode::Enter) {
        Action::RunSubagent {
            endpoint,
            model,
            background,
            ..
        } => {
            assert_eq!(endpoint.as_deref(), Some("remote"));
            assert_eq!(model, None);
            assert!(!background);
        }
        _ => panic!("unexpected action"),
    }
    assert!(state.running);

    state.input = "/subagent --bg @ollama:qwen2.5:latest review workspaces dir".into();
    match press(&mut state, KeyCode::Enter) {
        Action::RunSubagent {
            prompt,
            endpoint,
            model,
            background,
        } => {
            assert_eq!(prompt, "review workspaces dir");
            assert_eq!(endpoint.as_deref(), Some("ollama"));
            assert_eq!(model.as_deref(), Some("qwen2.5:latest"));
            assert!(background);
        }
        _ => panic!("unexpected action"),
    }
}

#[test]
fn foreground_subagent_progress_can_be_cancelled_with_esc_or_ctrl_c() {
    let mut state = state();
    state.input = "/subagent @remote inspect".into();
    assert!(matches!(
        press(&mut state, KeyCode::Enter),
        Action::RunSubagent { .. }
    ));
    state.subagent = Some(SubagentProgressState {
        prompt: "inspect".into(),
        role: "explore",
        target: Some("remote".into()),
        tools: 0,
        errors: 0,
        started: std::time::Instant::now(),
    });

    assert!(matches!(press(&mut state, KeyCode::Esc), Action::None));
    assert!(state.cancel_armed);
    assert!(matches!(press(&mut state, KeyCode::Esc), Action::Interrupt));
    assert!(!state.cancel_armed);

    let ctrl_c = state.handle_key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL));
    assert!(matches!(ctrl_c, Action::Interrupt));
}

#[test]
fn tasks_command_opens_modal_and_keys_cancel_or_clear() {
    let mut state = state();
    state.input = "/tasks".into();
    assert!(matches!(
        press(&mut state, KeyCode::Enter),
        Action::OpenTasks
    ));
    assert!(state.tasks_open);

    state.sync_tasks(vec![
        sample_task(
            "task-1",
            hilo_core::subagent::SubagentTaskStatus::Running,
            None,
        ),
        sample_task(
            "task-2",
            hilo_core::subagent::SubagentTaskStatus::Completed,
            Some("finished"),
        ),
    ]);
    assert!(matches!(
        press(&mut state, KeyCode::Enter),
        Action::CancelSubagentTask(id) if id == "task-1"
    ));
    assert!(matches!(
        press(&mut state, KeyCode::Char('c')),
        Action::ClearFinishedTasks
    ));
    press(&mut state, KeyCode::Esc);
    assert!(!state.tasks_open);
}

#[test]
fn sync_tasks_reports_only_newly_finished_tasks() {
    let mut state = state();
    let running = sample_task(
        "task-1",
        hilo_core::subagent::SubagentTaskStatus::Running,
        None,
    );
    let completed = sample_task(
        "task-1",
        hilo_core::subagent::SubagentTaskStatus::Completed,
        Some("done"),
    );
    assert!(state.sync_tasks(vec![running.clone()]).is_empty());
    let finished = state.sync_tasks(vec![completed.clone()]);
    assert_eq!(finished.len(), 1);
    assert_eq!(finished[0].id, "task-1");
    assert!(state.sync_tasks(vec![completed]).is_empty());
}
