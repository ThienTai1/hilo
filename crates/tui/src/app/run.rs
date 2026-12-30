//! Main TUI event loop and UI/terminal event application.

use super::commands::Runtime;
use super::helpers::{
    build_state, persist_prompt_history, spawn_context_lookup, spawn_turn, sync_subagent_tasks,
};
use super::*;

pub(super) async fn run_loop(
    terminal: &mut ratatui::DefaultTerminal,
    app: App,
    session: Session,
) -> Result<()> {
    let mut current_session = session;

    let mut app = Arc::new(app);
    let mut state = build_state(&app, &current_session);

    let (ui_tx, mut ui_rx) = mpsc::unbounded_channel::<UiEvent>();
    let (event_tx, mut event_rx) = mpsc::unbounded_channel::<CrosstermEvent>();
    let stop = Arc::new(AtomicBool::new(false));
    event::spawn_terminal_reader(event_tx, Arc::clone(&stop));
    spawn_context_lookup(&app, &ui_tx, &state);

    let mut ticker = tokio::time::interval(Duration::from_millis(120));
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    let mut task: Option<tokio::task::JoinHandle<()>> = None;
    let mut cancellation: Option<Cancellation> = None;
    let mut steering: Option<Steering> = None;
    let mut pending_commands = VecDeque::new();
    let mut transcript_layout = None;
    let mut trace_sub: Option<hilo_core::trace::TraceSubscription> = None;

    let mut redraw = true;
    loop {
        if redraw {
            terminal.draw(|frame| {
                transcript_layout = Some(super::render::draw(frame, &mut state));
            })?;
            redraw = false;
        }

        tokio::select! {
            record = next_trace_record(&mut trace_sub) => {
                if let Some(record) = record {
                    state.push_trace_record(record);
                    redraw = true;
                }
            }
            _ = ticker.tick() => {
                // Background tasks can finish at any time; poll them cheaply,
                // but only redraw when something actually animates or changes.
                let tasks_changed = sync_subagent_tasks(&app, &mut state);
                let animating = state.running
                    || state.auth_busy
                    || state.update_busy
                    || !state.tasks.is_empty();
                if animating {
                    state.tick = state.tick.wrapping_add(1);
                }
                if animating || tasks_changed {
                    redraw = true;
                }
            }
            Some(event) = ui_rx.recv() => {
                redraw = true;
                match event {
                    UiEvent::Finished { session, result } => {
                        current_session = *session;
                        let restore_steering = result.is_err();
                        state.finish(result);
                        state.settle_pending_steering(restore_steering);
                        state.session_metrics = current_session.meta.metrics.clone();
                        state.refresh_project_files();
                        state.git_status = app.git_status();
                        task = None;
                        cancellation = None;
                        steering = None;
                        while let Some(command) = pending_commands.pop_front() {
                            let mut runtime = Runtime {
                                app: &mut app,
                                session: &mut current_session,
                                state: &mut state,
                                ui_tx: &ui_tx,
                                task: &mut task,
                                cancellation: &mut cancellation,
                                steering: &mut steering,
                                pending_commands: &mut pending_commands,
                            };
                            runtime.handle_command(command)?;
                            if task.is_some() {
                                break;
                            }
                        }
                        if task.is_none()
                            && let Some(prompt) = state.pop_queued_prompt()
                        {
                            persist_prompt_history(
                                &app,
                                &mut current_session,
                                &state.prompt_history,
                                &mut state.status,
                            );
                            let (handle, cancel, next_steering) = spawn_turn(
                                &app,
                                &ui_tx,
                                current_session.clone(),
                                prompt,
                            );
                            task = Some(handle);
                            cancellation = Some(cancel);
                            steering = Some(next_steering);
                        }
                    }
                    UiEvent::CompactionFinished { session, result } => {
                        current_session = *session;
                        state.finish_compaction(result);
                        state.git_status = app.git_status();
                        task = None;
                        cancellation = None;
                        steering = None;
                        while let Some(command) = pending_commands.pop_front() {
                            let mut runtime = Runtime {
                                app: &mut app,
                                session: &mut current_session,
                                state: &mut state,
                                ui_tx: &ui_tx,
                                task: &mut task,
                                cancellation: &mut cancellation,
                                steering: &mut steering,
                                pending_commands: &mut pending_commands,
                            };
                            runtime.handle_command(command)?;
                            if task.is_some() {
                                break;
                            }
                        }
                    }
                    UiEvent::AuthFinished(result) => {
                        let refresh_endpoint = result
                            .as_ref()
                            .ok()
                            .filter(|outcome| {
                                state.endpoint_provider() == Some(outcome.provider.as_str())
                            })
                            .map(|_| state.endpoint.clone());
                        state.apply_event(UiEvent::AuthFinished(result));
                        if refresh_endpoint.is_some() {
                            spawn_context_lookup(&app, &ui_tx, &state);
                        }
                        if let Some(endpoint) = refresh_endpoint {
                            let app_task = Arc::clone(&app);
                            let tx = ui_tx.clone();
                            tokio::spawn(async move {
                                let result = app_task.list_models(&endpoint).await;
                                let _ = tx.send(UiEvent::Models(result));
                            });
                        }
                    }
                    other => {
                        let refresh_git = matches!(
                            &other,
                            UiEvent::ToolResult {
                                ui_detail: Some(_),
                                ..
                            }
                        );
                        state.apply_event(other);
                        if refresh_git {
                            state.git_status = app.git_status();
                        }
                    }
                }
            }
            Some(event) = event_rx.recv() => {
                redraw = true;
                if let CrosstermEvent::Paste(text) = &event {
                    state.paste_text(text);
                }
                if let CrosstermEvent::Mouse(mouse) = event {
                    match mouse.kind {
                        crossterm::event::MouseEventKind::ScrollUp => {
                            if let Some(modal) = &mut state.git_modal {
                                modal.scroll = modal.scroll.saturating_sub(3);
                            } else if state.diff_entry.is_some() {
                                state.diff_scroll = state.diff_scroll.saturating_sub(3);
                            } else if state.transcript_mouse_active() {
                                state.scroll_transcript(true, 3);
                            }
                        }
                        crossterm::event::MouseEventKind::ScrollDown => {
                            if let Some(modal) = &mut state.git_modal {
                                modal.scroll = modal.scroll.saturating_add(3);
                            } else if state.diff_entry.is_some() {
                                state.diff_scroll = state.diff_scroll.saturating_add(3);
                            } else if state.transcript_mouse_active() {
                                state.scroll_transcript(false, 3);
                            }
                        }
                        crossterm::event::MouseEventKind::Down(crossterm::event::MouseButton::Left)
                            if state.transcript_mouse_active() =>
                        {
                            if let Some(index) = transcript_layout
                                .as_ref()
                                .and_then(|layout| layout.entry_at(mouse.column, mouse.row))
                            {
                                state.mouse_selection_anchor = Some(index);
                                state.mouse_selection_moved = false;
                                state.selected_entries = Some((index, index));
                            }
                        }
                        crossterm::event::MouseEventKind::Drag(crossterm::event::MouseButton::Left)
                            if state.transcript_mouse_active() =>
                        {
                            if let (Some(anchor), Some(index)) = (
                                state.mouse_selection_anchor,
                                transcript_layout
                                    .as_ref()
                                    .and_then(|layout| layout.entry_at(mouse.column, mouse.row)),
                            ) {
                                state.mouse_selection_moved = true;
                                state.selected_entries = Some((anchor.min(index), anchor.max(index)));
                            }
                        }
                        crossterm::event::MouseEventKind::Up(crossterm::event::MouseButton::Left)
                            if state.transcript_mouse_active() =>
                        {
                            if let Some(anchor) = state.mouse_selection_anchor.take() {
                                let moved = std::mem::take(&mut state.mouse_selection_moved);
                                if let Some(index) = transcript_layout
                                    .as_ref()
                                    .and_then(|layout| layout.entry_at(mouse.column, mouse.row))
                                {
                                    if anchor == index && !moved {
                                        state.selected_entries = None;
                                        if let Some(entry) = state.entries.get_mut(index)
                                            && matches!(entry.speaker, state::Speaker::Reasoning | state::Speaker::Tool)
                                        {
                                            entry.expanded = !entry.expanded;
                                            entry.touch();
                                        }
                                    } else {
                                        state.selected_entries = Some((anchor.min(index), anchor.max(index)));
                                        state.status = "transcript selected · Ctrl+Y copies".into();
                                    }
                                } else {
                                    state.selected_entries = None;
                                }
                            }
                        }
                        _ => {}
                    }
                }
                if let CrosstermEvent::Key(key) = event {
                    match keymap::handle_key(&mut state, key).into_command() {
                        Some(TuiCommand::Quit) => {
                            if let Some(cancellation) = &cancellation {
                                cancellation.cancel();
                            }
                            break;
                        }
                        Some(TuiCommand::Refresh) => {
                            terminal.clear()?;
                        }
                        Some(command) => {
                            let mut runtime = Runtime {
                                app: &mut app,
                                session: &mut current_session,
                                state: &mut state,
                                ui_tx: &ui_tx,
                                task: &mut task,
                                cancellation: &mut cancellation,
                                steering: &mut steering,
                                pending_commands: &mut pending_commands,
                            };
                            runtime.handle_command(command)?;
                        }
                        None => {}
                    }
                }
            }

        }
        sync_trace_subscription(&mut state, &mut trace_sub);
    }

    stop.store(true, Ordering::Relaxed);

    if let Some(cancellation) = &cancellation {
        cancellation.cancel();
    }

    if let Some(handle) = task {
        handle.abort();
    }

    drop(ui_tx);

    Ok(())
}

/// Wait on the live trace subscription, or stay pending when the `/trace`
/// overlay is closed.
async fn next_trace_record(
    subscription: &mut Option<hilo_core::trace::TraceSubscription>,
) -> Option<hilo_core::trace::TraceRecord> {
    match subscription {
        Some(subscription) => subscription.recv().await,
        None => std::future::pending().await,
    }
}

/// Keep the in-memory trace bus subscribed exactly while `/trace` is open.
fn sync_trace_subscription(
    state: &mut TuiState,
    trace_sub: &mut Option<hilo_core::trace::TraceSubscription>,
) {
    if !state.trace_open {
        *trace_sub = None;
        return;
    }
    if trace_sub.is_some() {
        return;
    }
    let subscription = hilo_core::trace::subscribe();
    if let Some(path) = hilo_core::trace::path()
        && let Ok(lines) = hilo_core::trace::tail_lines(&path, 500)
    {
        for line in lines {
            let Some(record) = hilo_core::trace::parse_line(&line) else {
                continue;
            };
            let belongs = record
                .fields
                .get("session")
                .and_then(serde_json::Value::as_str)
                .is_some_and(|session| {
                    state.session_id.is_empty() || session.starts_with(&state.session_id)
                });
            if belongs {
                state.push_trace_record(record);
            }
        }
    }
    *trace_sub = Some(subscription);
}
