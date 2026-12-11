pub mod channel;
mod render;
pub mod state;

use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};

use crossterm::event::{self, Event as CrosstermEvent, KeyEventKind};
use tokio::sync::mpsc;

use crate::app::App;
use crate::error::Result;
use crate::session::Session;

use channel::{ChannelUi, UiEvent};
use state::{Action, TuiState};

/// Run the full-screen TUI as another client of the application runtime.
pub async fn run(app: App, session: Session) -> Result<()> {
    let mut terminal = ratatui::try_init()?;
    let result = run_loop(&mut terminal, app, session).await;
    ratatui::restore();
    result
}

async fn run_loop(
    terminal: &mut ratatui::DefaultTerminal,
    app: App,
    session: Session,
) -> Result<()> {
    let app = Arc::new(app);
    let mut current_session = session;
    let mut state = TuiState::from_session(&current_session);

    let (ui_tx, mut ui_rx) = mpsc::unbounded_channel::<UiEvent>();
    let (event_tx, mut event_rx) = mpsc::unbounded_channel::<CrosstermEvent>();
    let stop = Arc::new(AtomicBool::new(false));
    spawn_event_reader(event_tx, Arc::clone(&stop));

    let mut ticker = tokio::time::interval(Duration::from_millis(120));
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    let mut task: Option<tokio::task::JoinHandle<()>> = None;

    loop {
        terminal.draw(|frame| render::draw(frame, &state))?;

        tokio::select! {
            _ = ticker.tick() => {
                state.tick = state.tick.wrapping_add(1);
            }
            Some(event) = ui_rx.recv() => {
                match event {
                    UiEvent::Reasoning(text) => state.push_reasoning(&text),
                    UiEvent::Text(text) => state.push_stream(&text),
                    UiEvent::ToolStart { name, args } => state.start_tool(&name, &args),
                    UiEvent::ToolResult { name, is_error, preview } => {
                        state.finish_tool(&name, is_error, &preview);
                    }
                    UiEvent::Approval { info, respond } => {
                        state.pending = Some(state::PendingApproval { info, respond });
                    }
                    UiEvent::Finished { session, result } => {
                        current_session = *session;
                        state.finish(result);
                        task = None;
                    }
                }
            }
            Some(event) = event_rx.recv() => {
                if let CrosstermEvent::Key(key) = event
                    && key.kind == KeyEventKind::Press
                {
                    match state.handle_key(key) {
                        Action::Quit => break,
                        Action::Submit(prompt) => {
                            let app = Arc::clone(&app);
                            let tx = ui_tx.clone();
                            let mut turn_session = current_session.clone();
                            task = Some(tokio::spawn(async move {
                                let mut ui = ChannelUi::new(tx.clone());
                                let result = app
                                    .run_turn(&mut turn_session, &prompt, &mut ui)
                                    .await;
                                let _ = tx.send(UiEvent::Finished {
                                    session: Box::new(turn_session),
                                    result,
                                });
                            }));
                        }
                        Action::Approval(approved) => {
                            if let Some(pending) = state.pending.take() {
                                let _ = pending.respond.send(approved);
                            }
                        }
                        Action::None => {}
                    }
                }
            }
        }
    }

    stop.store(true, Ordering::Relaxed);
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
