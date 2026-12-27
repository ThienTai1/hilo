//! TUI state construction and background task helpers.

use super::*;

/// Build fresh presentation state for a session, including restored history,
/// endpoint metadata, settings, and project context.
pub(super) fn build_state(app: &App, session: &Session) -> TuiState {
    let mut state = TuiState::from_session(session);
    state.configure(app.endpoints(), app.settings(&session.meta.endpoint));
    let project = ProjectInfo::detect(&app.project_dir);
    state.project = project.root.display().to_string();
    state.configure_context(project.git_branch, Vec::new());
    state.apply_resources(&app.resources());
    state.refresh_project_files();
    state.git_status = app.git_status();
    state
}

/// Persist composer recall history into session metadata before a turn starts.
pub(super) fn persist_prompt_history(
    app: &App,
    session: &mut Session,
    history: &[String],
    status: &mut String,
) {
    if session.meta.prompt_history == history {
        return;
    }
    session.meta.prompt_history = history.to_vec();
    if let Err(error) = app.store.save_meta(&mut session.meta) {
        *status = format!("could not save prompt history: {error}");
    }
}

/// Ask the active provider for the model's native context window when the
/// endpoint does not configure one explicitly. The reply arrives as a
/// `UiEvent::ContextWindow` so the header updates without blocking input.
pub(super) fn spawn_context_lookup(
    app: &Arc<App>,
    tx: &mpsc::UnboundedSender<UiEvent>,
    state: &TuiState,
) {
    if state.context_window.is_some() {
        return;
    }
    let app = Arc::clone(app);
    let tx = tx.clone();
    let endpoint = state.endpoint.clone();
    let model = state.model.clone();
    tokio::spawn(async move {
        let window = app.context_window(&endpoint, &model).await;
        let _ = tx.send(UiEvent::ContextWindow {
            endpoint,
            model,
            window,
        });
    });
}

pub(super) fn spawn_turn(
    app: &Arc<App>,
    tx: &mpsc::UnboundedSender<UiEvent>,
    mut turn_session: Session,
    prompt: String,
) -> (tokio::task::JoinHandle<()>, Cancellation, Steering) {
    let cancel = Cancellation::new();
    let steering = Steering::new();
    let cancel_task = cancel.clone();
    let steering_task = steering.clone();
    let app_task = Arc::clone(app);
    let tx = tx.clone();
    let handle = tokio::spawn(async move {
        let mut ui = ChannelUi::new(tx.clone(), app_task.approval_timeout());
        let result = app_task
            .run_turn_with_steering(
                &mut turn_session,
                &prompt,
                &mut ui,
                &cancel_task,
                &steering_task,
            )
            .await;
        let _ = tx.send(UiEvent::Finished {
            session: Box::new(turn_session),
            result,
        });
    });
    (handle, cancel, steering)
}

/// Refresh background subagent snapshots and surface newly finished tasks in
/// the transcript.
pub(super) fn sync_subagent_tasks(app: &App, state: &mut TuiState) -> bool {
    let finished = state.sync_tasks(app.subagent_tasks());
    let mut changed = false;
    for task in finished {
        let body = match (&task.output, &task.error) {
            (_, Some(error)) => format!("error: {error}"),
            (Some(output), None) => output.trim().to_string(),
            (None, None) => String::new(),
        };
        let mut message = format!("subagent {} {}", task.id, task.status.label());
        if !body.is_empty() {
            message.push_str(":\n");
            message.push_str(&body);
        }
        state
            .entries
            .push(state::TranscriptEntry::new(state::Speaker::System, message));
        state.status = format!("subagent {} {}", task.id, task.status.label());
        changed = true;
    }
    changed
}
