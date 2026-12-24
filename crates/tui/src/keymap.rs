//! Key-to-action boundary. State owns the current context; this module is the
//! single entry point used by the application event loop.
use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use hilo_core::config::{KeyBindingsConfig, KeyChord};

use crate::tui::state::{Action, TuiState};

pub fn handle_key(state: &mut TuiState, key: KeyEvent) -> Action {
    if key.kind != KeyEventKind::Press {
        return Action::None;
    }
    state.handle_key(key)
}

/// Semantic actions that can be rebound under `[settings.keybindings]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BindingAction {
    Search,
    CopyLatest,
    CopyCodeBlock,
    ToggleReasoning,
    Refresh,
    Interrupt,
    ToggleSidebar,
}

impl BindingAction {
    pub fn chord(self, bindings: &KeyBindingsConfig) -> &KeyChord {
        match self {
            BindingAction::Search => &bindings.search,
            BindingAction::CopyLatest => &bindings.copy_latest,
            BindingAction::CopyCodeBlock => &bindings.copy_code_block,
            BindingAction::ToggleReasoning => &bindings.toggle_reasoning,
            BindingAction::Refresh => &bindings.refresh,
            BindingAction::Interrupt => &bindings.interrupt,
            BindingAction::ToggleSidebar => &bindings.toggle_sidebar,
        }
    }
}

/// Match a terminal key event against a configured chord.
pub fn matches(key: KeyEvent, chord: &KeyChord) -> bool {
    let Some((name, inherent_shift)) = key_name(key.code) else {
        return false;
    };
    let control = key.modifiers.contains(KeyModifiers::CONTROL);
    let alt = key.modifiers.contains(KeyModifiers::ALT);
    let shift = key.modifiers.contains(KeyModifiers::SHIFT) || inherent_shift;
    control == chord.control && alt == chord.alt && shift == chord.shift && name == chord.key
}

/// Return the configured action bound to this key event, if any.
pub fn action_for_key(key: KeyEvent, bindings: &KeyBindingsConfig) -> Option<BindingAction> {
    const ACTIONS: [BindingAction; 7] = [
        BindingAction::Interrupt,
        BindingAction::Refresh,
        BindingAction::Search,
        BindingAction::CopyLatest,
        BindingAction::CopyCodeBlock,
        BindingAction::ToggleReasoning,
        BindingAction::ToggleSidebar,
    ];
    ACTIONS
        .into_iter()
        .find(|action| matches(key, action.chord(bindings)))
        .or_else(|| {
            // Preserve the pre-keybinding Ctrl+Shift+C copy shortcut unless the
            // user explicitly bound that chord to another action.
            (key.modifiers.contains(KeyModifiers::CONTROL)
                && key.modifiers.contains(KeyModifiers::SHIFT)
                && !key.modifiers.contains(KeyModifiers::ALT)
                && matches!(key.code, KeyCode::Char('c') | KeyCode::Char('C')))
            .then_some(BindingAction::CopyLatest)
        })
}

/// True when this key resolves to the given semantic action, including
/// compatibility aliases.
pub fn matches_action(key: KeyEvent, action: BindingAction, bindings: &KeyBindingsConfig) -> bool {
    action_for_key(key, bindings) == Some(action)
}

fn key_name(code: KeyCode) -> Option<(String, bool)> {
    match code {
        KeyCode::Char(' ') => Some(("space".to_string(), false)),
        KeyCode::Char(character) => {
            let inherent_shift = character.is_ascii_uppercase();
            let name = character.to_ascii_lowercase().to_string();
            if !character.is_ascii() {
                return None;
            }
            Some((name, inherent_shift))
        }
        KeyCode::Enter => Some(("enter".to_string(), false)),
        KeyCode::Esc => Some(("esc".to_string(), false)),
        KeyCode::Tab => Some(("tab".to_string(), false)),
        KeyCode::Backspace => Some(("backspace".to_string(), false)),
        KeyCode::Delete => Some(("delete".to_string(), false)),
        KeyCode::Up => Some(("up".to_string(), false)),
        KeyCode::Down => Some(("down".to_string(), false)),
        KeyCode::Left => Some(("left".to_string(), false)),
        KeyCode::Right => Some(("right".to_string(), false)),
        KeyCode::Home => Some(("home".to_string(), false)),
        KeyCode::End => Some(("end".to_string(), false)),
        KeyCode::PageUp => Some(("pageup".to_string(), false)),
        KeyCode::PageDown => Some(("pagedown".to_string(), false)),
        KeyCode::F(number) if (1..=12).contains(&number) => Some((format!("f{number}"), false)),
        _ => None,
    }
}

/// Resolve shortcuts that apply regardless of the active TUI component.
/// Only interrupt/quit and refresh are globally dispatched; other bindings are
/// handled by the composer/transcript key path.
pub fn global_action(key: KeyEvent, running: bool, bindings: &KeyBindingsConfig) -> Option<Action> {
    if key.kind != KeyEventKind::Press && key.kind != KeyEventKind::Repeat {
        return None;
    }
    match action_for_key(key, bindings)? {
        BindingAction::Interrupt => Some(if running {
            Action::Interrupt
        } else {
            Action::Quit
        }),
        BindingAction::Refresh => Some(Action::Refresh),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::KeyEventState;

    fn key(code: KeyCode, modifiers: KeyModifiers) -> KeyEvent {
        KeyEvent {
            code,
            modifiers,
            kind: KeyEventKind::Press,
            state: KeyEventState::NONE,
        }
    }

    #[test]
    fn default_bindings_match_expected_keys() {
        let bindings = KeyBindingsConfig::default();
        assert_eq!(
            action_for_key(key(KeyCode::Char('c'), KeyModifiers::CONTROL), &bindings),
            Some(BindingAction::Interrupt)
        );
        assert_eq!(
            action_for_key(key(KeyCode::Char('l'), KeyModifiers::CONTROL), &bindings),
            Some(BindingAction::Refresh)
        );
        assert_eq!(
            action_for_key(key(KeyCode::Char('f'), KeyModifiers::CONTROL), &bindings),
            Some(BindingAction::Search)
        );
        assert_eq!(
            action_for_key(key(KeyCode::Char('y'), KeyModifiers::CONTROL), &bindings),
            Some(BindingAction::CopyLatest)
        );
        assert_eq!(
            action_for_key(
                key(
                    KeyCode::Char('C'),
                    KeyModifiers::CONTROL | KeyModifiers::SHIFT
                ),
                &bindings
            ),
            Some(BindingAction::CopyLatest)
        );
        assert_eq!(
            action_for_key(key(KeyCode::Char('g'), KeyModifiers::CONTROL), &bindings),
            Some(BindingAction::CopyCodeBlock)
        );
        assert_eq!(
            action_for_key(key(KeyCode::Char('t'), KeyModifiers::CONTROL), &bindings),
            Some(BindingAction::ToggleReasoning)
        );
        assert_eq!(
            action_for_key(key(KeyCode::Char('b'), KeyModifiers::CONTROL), &bindings),
            Some(BindingAction::ToggleSidebar)
        );
    }

    #[test]
    fn rebinding_moves_the_action_and_frees_the_old_key() {
        let bindings = KeyBindingsConfig {
            search: KeyChord::parse("alt+s").unwrap(),
            ..Default::default()
        };
        assert_eq!(
            action_for_key(key(KeyCode::Char('f'), KeyModifiers::CONTROL), &bindings),
            None
        );
        assert_eq!(
            action_for_key(key(KeyCode::Char('s'), KeyModifiers::ALT), &bindings),
            Some(BindingAction::Search)
        );
    }

    #[test]
    fn shifted_bindings_require_shift_and_function_keys_work() {
        let bindings = KeyBindingsConfig {
            copy_code_block: KeyChord::parse("ctrl+shift+c").unwrap(),
            toggle_sidebar: KeyChord::parse("f2").unwrap(),
            ..Default::default()
        };
        assert_eq!(
            action_for_key(key(KeyCode::Char('C'), KeyModifiers::CONTROL), &bindings),
            Some(BindingAction::CopyCodeBlock)
        );
        assert_eq!(
            action_for_key(
                key(
                    KeyCode::Char('c'),
                    KeyModifiers::CONTROL | KeyModifiers::SHIFT
                ),
                &bindings
            ),
            Some(BindingAction::CopyCodeBlock)
        );
        assert_eq!(
            action_for_key(key(KeyCode::Char('c'), KeyModifiers::CONTROL), &bindings),
            Some(BindingAction::Interrupt)
        );
        assert_eq!(
            action_for_key(key(KeyCode::F(2), KeyModifiers::NONE), &bindings),
            Some(BindingAction::ToggleSidebar)
        );
    }
}
