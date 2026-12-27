//! Terminal lifecycle and keyboard-enhancement restoration.

use super::*;
use crossterm::execute;

/// Tracks the terminal's keyboard-enhancement push so restoration is exactly
/// once and safe to call from `Drop`.
pub(super) struct KeyboardEnhancement {
    pub(super) active: bool,
}

impl KeyboardEnhancement {
    pub(super) fn enable() -> Self {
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

    pub(super) fn disable_with(&mut self, restore: impl FnOnce()) {
        if self.active {
            restore();
            self.active = false;
        }
    }

    pub(super) fn disable(&mut self) {
        self.disable_with(|| {
            let mut stdout = io::stdout();
            let _ = execute!(stdout, PopKeyboardEnhancementFlags);
        });
    }
}

/// Owns the terminal and guarantees restoration, even when the loop exits
/// through an error.
pub(super) struct TerminalSession {
    pub(super) terminal: ratatui::DefaultTerminal,
    pub(super) keyboard: KeyboardEnhancement,
    pub(super) mouse_capture: bool,
    pub(super) bracketed_paste: bool,
}

impl TerminalSession {
    pub(super) fn new() -> Result<Self> {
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

    pub(super) fn restore(&mut self) {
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
