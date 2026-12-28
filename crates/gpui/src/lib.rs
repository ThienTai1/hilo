//! GPUI native client for Hilo Core.
//!
//! The agent runs on a Tokio task and presents through [`channel::GuiChannelUi`];
//! the view drains those events on GPUI's foreground executor and renders the
//! transcript, composer, and approval/question modals.

pub mod channel;
pub mod commands;
pub mod composer;
pub mod desktop;
pub mod markdown;
pub mod state;
pub mod transcript;
pub mod view;

use std::sync::{Arc, Mutex};

use hilo_core::app::App;
use hilo_core::error::Result;
use hilo_core::session::Session;

/// Launch the GPUI window for an interactive chat session. Blocks until the
/// window closes.
pub fn run(app: App, session: Session) -> Result<()> {
    let state = Arc::new(Mutex::new(state::ChatState::new()));
    // GPUI owns the main thread and its event loop. Reuse the caller's Tokio
    // runtime when launched from async code (such as the CLI); otherwise create
    // one for the lifetime of the window.
    match tokio::runtime::Handle::try_current() {
        Ok(tokio) => view::launch(app, session, state, tokio),
        Err(_) => {
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()?;
            view::launch(app, session, state, runtime.handle().clone())
        }
    }
}
