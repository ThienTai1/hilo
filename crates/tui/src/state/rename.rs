//! Session rename dialog handling.

use super::*;

impl TuiState {
    pub(super) fn open_rename(&mut self, initial: Option<String>) {
        self.rename_target = None;
        let title = initial
            .or_else(|| self.session_title.clone())
            .unwrap_or_default();
        let cursor = title.chars().count();
        self.rename = Some(RenameState {
            input: title,
            cursor,
        });
        self.palette_dismissed = true;
    }

    pub(super) fn rename_key(&mut self, k: KeyEvent) -> Action {
        if let Some(action) =
            crate::tui::keymap::global_action(k, self.running, &self.settings.values.keybindings)
        {
            return action;
        }
        match k.code {
            KeyCode::Esc => {
                self.rename = None;
                self.rename_target = None;
                Action::None
            }
            KeyCode::Enter
                if !k
                    .modifiers
                    .intersects(KeyModifiers::SHIFT | KeyModifiers::ALT) =>
            {
                let title = self
                    .rename
                    .as_ref()
                    .map(|rename| rename.input.trim().to_string())
                    .unwrap_or_default();
                self.rename = None;
                match self.rename_target.take() {
                    Some(id) => Action::RenameSavedSession { id, title },
                    None => Action::RenameSession(title),
                }
            }
            _ => {
                let Some(rename) = self.rename.as_mut() else {
                    return Action::None;
                };
                match k.code {
                    KeyCode::Backspace if rename.cursor > 0 => {
                        let index = rename
                            .input
                            .char_indices()
                            .nth(rename.cursor - 1)
                            .map(|(index, _)| index)
                            .unwrap_or(0);
                        let width = rename.input[index..]
                            .chars()
                            .next()
                            .map_or(0, char::len_utf8);
                        rename.input.replace_range(index..index + width, "");
                        rename.cursor -= 1;
                    }
                    KeyCode::Delete if rename.cursor < rename.input.chars().count() => {
                        let index = rename
                            .input
                            .char_indices()
                            .nth(rename.cursor)
                            .map(|(index, _)| index)
                            .unwrap_or(rename.input.len());
                        let width = rename.input[index..]
                            .chars()
                            .next()
                            .map_or(0, char::len_utf8);
                        rename.input.replace_range(index..index + width, "");
                    }
                    KeyCode::Left => rename.cursor = rename.cursor.saturating_sub(1),
                    KeyCode::Right => {
                        rename.cursor = (rename.cursor + 1).min(rename.input.chars().count());
                    }
                    KeyCode::Home => rename.cursor = 0,
                    KeyCode::End => rename.cursor = rename.input.chars().count(),
                    KeyCode::Char(character)
                        if !k
                            .modifiers
                            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
                    {
                        let index = rename
                            .input
                            .char_indices()
                            .nth(rename.cursor)
                            .map(|(index, _)| index)
                            .unwrap_or(rename.input.len());
                        rename.input.insert(index, character);
                        rename.cursor += 1;
                    }
                    _ => {}
                }
                Action::None
            }
        }
    }
}
