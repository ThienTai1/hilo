//! Global shortcuts, transcript search/history navigation, and composer key handling.

use super::*;

impl TuiState {
    pub(super) fn handle_global_key(&mut self, k: KeyEvent) -> Action {
        if self.input.is_empty()
            && self.search_active()
            && matches!(k.code, KeyCode::Char('n') | KeyCode::Char('N'))
            && !k
                .modifiers
                .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
        {
            self.cycle_search(k.code == KeyCode::Char('n'));
            return Action::None;
        }
        if self.input.is_empty()
            && matches!(k.code, KeyCode::Up | KeyCode::Down)
            && !self.prompt_history.is_empty()
            && !k
                .modifiers
                .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
        {
            self.recall_history(k.code == KeyCode::Up);
            return Action::None;
        }
        if self.input.is_empty()
            && matches!(k.code, KeyCode::Up | KeyCode::Down)
            && (k.modifiers.contains(KeyModifiers::ALT) || self.prompt_history.is_empty())
            && self.has_focusable_transcript_entries()
        {
            self.focus_transcript();
            return Action::None;
        }
        if let Some(action) =
            crate::tui::keymap::global_action(k, self.running, &self.settings.values.keybindings)
        {
            return action;
        }
        if k.modifiers.contains(KeyModifiers::CONTROL) {
            if !self.settings.open {
                if matches!(k.code, KeyCode::Char('z') | KeyCode::Char('Z')) {
                    if k.modifiers.contains(KeyModifiers::SHIFT) {
                        self.redo_composer();
                    } else {
                        self.undo_composer();
                    }
                    return Action::None;
                }
                if matches!(k.code, KeyCode::Char('r') | KeyCode::Char('R')) {
                    self.redo_composer();
                    return Action::None;
                }
                if matches!(k.code, KeyCode::Char('w') | KeyCode::Char('W')) {
                    self.delete_word_before_cursor();
                    return Action::None;
                }
                match k.code {
                    KeyCode::Left => {
                        self.move_cursor_word_left();
                        return Action::None;
                    }
                    KeyCode::Right => {
                        self.move_cursor_word_right();
                        return Action::None;
                    }
                    KeyCode::Backspace => {
                        self.delete_word_before_cursor();
                        return Action::None;
                    }
                    KeyCode::Delete => {
                        self.delete_word_after_cursor();
                        return Action::None;
                    }
                    _ => {}
                }
            }
            if self.settings.open && self.settings.editing.is_some() && k.code == KeyCode::Char('u')
            {
                if let Some(v) = &mut self.settings.editing {
                    v.clear();
                }
                return Action::None;
            }
            if self.settings.open && k.code == KeyCode::Char('s') {
                if self.settings.editing.is_some() && !self.settings.commit() {
                    return Action::None;
                }
                return Action::SaveSettings(self.settings.values.clone());
            }
            return match k.code {
                KeyCode::Char('j') => {
                    self.record_composer_edit(None);
                    self.reset_history_nav();
                    self.input.insert(self.byte_index(), '\n');
                    self.cursor += 1;
                    Action::None
                }
                _ => Action::None,
            };
        }
        if self.settings.open {
            return self.settings_key(k);
        }
        if k.code == KeyCode::Esc && self.running {
            if self.cancel_armed {
                let cancel_tool = self.cancel_tool_armed && self.tool_running();
                self.cancel_armed = false;
                self.cancel_tool_armed = false;
                return if cancel_tool {
                    Action::CancelTool
                } else {
                    Action::Interrupt
                };
            }
            self.cancel_armed = true;
            self.cancel_tool_armed = self.tool_running();
            self.palette_dismissed = true;
            return Action::None;
        }
        if self.palette_visible() {
            let suggestions = self.suggestions();
            match k.code {
                KeyCode::Up => {
                    self.palette_selected = self.palette_selected.saturating_sub(1);
                    return Action::None;
                }
                KeyCode::Down => {
                    self.palette_selected =
                        (self.palette_selected + 1).min(suggestions.len().saturating_sub(1));
                    return Action::None;
                }
                KeyCode::Tab => {
                    if let Some(suggestion) = suggestions.get(self.palette_selected) {
                        let suggestion = suggestion.clone();
                        self.accept_suggestion(&suggestion);
                    }
                    return Action::None;
                }
                KeyCode::Esc => {
                    self.palette_dismissed = true;
                    return Action::None;
                }
                KeyCode::Enter
                    if !k
                        .modifiers
                        .intersects(KeyModifiers::SHIFT | KeyModifiers::ALT) =>
                {
                    if let Some(suggestion) = suggestions.get(self.palette_selected) {
                        if suggestion.kind == SuggestionKind::File {
                            let suggestion = suggestion.clone();
                            self.accept_suggestion(&suggestion);
                            return Action::None;
                        }
                        self.accept_suggestion(suggestion);
                        self.input = self.input.trim_end().to_string();
                        self.cursor = self.input.chars().count();
                    }
                    self.palette_dismissed = true;
                    if self.running {
                        return self.steer_prompt();
                    }
                    return self.submit_or_command();
                }
                _ => {}
            }
        }
        if matches!(k.code, KeyCode::Up | KeyCode::Down)
            && !k
                .modifiers
                .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
            && (self.input.is_empty() || !self.input.contains('\n'))
            && (!self.prompt_history.is_empty() || self.history_index.is_some())
        {
            self.recall_history(k.code == KeyCode::Up);
            return Action::None;
        }
        match k.code {
            KeyCode::Enter if k.modifiers.contains(KeyModifiers::ALT) && self.running => {
                self.queue_prompt()
            }
            KeyCode::Enter
                if k.modifiers
                    .intersects(KeyModifiers::SHIFT | KeyModifiers::ALT) =>
            {
                self.record_composer_edit(None);
                self.reset_history_nav();
                self.input.insert(self.byte_index(), '\n');
                self.cursor += 1;
                Action::None
            }
            KeyCode::Enter if !self.running => self.submit_or_command(),
            KeyCode::Enter if self.running => self.steer_prompt(),
            KeyCode::Char('s') if k.modifiers.contains(KeyModifiers::CONTROL) => {
                Action::SaveSettings(self.settings.values.clone())
            }
            KeyCode::Char(c) => {
                self.record_composer_edit(Some(ComposerEditKind::Typing));
                self.reset_history_nav();
                let i = self
                    .input
                    .char_indices()
                    .nth(self.cursor)
                    .map(|(i, _)| i)
                    .unwrap_or(self.input.len());
                self.input.insert(i, c);
                self.cursor += 1;
                self.palette_selected = 0;
                self.palette_dismissed = false;
                Action::None
            }
            KeyCode::Backspace
                if k.modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
            {
                self.delete_word_before_cursor();
                Action::None
            }
            KeyCode::Backspace => {
                self.reset_history_nav();
                let index = self.byte_index();
                let token_before = self
                    .paste_chunks
                    .iter()
                    .any(|chunk| self.input[..index].ends_with(&chunk.token));
                if token_before {
                    self.record_composer_edit(None);
                    self.remove_paste_token_before_cursor();
                } else if self.cursor > 0 {
                    self.record_composer_edit(Some(ComposerEditKind::Deleting));
                    let i = self
                        .input
                        .char_indices()
                        .nth(self.cursor - 1)
                        .map(|(i, _)| i)
                        .unwrap_or(0);
                    let n = self.input[i..].chars().next().unwrap().len_utf8();
                    self.input.replace_range(i..i + n, "");
                    self.cursor -= 1;
                    self.prune_paste_chunks();
                }
                Action::None
            }
            KeyCode::Delete
                if k.modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
            {
                self.delete_word_after_cursor();
                Action::None
            }
            KeyCode::Delete => {
                self.delete_after_cursor();
                Action::None
            }
            KeyCode::Left
                if k.modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
            {
                self.move_cursor_word_left();
                Action::None
            }
            KeyCode::Left => {
                self.break_composer_edit();
                self.cursor = self.cursor.saturating_sub(1);
                Action::None
            }
            KeyCode::Right
                if k.modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
            {
                self.move_cursor_word_right();
                Action::None
            }
            KeyCode::Right => {
                self.break_composer_edit();
                self.cursor = (self.cursor + 1).min(self.input.chars().count());
                Action::None
            }
            KeyCode::Home => {
                self.break_composer_edit();
                self.cursor = 0;
                Action::None
            }
            KeyCode::End => {
                self.break_composer_edit();
                self.cursor = self.input.chars().count();
                Action::None
            }
            KeyCode::PageUp => {
                self.scroll_transcript(true, 8);
                Action::None
            }
            KeyCode::PageDown => {
                self.scroll_transcript(false, 8);
                Action::None
            }
            KeyCode::Esc if self.input.is_empty() && self.search_active() => {
                self.clear_search();
                Action::None
            }
            KeyCode::Esc => {
                if !self.input.is_empty() || !self.paste_chunks.is_empty() {
                    self.record_composer_edit(None);
                    self.input.clear();
                    self.cursor = 0;
                    self.paste_chunks.clear();
                }
                self.reset_history_nav();
                Action::None
            }
            _ => Action::None,
        }
    }
}
