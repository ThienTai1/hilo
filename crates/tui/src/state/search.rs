//! Transcript search and prompt history focus helpers.

use super::*;

impl TuiState {
    pub(super) fn has_focusable_transcript_entries(&self) -> bool {
        self.entries.iter().any(|entry| {
            matches!(entry.speaker, Speaker::Tool)
                || (self.show_reasoning && matches!(entry.speaker, Speaker::Reasoning))
        })
    }

    /// Select the first tool/reasoning card for keyboard navigation.
    pub(super) fn focus_transcript(&mut self) -> bool {
        let Some(index) = self.entries.iter().position(|entry| {
            matches!(entry.speaker, Speaker::Tool)
                || (self.show_reasoning && matches!(entry.speaker, Speaker::Reasoning))
        }) else {
            return false;
        };
        self.transcript_focus = true;
        self.focused_entry = index;
        true
    }

    pub(super) fn recall_history(&mut self, older: bool) {
        let single_line = !self.input.contains('\n');
        if !single_line {
            return;
        }
        if self.prompt_history.is_empty() {
            return;
        }
        if older {
            match self.history_index {
                None => {
                    self.record_composer_edit(None);
                    self.history_draft = self.input.clone();
                    let index = self.prompt_history.len() - 1;
                    self.history_index = Some(index);
                    self.input = self.prompt_history[index].clone();
                }
                Some(0) => return,
                Some(index) => {
                    self.record_composer_edit(None);
                    self.history_index = Some(index - 1);
                    self.input = self.prompt_history[index - 1].clone();
                }
            }
        } else {
            let Some(index) = self.history_index else {
                return;
            };
            if index + 1 < self.prompt_history.len() {
                self.record_composer_edit(None);
                self.history_index = Some(index + 1);
                self.input = self.prompt_history[index + 1].clone();
            } else {
                self.record_composer_edit(None);
                self.history_index = None;
                self.input = std::mem::take(&mut self.history_draft);
            }
        }
        self.cursor = self.input.chars().count();
        self.palette_dismissed = true;
        self.status = match self.history_index {
            Some(index) => format!(
                "history {}/{} · ↑/↓ browse · Esc clear",
                index + 1,
                self.prompt_history.len()
            ),
            None => "draft restored".into(),
        };
    }

    /// Whether a transcript search query is currently active.
    pub fn search_active(&self) -> bool {
        !self.search_query.trim().is_empty()
    }

    /// Open the search prompt (Ctrl+F). Clears any previous search.
    pub(super) fn open_search(&mut self) {
        self.search_open = true;
        self.search_query.clear();
        self.search_matches.clear();
        self.search_match_index = 0;
        self.transcript_focus = false;
        self.palette_dismissed = true;
        self.cancel_armed = false;
        self.cancel_tool_armed = false;
        self.status = "search transcript".into();
    }

    pub(super) fn search_matches_for(&self, query: &str) -> Vec<usize> {
        let query = query.trim().to_lowercase();
        if query.is_empty() {
            return Vec::new();
        }
        self.entries
            .iter()
            .enumerate()
            .filter(|(_, entry)| entry.text.to_lowercase().contains(&query))
            .map(|(index, _)| index)
            .collect()
    }

    /// Recompute live matches while typing in the search prompt.
    pub(super) fn update_search_live(&mut self) {
        self.search_matches = self.search_matches_for(&self.search_query);
        self.search_match_index = 0;
        self.scroll_to_entry = self.search_matches.first().copied();
    }

    /// Commit a query (from `/find` or the search prompt), compute matches,
    /// and jump to the first hit.
    pub(super) fn apply_search(&mut self, query: &str) {
        self.search_query = query.trim().to_string();
        self.search_matches = self.search_matches_for(&self.search_query);
        self.search_match_index = 0;
        if let Some(&index) = self.search_matches.first() {
            self.scroll_to_entry = Some(index);
            self.status = format!(
                "match 1/{} · n/N next/prev · Esc clear",
                self.search_matches.len()
            );
        } else if self.search_query.is_empty() {
            self.status = "search cleared".into();
        } else {
            self.status = format!("no matches for \"{}\"", self.search_query);
        }
    }

    /// Cycle through active search hits, wrapping at either end.
    pub(super) fn cycle_search(&mut self, forward: bool) {
        if self.search_matches.is_empty() {
            self.status = if self.search_active() {
                format!("no matches for \"{}\"", self.search_query.trim())
            } else {
                "no active search · Ctrl+F or /find <text>".into()
            };
            return;
        }
        let count = self.search_matches.len();
        self.search_match_index = if forward {
            (self.search_match_index + 1) % count
        } else {
            (self.search_match_index + count - 1) % count
        };
        let entry = self.search_matches[self.search_match_index];
        self.scroll_to_entry = Some(entry);
        self.status = format!(
            "match {}/{} · n/N next/prev · Esc clear",
            self.search_match_index + 1,
            count
        );
    }

    pub(super) fn clear_search(&mut self) {
        self.search_open = false;
        self.search_query.clear();
        self.search_matches.clear();
        self.search_match_index = 0;
        self.status = "search cleared".into();
    }

    pub(super) fn search_key(&mut self, k: KeyEvent) -> Action {
        if let Some(action) =
            crate::tui::keymap::global_action(k, self.running, &self.settings.values.keybindings)
        {
            return action;
        }
        match k.code {
            KeyCode::Esc => {
                self.clear_search();
                Action::None
            }
            KeyCode::Enter => {
                self.search_open = false;
                let query = self.search_query.clone();
                self.apply_search(&query);
                Action::None
            }
            KeyCode::Up => {
                self.cycle_search(false);
                Action::None
            }
            KeyCode::Down | KeyCode::Tab => {
                self.cycle_search(true);
                Action::None
            }
            KeyCode::Backspace => {
                self.search_query.pop();
                self.update_search_live();
                Action::None
            }
            KeyCode::Char('u') | KeyCode::Char('U')
                if k.modifiers.contains(KeyModifiers::CONTROL) =>
            {
                self.search_query.clear();
                self.update_search_live();
                Action::None
            }
            KeyCode::Char(character)
                if !k
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
            {
                self.search_query.push(character);
                self.update_search_live();
                Action::None
            }
            _ => Action::None,
        }
    }
}
