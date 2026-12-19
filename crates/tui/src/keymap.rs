//! Key-to-action boundary. State owns the current context; this module is the
//! single entry point used by the application event loop.
use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

use crate::tui::state::{Action, TuiState};

pub fn handle_key(state: &mut TuiState, key: KeyEvent) -> Action {
    if key.kind != KeyEventKind::Press {
        return Action::None;
    }
    state.handle_key(key)
}

/// Resolve shortcuts that apply regardless of the active TUI component.
pub fn global_action(key: KeyEvent, running: bool) -> Option<Action> {
    if !key.modifiers.contains(KeyModifiers::CONTROL) {
        return None;
    }
    match key.code {
        KeyCode::Char('c') => Some(if running {
            Action::Interrupt
        } else {
            Action::Quit
        }),
        KeyCode::Char('l') => Some(Action::Refresh),
        _ => None,
    }
}
