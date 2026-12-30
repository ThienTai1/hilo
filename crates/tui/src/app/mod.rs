//! Full-screen terminal client loop for the application runtime.
//!
//! Focused pieces live in submodules: terminal lifecycle, state/task helpers,
//! event loop, and grouped command handlers.

use super::state;
use super::{
    channel::{ChannelAuthInteraction, ChannelUi, UiEvent},
    command::TuiCommand,
    state::TuiState,
};
use crate::tui::{clipboard, event, keymap};
use hilo_core::{
    agent::{Cancellation, Steering},
    app::App,
    auth::{AuthOption, AuthPrompt, LoginOptions},
    error::{HiloError, Result},
    project::ProjectInfo,
    session::Session,
};
use std::{
    collections::VecDeque,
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
    terminal::supports_keyboard_enhancement,
};
use tokio::sync::{mpsc, oneshot};

#[path = "../render.rs"]
mod render;

mod commands;
mod commands_a;
mod commands_b;
mod commands_c;
mod helpers;
mod logout;
mod run;
mod terminal;

#[cfg(test)]
mod tests_prelude {
    pub(super) use super::terminal::KeyboardEnhancement;
}
#[cfg(test)]
mod tests;

/// Run the full-screen TUI as another client of the application runtime.
pub async fn run(app: App, session: Session) -> Result<()> {
    let mut terminal = terminal::TerminalSession::new()?;
    run::run_loop(&mut terminal.terminal, app, session).await
}
