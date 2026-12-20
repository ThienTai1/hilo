//! System clipboard bridge for the TUI client. Kept outside the state machine
//! so key handling and command parsing stay pure and testable.

/// Copy UTF-8 text to the system clipboard.
pub fn copy_text(text: &str) -> Result<(), String> {
    let mut clipboard = arboard::Clipboard::new().map_err(|error| error.to_string())?;
    clipboard
        .set_text(text.to_string())
        .map_err(|error| error.to_string())
}
