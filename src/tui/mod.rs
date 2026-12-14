pub mod channel;
pub mod command;
mod markdown;
mod render;
pub mod state;

use std::{
    io,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};

use crossterm::{
    event::{
        self, Event as CrosstermEvent, KeyEventKind, KeyboardEnhancementFlags,
        PopKeyboardEnhancementFlags, PushKeyboardEnhancementFlags,
    },
    execute,
    terminal::supports_keyboard_enhancement,
};
use tokio::sync::mpsc;

use crate::agent::Cancellation;
use crate::app::App;
use crate::error::Result;
use crate::project::ProjectInfo;
use crate::session::Session;

use channel::{ChannelUi, UiEvent};
use command::TuiCommand;
use state::TuiState;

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
}

impl TerminalSession {
    fn new() -> Result<Self> {
        let terminal = ratatui::try_init()?;
        let mouse_capture = execute!(io::stdout(), crossterm::event::EnableMouseCapture).is_ok();
        Ok(Self {
            terminal,
            keyboard: KeyboardEnhancement::enable(),
            mouse_capture,
        })
    }

    fn restore(&mut self) {
        self.keyboard.disable();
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

async fn run_loop(
    terminal: &mut ratatui::DefaultTerminal,
    app: App,
    session: Session,
) -> Result<()> {
    let mut current_session = session;

    let app = Arc::new(app);
    let mut state = TuiState::from_session(&current_session);
    state.configure(
        app.endpoints(),
        app.settings(&current_session.meta.endpoint),
    );
    let project = ProjectInfo::detect(&app.project_dir);
    state.project = project.root.display().to_string();
    state.configure_context(
        project.git_branch,
        app.resources
            .sources
            .iter()
            .filter_map(|path| path.file_name()?.to_str().map(str::to_owned))
            .collect(),
    );

    let (ui_tx, mut ui_rx) = mpsc::unbounded_channel::<UiEvent>();
    let (event_tx, mut event_rx) = mpsc::unbounded_channel::<CrosstermEvent>();
    let stop = Arc::new(AtomicBool::new(false));
    spawn_event_reader(event_tx, Arc::clone(&stop));

    let mut ticker = tokio::time::interval(Duration::from_millis(120));
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    let mut task: Option<tokio::task::JoinHandle<()>> = None;
    let mut cancellation: Option<Cancellation> = None;

    loop {
        terminal.draw(|frame| render::draw(frame, &state))?;

        tokio::select! {
            _ = ticker.tick() => {
                state.tick = state.tick.wrapping_add(1);
            }
            Some(event) = ui_rx.recv() => {
                match event {
                    UiEvent::Finished { session, result } => {
                        current_session = *session;
                        state.finish(result);
                        task = None;
                        cancellation = None;
                    }
                    other => state.apply_event(other),
                }
            }
            Some(event) = event_rx.recv() => {
                if let CrosstermEvent::Mouse(mouse) = event {
                    match mouse.kind {
                        crossterm::event::MouseEventKind::ScrollUp => state.scroll_transcript(true, 3),
                        crossterm::event::MouseEventKind::ScrollDown => state.scroll_transcript(false, 3),
                        _ => {}
                    }
                    if mouse.kind == crossterm::event::MouseEventKind::Down(crossterm::event::MouseButton::Left) {
                        let index = mouse.row.saturating_sub(2) as usize;
                        if let Some(entry) = state.entries.get_mut(index)
                            && matches!(entry.speaker, state::Speaker::Reasoning | state::Speaker::Tool)
                        { entry.expanded = !entry.expanded; }
                    }
                }
                if let CrosstermEvent::Key(key) = event
                    && key.kind == KeyEventKind::Press
                {
                    match state.handle_key(key).into_command() {
                        Some(TuiCommand::Quit) => {
                            if let Some(cancellation) = &cancellation {
                                cancellation.cancel();
                            }
                            break;
                        }
                        Some(TuiCommand::Refresh) => {
                            terminal.clear()?;
                        }
                        Some(TuiCommand::Submit(prompt)) => {
                            if task.is_some() {
                                continue;
                            }
                            let cancel = Cancellation::new();
                            cancellation = Some(cancel.clone());
                            let app_task = Arc::clone(&app);
                            let tx = ui_tx.clone();
                            let mut turn_session = current_session.clone();
                            task = Some(tokio::spawn(async move {
                                let mut ui =
                                    ChannelUi::new(tx.clone(), app_task.approval_timeout());
                                let result = app_task
                                    .run_turn_with_cancel(
                                        &mut turn_session,
                                        &prompt,
                                        &mut ui,
                                        &cancel,
                                    )
                                    .await;
                                let _ = tx.send(UiEvent::Finished {
                                    session: Box::new(turn_session),
                                    result,
                                });
                            }));
                        }
                        Some(TuiCommand::Interrupt) => {
                            if let Some(cancellation) = &cancellation {
                                cancellation.cancel();
                            }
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
                                    state.status = "model switched".to_string();
                                }
                                Err(error) => {
                                    state.status = error.to_string();
                                }
                            }
                        }
                        Some(TuiCommand::SaveSettings(settings)) => {
                            match app.save_settings(&current_session.meta.endpoint, &settings) {
                                Ok(path) => state.status = format!("settings saved to {}", path.display()),
                                Err(error) => state.status = format!("settings save failed: {error}"),
                            }
                        }
                        Some(TuiCommand::LoadOllamaModels(endpoint)) => {
                            let app_task = Arc::clone(&app);
                            let tx = ui_tx.clone();
                            tokio::spawn(async move {
                                let result = app_task.installed_ollama_models(&endpoint).await;
                                let _ = tx.send(UiEvent::OllamaModels(result));
                            });
                        }
                        Some(TuiCommand::SelectOllamaModel(model)) => {
                            match app.select_ollama_model(&mut current_session, &model) {
                                Ok(()) => {
                                    state.model = model;
                                    state.status = "Ollama model selected".to_string();
                                }
                                Err(error) => state.status = error.to_string(),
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

fn spawn_event_reader(tx: mpsc::UnboundedSender<CrosstermEvent>, stop: Arc<AtomicBool>) {
    thread::spawn(move || {
        while !stop.load(Ordering::Relaxed) {
            match event::poll(Duration::from_millis(100)) {
                Ok(true) => match event::read() {
                    Ok(event) => {
                        if tx.send(event).is_err() {
                            break;
                        }
                    }
                    Err(_) => break,
                },
                Ok(false) => {}
                Err(_) => break,
            }
        }
    });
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
