//! Settings modal key handling and input byte indexing.

use super::*;

impl TuiState {
    pub(super) fn byte_index(&self) -> usize {
        self.input
            .char_indices()
            .nth(self.cursor)
            .map(|(i, _)| i)
            .unwrap_or(self.input.len())
    }
    pub(super) fn settings_key(&mut self, k: KeyEvent) -> Action {
        if self.settings.editing.is_some() {
            match k.code {
                KeyCode::Esc => {
                    self.settings.editing = None;
                    self.settings.status = None;
                }
                KeyCode::Enter => {
                    self.settings.commit();
                }
                KeyCode::Backspace => {
                    if let Some(v) = &mut self.settings.editing {
                        v.pop();
                    }
                }
                KeyCode::Char('u') if k.modifiers.contains(KeyModifiers::CONTROL) => {
                    if let Some(v) = &mut self.settings.editing {
                        v.clear();
                    }
                }
                KeyCode::Char(c) => {
                    let allowed = match self.settings.field().kind() {
                        SettingKind::Number => c.is_ascii_digit(),
                        SettingKind::Text => !c.is_control(),
                        SettingKind::Bool | SettingKind::Choice => false,
                    };
                    if allowed && let Some(v) = &mut self.settings.editing {
                        v.push(c);
                    }
                }
                _ => {}
            }
            return Action::None;
        }
        if k.code == KeyCode::Char('s') {
            return Action::SaveSettings(self.settings.values.clone());
        }
        match k.code {
            KeyCode::Esc => {
                self.settings.values = self.settings.saved.clone();
                self.settings.open = false;
                self.settings.editing = None;
                self.settings.status = None;
            }
            KeyCode::Up => self.settings.move_selection(-1),
            KeyCode::Down | KeyCode::Tab => self.settings.move_selection(1),
            KeyCode::PageUp => self.settings.move_selection(-5),
            KeyCode::PageDown => self.settings.move_selection(5),
            KeyCode::Left => self.settings.cycle_selected(true),
            KeyCode::Right => self.settings.cycle_selected(false),
            KeyCode::Enter | KeyCode::Char(' ') => self.settings.activate(),
            _ => {}
        }
        Action::None
    }
}
