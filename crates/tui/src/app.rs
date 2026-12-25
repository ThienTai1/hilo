use super::state;
use super::{
    channel::{ChannelAuthInteraction, ChannelUi, UiEvent},
    command::TuiCommand,
    state::TuiState,
};
use crate::tui::{clipboard, event, keymap};
use hilo_core::{
    agent::Cancellation,
    app::App,
    auth::{AuthOption, AuthPrompt, LoginOptions},
    error::{HiloError, Result},
    project::ProjectInfo,
    session::Session,
};
#[path = "render.rs"]
mod render;

use std::{
    io,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use crossterm::{
    event::{
        Event as CrosstermEvent, KeyboardEnhancementFlags, PopKeyboardEnhancementFlags,
        PushKeyboardEnhancementFlags,
    },
    execute,
    terminal::supports_keyboard_enhancement,
};
use tokio::sync::{mpsc, oneshot};

/// Tracks the terminal's keyboard-enhancement push so restoration is exactly
/// once and safe to call from `Drop`.
struct KeyboardEnhancement {
    active: bool,
}

impl KeyboardEnhancement {
    fn enable() -> Self {
        let supported = supports_keyboard_enhancement().unwrap_or(false);
        if !supported {
            return Self { active: false };
        }
        let mut stdout = io::stdout();
        let active = execute!(
            stdout,
            PushKeyboardEnhancementFlags(KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES)
        )
        .is_ok();
        Self { active }
    }

    fn disable_with(&mut self, restore: impl FnOnce()) {
        if self.active {
            restore();
            self.active = false;
        }
    }

    fn disable(&mut self) {
        self.disable_with(|| {
            let mut stdout = io::stdout();
            let _ = execute!(stdout, PopKeyboardEnhancementFlags);
        });
    }
}

/// Owns the terminal and guarantees restoration, even when the loop exits
/// through an error.
struct TerminalSession {
    terminal: ratatui::DefaultTerminal,
    keyboard: KeyboardEnhancement,
    mouse_capture: bool,
    bracketed_paste: bool,
}

impl TerminalSession {
    fn new() -> Result<Self> {
        let terminal = ratatui::try_init()?;
        let mouse_capture = execute!(io::stdout(), crossterm::event::EnableMouseCapture).is_ok();
        let bracketed_paste =
            execute!(io::stdout(), crossterm::event::EnableBracketedPaste).is_ok();
        Ok(Self {
            terminal,
            keyboard: KeyboardEnhancement::enable(),
            mouse_capture,
            bracketed_paste,
        })
    }

    fn restore(&mut self) {
        self.keyboard.disable();
        if self.bracketed_paste {
            let _ = execute!(io::stdout(), crossterm::event::DisableBracketedPaste);
            self.bracketed_paste = false;
        }
        if self.mouse_capture {
            let _ = execute!(io::stdout(), crossterm::event::DisableMouseCapture);
            self.mouse_capture = false;
        }
    }
}

impl Drop for TerminalSession {
    fn drop(&mut self) {
        self.restore();
        ratatui::restore();
    }
}

/// Run the full-screen TUI as another client of the application runtime.
pub async fn run(app: App, session: Session) -> Result<()> {
    let mut terminal = TerminalSession::new()?;
    run_loop(&mut terminal.terminal, app, session).await
}

/// Build fresh presentation state for a session, including restored history,
/// endpoint metadata, settings, and project context.
fn build_state(app: &App, session: &Session) -> TuiState {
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
fn persist_prompt_history(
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
fn spawn_context_lookup(app: &Arc<App>, tx: &mpsc::UnboundedSender<UiEvent>, state: &TuiState) {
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

fn spawn_turn(
    app: &Arc<App>,
    tx: &mpsc::UnboundedSender<UiEvent>,
    mut turn_session: Session,
    prompt: String,
) -> (tokio::task::JoinHandle<()>, Cancellation) {
    let cancel = Cancellation::new();
    let cancel_task = cancel.clone();
    let app_task = Arc::clone(app);
    let tx = tx.clone();
    let handle = tokio::spawn(async move {
        let mut ui = ChannelUi::new(tx.clone(), app_task.approval_timeout());
        let result = app_task
            .run_turn_with_cancel(&mut turn_session, &prompt, &mut ui, &cancel_task)
            .await;
        let _ = tx.send(UiEvent::Finished {
            session: Box::new(turn_session),
            result,
        });
    });
    (handle, cancel)
}

/// Refresh background subagent snapshots and surface newly finished tasks in
/// the transcript.
fn sync_subagent_tasks(app: &App, state: &mut TuiState) -> bool {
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

async fn run_loop(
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
    let mut transcript_layout = None;

    let mut redraw = true;
    loop {
        if redraw {
            terminal.draw(|frame| {
                transcript_layout = Some(render::draw(frame, &mut state));
            })?;
            redraw = false;
        }

        tokio::select! {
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
                        state.finish(result);
                        state.session_metrics = current_session.meta.metrics.clone();
                        state.refresh_project_files();
                        state.git_status = app.git_status();
                        task = None;
                        cancellation = None;
                        if let Some(prompt) = state.pop_queued_prompt() {
                            persist_prompt_history(
                                &app,
                                &mut current_session,
                                &state.prompt_history,
                                &mut state.status,
                            );
                            let (handle, cancel) = spawn_turn(
                                &app,
                                &ui_tx,
                                current_session.clone(),
                                prompt,
                            );
                            task = Some(handle);
                            cancellation = Some(cancel);
                        }
                    }
                    UiEvent::CompactionFinished { session, result } => {
                        current_session = *session;
                        state.finish_compaction(result);
                        state.git_status = app.git_status();
                        task = None;
                        cancellation = None;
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
                if let CrosstermEvent::Key(key) = event
                {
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
                        Some(TuiCommand::ChangeDirectory(path)) => {
                            if task.is_some() {
                                state.status = "wait for the current turn to finish".into();
                                continue;
                            }
                            let Some(raw_path) = path else {
                                state.status = format!("project directory: {}", app.project_dir.display());
                                continue;
                            };
                            let raw_path = raw_path.trim();
                            let raw_path = raw_path
                                .strip_prefix('"')
                                .and_then(|path| path.strip_suffix('"'))
                                .or_else(|| {
                                    raw_path
                                        .strip_prefix('\'')
                                        .and_then(|path| path.strip_suffix('\''))
                                })
                                .unwrap_or(raw_path);
                            if raw_path.is_empty() {
                                state.status = "usage: /cd [path]".into();
                                continue;
                            }
                            let expanded = if raw_path == "~" {
                                dirs::home_dir().unwrap_or_else(|| PathBuf::from(raw_path))
                            } else if let Some(rest) = raw_path.strip_prefix("~/") {
                                dirs::home_dir()
                                    .map(|home| home.join(rest))
                                    .unwrap_or_else(|| PathBuf::from(raw_path))
                            } else {
                                PathBuf::from(raw_path)
                            };
                            let candidate = if expanded.is_absolute() {
                                expanded
                            } else {
                                app.project_dir.join(expanded)
                            };
                            let project_dir = match candidate.canonicalize() {
                                Ok(path) if path.is_dir() => path,
                                Ok(path) => {
                                    state.status = format!("not a directory: {}", path.display());
                                    continue;
                                }
                                Err(error) => {
                                    state.status = format!("cannot open directory '{}': {error}", candidate.display());
                                    continue;
                                }
                            };
                            let endpoint = current_session.meta.endpoint.clone();
                            let model = current_session.meta.model.clone();
                            let tool_mode = app.settings(&endpoint).tool_mode;
                            let next_app = match App::bootstrap(
                                Some(project_dir.clone()),
                                Some(app.config_path().to_path_buf()),
                                Some(endpoint),
                            ) {
                                Ok(next_app) => next_app,
                                Err(error) => {
                                    state.status = format!("cannot switch project: {error}");
                                    continue;
                                }
                            };
                            next_app.set_tool_mode(tool_mode);
                            let next_session = match next_app.latest_session() {
                                Ok(Some(session))
                                    if next_app.endpoint(&session.meta.endpoint).is_some() =>
                                {
                                    Ok(session)
                                }
                                Ok(_) => {
                                    let mut session = match next_app.new_session() {
                                        Ok(session) => session,
                                        Err(error) => {
                                            state.status = format!("cannot create project session: {error}");
                                            continue;
                                        }
                                    };
                                    next_app.select_model(&mut session, &model).map(|()| session)
                                }
                                Err(error) => Err(error),
                            };
                            match next_session {
                                Ok(session) => {
                                    app = Arc::new(next_app);
                                    current_session = session;
                                    app.clear_mcp_tools();
                                    state = build_state(&app, &current_session);
                                    spawn_context_lookup(&app, &ui_tx, &state);
                                    state.status = format!("project: {}", project_dir.display());
                                }
                                Err(error) => {
                                    state.status = format!("cannot switch project: {error}");
                                }
                            }
                        }
                        Some(TuiCommand::ReloadResources) => {
                            let resources = app.reload_resources();
                            state.apply_resources(&resources);
                            state.refresh_project_files();
                            state.git_status = app.git_status();
                            state.status = format!(
                                "reloaded {} instruction file(s) and {} skill(s)",
                                resources.sources.len(),
                                resources.skills.len()
                            );
                        }
                        Some(TuiCommand::InitInstructions) => {
                            match app.init_project_instructions() {
                                Ok(path) => {
                                    let resources = app.resources();
                                    state.apply_resources(&resources);
                                    state.refresh_project_files();
                                    state.status = format!(
                                        "created {} ({} instruction file(s) loaded)",
                                        path.display(),
                                        resources.sources.len()
                                    );
                                    state.entries.push(state::TranscriptEntry::new(
                                        state::Speaker::System,
                                        state.status.clone(),
                                    ));
                                }
                                Err(error) => {
                                    state.status = error.to_string();
                                }
                            }
                        }
                        Some(TuiCommand::PinFile(path)) => {
                            match app.pin_project_file(&path) {
                                Ok(message) => {
                                    state.apply_resources(&app.resources());
                                    state.status = message;
                                }
                                Err(error) => {
                                    state.status = error.to_string();
                                }
                            }
                        }
                        Some(TuiCommand::UnpinFile(path)) => {
                            match app.unpin_project_file(&path) {
                                Ok(message) => {
                                    state.apply_resources(&app.resources());
                                    state.status = message;
                                }
                                Err(error) => {
                                    state.status = error.to_string();
                                }
                            }
                        }
                        Some(TuiCommand::Undo) => {
                            if task.is_some() {
                                state.status = "wait for the current turn to finish".into();
                                continue;
                            }
                            match app.undo_last_turn(&current_session) {
                                Ok(outcome) => {
                                    let message = outcome.summary();
                                    state.status = message.clone();
                                    state.entries.push(state::TranscriptEntry::new(
                                        state::Speaker::System,
                                        message,
                                    ));
                                    state.refresh_project_files();
                                    state.git_status = app.git_status();
                                }
                                Err(error) => {
                                    let message = error.to_string();
                                    state.status = message.clone();
                                    state.entries.push(state::TranscriptEntry::new(
                                        state::Speaker::Error,
                                        message,
                                    ));
                                }
                            }
                        }
                        Some(TuiCommand::Update) => {
                            if task.is_some() {
                                state.status = "wait for the current turn to finish".into();
                                continue;
                            }
                            if state.update_busy {
                                state.status = "an update is already running".into();
                                continue;
                            }
                            state.update_busy = true;
                            state.status = "updating Hilo from source…".into();
                            let tx = ui_tx.clone();
                            tokio::spawn(async move {
                                let progress = tx.clone();
                                let result = hilo_core::update::self_update(move |line| {
                                    let _ = progress.send(UiEvent::UpdateProgress(line));
                                })
                                .await;
                                let _ = tx.send(UiEvent::UpdateFinished(result));
                            });
                        }
                        Some(TuiCommand::OpenGit) => {
                            let status = app.git_status();
                            let diff = if status.is_some() {
                                app.git_diff().unwrap_or_default()
                            } else {
                                String::new()
                            };
                            state.git_status = status.clone();
                            state.git_modal = Some(state::GitModal {
                                status,
                                diff,
                                agent_files: state.agent_files.clone(),
                                scroll: 0,
                            });
                        }
                        Some(TuiCommand::OpenPermissions) => {
                            state.open_permissions_modal_with_rules(
                                app.permission_grant_list(),
                                app.persistent_permission_list(),
                            );
                        }
                        Some(TuiCommand::RevokePermissionGrant { tool, risk }) => {
                            let removed = app.revoke_permission_grant(&tool, risk);
                            state.refresh_permission_state(
                                app.permission_grant_list(),
                                app.persistent_permission_list(),
                            );
                            if let Some(modal) = &mut state.permissions_modal {
                                modal.status = Some(if removed {
                                    format!("revoked always-allow for {tool} ({})", state::risk_label(risk))
                                } else {
                                    "grant was already inactive".into()
                                });
                            }
                        }
                        Some(TuiCommand::RevokePersistentRule { tool, risk }) => {
                            match app.revoke_persistent_permission_rule(&tool, risk) {
                                Ok(removed) => {
                                    state.refresh_permission_state(
                                        app.permission_grant_list(),
                                        app.persistent_permission_list(),
                                    );
                                    if let Some(modal) = &mut state.permissions_modal {
                                        modal.status = Some(if removed {
                                            format!(
                                                "removed persistent rule for {tool} ({})",
                                                state::risk_label(risk)
                                            )
                                        } else {
                                            "rule was already inactive".into()
                                        });
                                    }
                                }
                                Err(error) => {
                                    if let Some(modal) = &mut state.permissions_modal {
                                        modal.status =
                                            Some(format!("failed to save permission rule: {error}"));
                                    }
                                }
                            }
                        }
                        Some(TuiCommand::ClearPermissionGrants) => {
                            app.clear_permission_grants();
                            state.refresh_permission_state(
                                app.permission_grant_list(),
                                app.persistent_permission_list(),
                            );
                            if let Some(modal) = &mut state.permissions_modal {
                                modal.status = Some("cleared all session grants".into());
                            }
                        }
                        Some(TuiCommand::ClearPersistentRules) => {
                            match app.clear_persistent_permission_rules() {
                                Ok(()) => {
                                    state.refresh_permission_state(
                                        app.permission_grant_list(),
                                        app.persistent_permission_list(),
                                    );
                                    if let Some(modal) = &mut state.permissions_modal {
                                        modal.status = Some("cleared all persistent rules".into());
                                    }
                                }
                                Err(error) => {
                                    if let Some(modal) = &mut state.permissions_modal {
                                        modal.status =
                                            Some(format!("failed to save permission rules: {error}"));
                                    }
                                }
                            }
                        }
                        Some(TuiCommand::McpCatalog) => {
                            let app_task = Arc::clone(&app);
                            let tx = ui_tx.clone();
                            tokio::spawn(async move {
                                let _ = tx.send(UiEvent::McpCatalog(app_task.mcp_catalog().await));
                            });
                        }
                        Some(TuiCommand::McpImportCodex) => {
                            match app.import_codex_mcp() {
                                Ok(0) => state.status = "Codex MCP servers were already imported".into(),
                                Ok(count) => state.status = format!(
                                    "imported {count} Codex MCP server(s); use /mcp to inspect"
                                ),
                                Err(error) => state.status = format!("Codex MCP import failed: {error}"),
                            }
                        }
                        Some(TuiCommand::McpSetup(service)) => {
                            state.status = match service.as_str() {
                                "google-calendar" => "Google Calendar: configure and OAuth-authorize its MCP server outside Hilo, then import via /mcp import-codex or add it to Hilo config. See docs/guides/mcp.md".into(),
                                "notion" | "obsidian" => format!(
                                    "{service}: configure a compatible MCP server and env-based credentials in Codex, then run /mcp import-codex. See docs/guides/mcp.md"
                                ),
                                _ => "usage: /mcp setup google-calendar|notion|obsidian".into(),
                            };
                        }
                        Some(TuiCommand::McpToggle { name, enabled }) => {
                            let app_task = Arc::clone(&app);
                            let tx = ui_tx.clone();
                            tokio::spawn(async move {
                                let result = app_task.set_mcp_tool_enabled(&name, enabled).await;
                                if result.is_ok() {
                                    let _ = tx.send(UiEvent::McpCatalog(app_task.mcp_catalog().await));
                                } else {
                                    let _ = tx.send(UiEvent::McpCatalog(result.map(|_| Vec::new())));
                                }
                            });
                        }
                        Some(TuiCommand::Submit(prompt)) => {
                            if task.is_some() {
                                continue;
                            }
                            persist_prompt_history(
                                &app,
                                &mut current_session,
                                &state.prompt_history,
                                &mut state.status,
                            );
                            let (handle, cancel) = spawn_turn(
                                &app,
                                &ui_tx,
                                current_session.clone(),
                                prompt,
                            );
                            task = Some(handle);
                            cancellation = Some(cancel);
                        }
                        Some(TuiCommand::Interrupt) => {
                            if let Some(cancellation) = &cancellation {
                                cancellation.cancel();
                            }
                        }
                        Some(TuiCommand::CancelTool) => {
                            if let Some(cancellation) = &cancellation {
                                cancellation.cancel_tool();
                            }
                        }
                        Some(TuiCommand::RunSubagent {
                            prompt,
                            endpoint,
                            model,
                            background,
                        }) => {
                            persist_prompt_history(
                                &app,
                                &mut current_session,
                                &state.prompt_history,
                                &mut state.status,
                            );
                            if background {
                                let id = app.spawn_subagent_task(
                                    &current_session,
                                    prompt,
                                    endpoint,
                                    model,
                                );
                                state.status =
                                    format!("started {id}; use /tasks to inspect or cancel");
                                sync_subagent_tasks(&app, &mut state);
                            } else {
                                if task.is_some() {
                                    state.status =
                                        "wait for the current turn to finish".to_string();
                                    continue;
                                }
                                let app_task = Arc::clone(&app);
                                let session_snapshot = current_session.clone();
                                let tx = ui_tx.clone();
                                let cancel = Cancellation::new();
                                let subagent_cancel = cancel.clone();
                                task = Some(tokio::spawn(async move {
                                    match app_task
                                        .run_subagent_with_model(
                                            &session_snapshot,
                                            &prompt,
                                            endpoint.as_deref(),
                                            model.as_deref(),
                                            &subagent_cancel,
                                        )
                                        .await
                                    {
                                        Ok(output) => {
                                            let _ = tx.send(UiEvent::Text(output));
                                            let _ = tx.send(UiEvent::Finished {
                                                session: Box::new(session_snapshot),
                                                result: Ok(hilo_core::agent::TurnOutcome::default()),
                                            });
                                        }
                                        Err(error) => {
                                            let _ = tx.send(UiEvent::Finished {
                                                session: Box::new(session_snapshot),
                                                result: Err(error),
                                            });
                                        }
                                    }
                                }));
                            }
                        }
                        Some(TuiCommand::OpenTasks) => {
                            state.tasks_open = true;
                            sync_subagent_tasks(&app, &mut state);
                        }
                        Some(TuiCommand::CancelSubagentTask(id)) => {
                            if app.cancel_subagent_task(&id) {
                                state.status = format!("cancelling {id}…");
                            } else {
                                state.status = format!("{id} is not running");
                            }
                            sync_subagent_tasks(&app, &mut state);
                        }
                        Some(TuiCommand::ClearFinishedTasks) => {
                            let removed = app.clear_finished_subagent_tasks();
                            sync_subagent_tasks(&app, &mut state);
                            state.status = if removed == 0 {
                                "no finished tasks to clear".into()
                            } else {
                                format!("cleared {removed} finished task(s)")
                            };
                        }
                        Some(TuiCommand::SwitchModel(name)) => {
                            if task.is_some() {
                                state.status = "wait for the current turn to finish".to_string();
                                continue;
                            }
                            match app.switch_endpoint(&mut current_session, &name) {
                                Ok(endpoint) => {
                                    state.endpoint = endpoint.name;
                                    state.model = endpoint.model;
                                    state.context_tokens = None;
                                    state.sync_context_window();
                                    spawn_context_lookup(&app, &ui_tx, &state);
                                    state.status = "model switched".to_string();
                                }
                                Err(error) => {
                                    state.status = error.to_string();
                                }
                            }
                        }
                        Some(TuiCommand::AddOllamaServer { name, base_url }) => {
                            if task.is_some() {
                                state.status = "wait for the current turn to finish".to_string();
                                continue;
                            }
                            match app.add_ollama_endpoint(&name, &base_url, None) {
                                Ok(summary) => {
                                    state.endpoints = app.endpoints();
                                    if let Ok(endpoint) =
                                        app.switch_endpoint(&mut current_session, &summary.name)
                                    {
                                        state.endpoint = endpoint.name.clone();
                                        state.model = endpoint.model;
                                        state.context_tokens = None;
                                        state.sync_context_window();
                                        spawn_context_lookup(&app, &ui_tx, &state);
                                    }
                                    state.models_loading = true;
                                    state.models_error = None;
                                    let app_task = Arc::clone(&app);
                                    let tx = ui_tx.clone();
                                    let endpoint_name = summary.name.clone();
                                    tokio::spawn(async move {
                                        let result = app_task.list_models(&endpoint_name).await;
                                        let _ = tx.send(UiEvent::Models(result));
                                    });
                                    state.status = format!(
                                        "added Ollama server '{}' ({}); checking connection…",
                                        summary.name, base_url
                                    );
                                }
                                Err(error) => {
                                    state.status = error.to_string();
                                }
                            }
                        }
                        Some(TuiCommand::RemoveEndpoint(name)) => {
                            if task.is_some() {
                                state.status = "wait for the current turn to finish".to_string();
                                continue;
                            }
                            match app.remove_endpoint(&name) {
                                Ok(()) => {
                                    state.endpoints = app.endpoints();
                                    if state.endpoint == name
                                        && let Some(first) = state.endpoints.first().cloned()
                                        && let Ok(endpoint) =
                                            app.switch_endpoint(&mut current_session, &first.name)
                                    {
                                        state.endpoint = endpoint.name;
                                        state.model = endpoint.model;
                                        state.context_tokens = None;
                                        state.sync_context_window();
                                        spawn_context_lookup(&app, &ui_tx, &state);
                                    }
                                    state.status = format!("removed endpoint '{name}'");
                                }
                                Err(error) => {
                                    state.status = error.to_string();
                                }
                            }
                        }
                        Some(TuiCommand::SaveSettings(settings)) => {
                            let endpoint = current_session.meta.endpoint.clone();
                            match app.save_settings(&endpoint, &settings) {
                                Ok(path) => {
                                    let saved = app.settings(&endpoint);
                                    state.endpoints = app.endpoints();
                                    state.settings.saved = saved.clone();
                                    state.settings.values = saved;
                                    state.settings.editing = None;
                                    state.settings.status = None;
                                    state.show_reasoning = state.settings.values.show_reasoning;
                                    state.context_window = None;
                                    state.sync_context_window();
                                    spawn_context_lookup(&app, &ui_tx, &state);
                                    if let Some(modal) = &mut state.permissions_modal {
                                        modal.status = Some(format!(
                                            "permission policy saved to {} (applies to future turns)",
                                            path.display()
                                        ));
                                    }
                                    state.status = format!("settings saved to {}", path.display());
                                }
                                Err(error) => {
                                    let message = format!("settings save failed: {error}");
                                    state.settings.status = Some(message.clone());
                                    if let Some(modal) = &mut state.permissions_modal {
                                        modal.status = Some(message.clone());
                                    }
                                    state.status = message;
                                }
                            }
                        }
                        Some(TuiCommand::LoadModels(endpoint)) => {
                            let app_task = Arc::clone(&app);
                            let tx = ui_tx.clone();
                            tokio::spawn(async move {
                                let result = app_task.list_models(&endpoint).await;
                                let _ = tx.send(UiEvent::Models(result));
                            });
                        }
                        Some(TuiCommand::SelectModel(model)) => {
                            match app.select_model(&mut current_session, &model) {
                                Ok(()) => {
                                    state.model = model;
                                    state.context_tokens = None;
                                    state.sync_context_window();
                                    spawn_context_lookup(&app, &ui_tx, &state);
                                    state.status = "model selected".to_string();
                                }
                                Err(error) => state.status = error.to_string(),
                            }
                        }
                        Some(TuiCommand::NewSession) => {
                            if task.is_some() {
                                state.status = "wait for the current turn to finish".to_string();
                                continue;
                            }
                            match app.new_session() {
                                Ok(session) => {
                                    app.clear_mcp_tools();
                                    current_session = session;
                                    state = build_state(&app, &current_session);
                                    spawn_context_lookup(&app, &ui_tx, &state);
                                    state.status = format!("new session {}", state.session_id);
                                }
                                Err(error) => {
                                    state.status = format!("new session failed: {error}");
                                }
                            }
                        }
                        Some(TuiCommand::OpenSessions) => {
                            if task.is_some() {
                                state.status = "wait for the current turn to finish".to_string();
                                continue;
                            }
                            match app.sessions() {
                                Ok(sessions) if sessions.is_empty() => {
                                    state.status = "no saved sessions".to_string();
                                }
                                Ok(sessions) => state.open_session_picker(sessions),
                                Err(error) => {
                                    state.status = format!("could not list sessions: {error}");
                                }
                            }
                        }
                        Some(TuiCommand::SearchSessions(query)) => {
                            match app.search_sessions(&query) {
                                Ok(hits) if hits.is_empty() => {
                                    state.session_picker_open = false;
                                    state.status =
                                        format!("no saved sessions match \"{}\"", query.trim());
                                }
                                Ok(hits) => {
                                    let count = hits.len();
                                    state.open_session_search(hits, &query);
                                    state.status =
                                        format!("{count} saved session match(es) · Enter resume");
                                }
                                Err(error) => {
                                    state.status = format!("could not search sessions: {error}");
                                }
                            }
                        }
                        Some(TuiCommand::ResumeSession(id)) => {
                            if task.is_some() {
                                state.status = "wait for the current turn to finish".to_string();
                                continue;
                            }
                            match app.resume_session(&id) {
                                Ok(resumed) => {
                                    app.clear_mcp_tools();
                                    current_session = resumed;
                                    state = build_state(&app, &current_session);
                                    spawn_context_lookup(&app, &ui_tx, &state);
                                    state.status = format!("resumed session {}", state.session_id);
                                }
                                Err(error) => {
                                    state.session_picker_open = false;
                                    state.status = format!("resume failed: {error}");
                                }
                            }
                        }
                        Some(TuiCommand::RenameSession(title)) => {
                            if task.is_some() {
                                state.status = "wait for the current turn to finish".to_string();
                                continue;
                            }
                            match app.rename_session(&mut current_session, Some(&title)) {
                                Ok(()) => {
                                    state.session_title = current_session.meta.title.clone();
                                    let name = current_session.meta.display_name();
                                    state.status = format!("renamed session to {name}");
                                }
                                Err(error) => {
                                    state.status = format!("rename failed: {error}");
                                }
                            }
                        }
                        Some(TuiCommand::RenameSavedSession { id, title }) => {
                            if task.is_some() {
                                state.status = "wait for the current turn to finish".to_string();
                                continue;
                            }
                            match app.rename_session_by_id(&id, Some(&title)) {
                                Ok(meta) => {
                                    let renamed_active = meta.id.starts_with(&state.session_id);
                                    let name = meta.display_name();
                                    match app.sessions() {
                                        Ok(sessions) => state.reload_session_picker(sessions),
                                        Err(error) => {
                                            state.status =
                                                format!("could not refresh sessions: {error}");
                                            continue;
                                        }
                                    }
                                    if renamed_active {
                                        state.session_title = meta.title.clone();
                                    }
                                    state.status = format!("renamed session to {name}");
                                }
                                Err(error) => {
                                    state.status = format!("rename failed: {error}");
                                }
                            }
                        }
                        Some(TuiCommand::ExportSession(raw)) => {
                            if task.is_some() {
                                state.status = "wait for the current turn to finish".to_string();
                                continue;
                            }
                            let path = if raw.trim().is_empty() {
                                app.default_export_path(&current_session)
                            } else {
                                PathBuf::from(raw.trim())
                            };
                            match app.export_session(&current_session, &path) {
                                Ok(path) => {
                                    state.status = format!("exported session to {}", path.display());
                                }
                                Err(error) => {
                                    state.status = format!("export failed: {error}");
                                }
                            }
                        }
                        Some(TuiCommand::ImportSession(raw)) => {
                            if task.is_some() {
                                state.status = "wait for the current turn to finish".to_string();
                                continue;
                            }
                            match app.import_session(Path::new(raw.trim())) {
                                Ok(imported) => {
                                    app.clear_mcp_tools();
                                    current_session = imported;
                                    state = build_state(&app, &current_session);
                                    spawn_context_lookup(&app, &ui_tx, &state);
                                    state.status = format!("imported session {}", state.session_id);
                                }
                                Err(error) => {
                                    state.status = format!("import failed: {error}");
                                }
                            }
                        }
                        Some(TuiCommand::DeleteSession(id)) => {
                            if task.is_some() {
                                state.status = "wait for the current turn to finish".to_string();
                                continue;
                            }
                            match app.delete_session(&id) {
                                Ok(meta) => {
                                    let name = meta.display_name();
                                    match app.sessions() {
                                        Ok(sessions) => state.reload_session_picker(sessions),
                                        Err(error) => {
                                            state.session_delete_confirm = None;
                                            state.status =
                                                format!("could not refresh sessions: {error}");
                                            continue;
                                        }
                                    }
                                    state.status = format!("deleted session {name}");
                                }
                                Err(error) => {
                                    state.session_delete_confirm = None;
                                    state.status = format!("delete failed: {error}");
                                }
                            }
                        }
                        Some(TuiCommand::OpenForkPicker) => {
                            if task.is_some() {
                                state.status = "wait for the current turn to finish".to_string();
                                continue;
                            }
                            let entries = state::ForkEntry::from_session(&current_session);
                            state.open_fork_picker(entries);
                        }
                        Some(TuiCommand::ForkSession(title)) => {
                            if task.is_some() {
                                state.status = "wait for the current turn to finish".to_string();
                                continue;
                            }
                            let parent = current_session.meta.display_name();
                            match app.fork_session(&current_session, title.as_deref()) {
                                Ok(forked) => {
                                    app.clear_mcp_tools();
                                    current_session = forked;
                                    state = build_state(&app, &current_session);
                                    spawn_context_lookup(&app, &ui_tx, &state);
                                    state.status = format!(
                                        "forked session {} from {parent}",
                                        state.session_id
                                    );
                                }
                                Err(error) => {
                                    state.status = format!("fork failed: {error}");
                                }
                            }
                        }
                        Some(TuiCommand::ForkSessionAt { entry_index, title }) => {
                            if task.is_some() {
                                state.status = "wait for the current turn to finish".to_string();
                                continue;
                            }
                            let parent = current_session.meta.display_name();
                            match app.fork_session_at(
                                &current_session,
                                entry_index,
                                title.as_deref(),
                            ) {
                                Ok(forked) => {
                                    current_session = forked;
                                    state = build_state(&app, &current_session);
                                    spawn_context_lookup(&app, &ui_tx, &state);
                                    state.status = format!(
                                        "forked session {} from {parent} at message {}",
                                        state.session_id,
                                        entry_index + 1
                                    );
                                }
                                Err(error) => {
                                    state.status = format!("fork failed: {error}");
                                }
                            }
                        }
                        Some(TuiCommand::Copy(text)) => {
                            match clipboard::copy_text(&text) {
                                Ok(()) => {
                                    state.status = format!(
                                        "copied {} char{} to clipboard",
                                        text.chars().count(),
                                        if text.chars().count() == 1 { "" } else { "s" }
                                    );
                                }
                                Err(error) => state.status = format!("copy failed: {error}"),
                            }
                        }
                        Some(TuiCommand::Compact(instructions)) => {
                            if task.is_some() {
                                state.status = "wait for the current turn to finish".to_string();
                                continue;
                            }
                            let cancel = Cancellation::new();
                            cancellation = Some(cancel.clone());
                            state.start_compaction();
                            let app_task = Arc::clone(&app);
                            let tx = ui_tx.clone();
                            let mut compact_session = current_session.clone();
                            task = Some(tokio::spawn(async move {
                                let result = app_task
                                    .compact_session_with_cancel(
                                        &mut compact_session,
                                        instructions.as_deref(),
                                        &cancel,
                                    )
                                    .await;
                                let _ = tx.send(UiEvent::CompactionFinished {
                                    session: Box::new(compact_session),
                                    result,
                                });
                            }));
                        }
                        Some(TuiCommand::Login(provider)) => {
                            if task.is_some() || state.auth_busy {
                                state.status = "wait for the current turn to finish".to_string();
                                continue;
                            }
                            if !state.auth_busy {
                                state.auth_busy = true;
                                state.status = "signing in…".to_string();
                            }
                            let app_task = Arc::clone(&app);
                            let tx = ui_tx.clone();
                            tokio::spawn(async move {
                                let mut interaction = ChannelAuthInteraction::new(tx.clone(), true);
                                let result = app_task
                                    .auth()
                                    .login(
                                        provider.as_deref(),
                                        LoginOptions::default(),
                                        &mut interaction,
                                    )
                                    .await;
                                let _ = tx.send(UiEvent::AuthFinished(result));
                            });
                        }
                        Some(TuiCommand::Logout(provider)) => {
                            if task.is_some() || state.auth_busy {
                                state.status = "wait for the current turn to finish".to_string();
                                continue;
                            }
                            let manager = app.auth().clone();
                            match logout_in_tui(&manager, provider, &mut state, &ui_tx) {
                                Ok(()) => {}
                                Err(error) => state.status = format!("logout failed: {error}"),
                            }
                        }
                        Some(TuiCommand::Approve {
                            request_id,
                            decision,
                        }) => {
                            if let Some(pending) = state.take_approval(&request_id) {
                                let _ = pending.respond.send(decision);
                            }
                        }
                        None => {}
                    }
                }
            }
        }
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

fn logout_in_tui(
    manager: &hilo_core::auth::AuthManager,
    provider: Option<String>,
    state: &mut TuiState,
    tx: &mpsc::UnboundedSender<UiEvent>,
) -> Result<()> {
    let selected = match provider {
        Some(provider) => provider,
        None => {
            let stored: Vec<_> = manager
                .status(None)?
                .into_iter()
                .filter(|status| status.stored_type.is_some())
                .collect();
            match stored.len() {
                0 => {
                    state.status = "no stored credentials".to_string();
                    return Ok(());
                }
                1 => stored[0].provider.clone(),
                _ => {
                    let options: Vec<AuthOption> = stored
                        .iter()
                        .map(|status| AuthOption::new(status.provider.clone(), status.name.clone()))
                        .collect();
                    let (respond, response) = oneshot::channel();
                    state.open_auth_prompt(
                        AuthPrompt::select("Select a provider to log out of:", options, None),
                        respond,
                    );
                    let manager = manager.clone();
                    let tx = tx.clone();
                    tokio::spawn(async move {
                        let result = match response.await {
                            Ok(Ok(selected)) => {
                                manager.logout(&selected).map(|removed| (selected, removed))
                            }
                            Ok(Err(error)) => Err(error),
                            Err(_) => Err(HiloError::Auth("sign-out cancelled".to_string())),
                        };
                        let _ = tx.send(UiEvent::LogoutFinished(result));
                    });
                    return Ok(());
                }
            }
        }
    };
    let name = manager
        .status(Some(&selected))
        .ok()
        .and_then(|mut statuses| statuses.pop())
        .map(|status| status.name)
        .unwrap_or_else(|| selected.clone());
    let removed = manager.logout(&selected)?;
    if removed {
        state.status = format!("logged out of {name}");
        state.entries.push(state::TranscriptEntry::new(
            state::Speaker::System,
            format!("Logged out of {name}"),
        ));
    } else {
        state.status = format!("{name} had no stored credential");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keyboard_enhancement_restores_exactly_once() {
        let mut keyboard = KeyboardEnhancement { active: true };
        let mut restores = 0;
        keyboard.disable_with(|| restores += 1);
        keyboard.disable_with(|| restores += 1);
        assert_eq!(restores, 1);
        assert!(!keyboard.active);
    }

    #[test]
    fn disabled_keyboard_enhancement_is_a_noop() {
        let mut keyboard = KeyboardEnhancement { active: false };
        let mut restores = 0;
        keyboard.disable_with(|| restores += 1);
        assert_eq!(restores, 0);
    }
}
