//! Composer editing, paste placeholders, undo/redo, and queued prompts.

use super::*;

/// Maximum undo snapshots retained; bounds memory for very large drafts.
pub const MAX_COMPOSER_UNDO: usize = 100;

/// Pasted text at or above either threshold collapses to a placeholder token.
pub const LARGE_PASTE_CHARS: usize = 800;
pub const LARGE_PASTE_LINES: usize = 10;
/// Hard ceiling for one paste event; larger payloads are ignored rather than
/// blocking the event loop.
pub const MAX_PASTE_CHARS: usize = 1_000_000;

/// Normalize pasted text from terminal/editor conventions into composer text:
/// CRLF/CR become LF, tabs expand to four spaces, control characters other
/// than newline are dropped, and trailing newlines are trimmed.
pub fn normalize_pasted_text(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();
    while let Some(character) = chars.next() {
        match character {
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                out.push('\n');
            }
            '\t' => out.push_str("    "),
            '\n' => out.push('\n'),
            character if character.is_control() => {}
            character => out.push(character),
        }
    }
    let trimmed = out.trim_end_matches('\n');
    trimmed.to_string()
}

/// Collapse pasted text for display as a single-line or multi-line placeholder.
fn paste_token(index: usize, text: &str) -> String {
    let lines = text.split('\n').count();
    let chars = text.chars().count() as u64;
    if lines > 1 {
        format!(
            "[Pasted text #{index} · {} lines · {} chars]",
            lines,
            format_tokens(chars)
        )
    } else {
        format!("[Pasted text #{index} · {} chars]", format_tokens(chars))
    }
}

fn single_line_paste(text: &str) -> String {
    text.replace('\n', " ")
}

fn word_char_class(character: char) -> u8 {
    if character.is_whitespace() {
        0
    } else if character.is_alphanumeric() || character == '_' {
        1
    } else {
        2
    }
}

/// Cursor index at the start of the previous word/punctuation run.
fn word_left_index(chars: &[char], cursor: usize) -> usize {
    let mut index = cursor.min(chars.len());
    while index > 0 && chars[index - 1].is_whitespace() {
        index -= 1;
    }
    if index == 0 {
        return 0;
    }
    let class = word_char_class(chars[index - 1]);
    while index > 0
        && !chars[index - 1].is_whitespace()
        && word_char_class(chars[index - 1]) == class
    {
        index -= 1;
    }
    index
}

/// Cursor index at the end of the next word/punctuation run, skipping any
/// intervening whitespace.
fn word_right_index(chars: &[char], cursor: usize) -> usize {
    let len = chars.len();
    let mut index = cursor.min(len);
    while index < len && chars[index].is_whitespace() {
        index += 1;
    }
    if index >= len {
        return len;
    }
    let class = word_char_class(chars[index]);
    while index < len && !chars[index].is_whitespace() && word_char_class(chars[index]) == class {
        index += 1;
    }
    index
}

impl TuiState {
    fn clear_composer_after_queue(&mut self) {
        self.input.clear();
        self.cursor = 0;
        self.paste_chunks.clear();
        self.clear_composer_undo();
        self.reset_history_nav();
        self.palette_dismissed = true;
        self.cancel_armed = false;
        self.cancel_tool_armed = false;
    }

    /// Send a prompt now. When a turn is running, steering preempts the active
    /// model stream or tool so the message reaches the model immediately.
    pub(super) fn submit_prompt(&mut self, prompt: String) -> Action {
        self.record_prompt_history(&prompt);
        if self.running {
            self.pending_steering.push(prompt.clone());
            self.status = format!(
                "sending now · interrupting current step ({} pending)",
                self.pending_steering.len()
            );
            return Action::Steer(prompt);
        }
        self.push_user(prompt.clone());
        self.running = true;
        self.status = "working…".into();
        self.turn_usage = TokenUsage::default();
        self.turn_started = Some(Instant::now());
        self.turn_elapsed = None;
        self.turn_tool_calls = 0;
        Action::Submit(prompt)
    }

    /// Queue a follow-up that waits until the current task finishes.
    pub(super) fn queue_prompt(&mut self) -> Action {
        let expanded = self.expand_pastes(&self.input);
        let prompt = expanded.trim().to_string();
        if prompt.is_empty() {
            return Action::None;
        }
        if prompt.starts_with('/') {
            return self.submit_or_command();
        }
        self.clear_composer_after_queue();
        self.prompt_queue.push(prompt);
        self.status = format!(
            "queued follow-up ({} waiting) · will send when the current task ends",
            self.prompt_queue.len()
        );
        Action::None
    }

    /// Show a steering message once the agent has injected it into the
    /// conversation. Any partial stream is finalized first so the new user
    /// entry appears after the interrupted answer. Matching the oldest equal
    /// pending entry keeps FIFO order.
    pub fn deliver_steering(&mut self, text: &str) {
        if let Some(index) = self
            .pending_steering
            .iter()
            .position(|pending| pending == text)
        {
            self.pending_steering.remove(index);
        }
        self.flush_stream();
        self.push_user(text.to_string());
        self.status = "sent · working…".into();
    }

    /// Reconcile steering messages left when a turn ends. A normal finish only
    /// leaves a tiny race that is safer to run as follow-ups; a failed or
    /// interrupted turn returns them to the editor, like Pi.
    pub fn settle_pending_steering(&mut self, restore_to_editor: bool) {
        if self.pending_steering.is_empty() {
            return;
        }
        let pending = std::mem::take(&mut self.pending_steering);
        if restore_to_editor {
            let restored = pending.join("\n");
            if self.input.trim().is_empty() {
                self.input = restored;
            } else {
                self.input.push('\n');
                self.input.push_str(&restored);
            }
            self.cursor = self.input.chars().count();
            self.break_composer_edit();
            self.reset_history_nav();
            self.status = if pending.len() == 1 {
                "steering message returned to editor".into()
            } else {
                format!("{} steering messages returned to editor", pending.len())
            };
        } else {
            self.prompt_queue.extend(pending);
        }
    }

    /// Pop the next queued prompt and mark it as the active turn. Returns
    /// `None` when no prompt is waiting.
    pub fn pop_queued_prompt(&mut self) -> Option<String> {
        if self.prompt_queue.is_empty() {
            return None;
        }
        let prompt = self.prompt_queue.remove(0);
        self.record_prompt_history(&prompt);
        self.push_user(prompt.clone());
        self.running = true;
        self.status = "working…".into();
        self.turn_usage = TokenUsage::default();
        self.turn_started = Some(Instant::now());
        self.turn_elapsed = None;
        self.turn_tool_calls = 0;
        Some(prompt)
    }

    /// Record a submitted prompt at the end of history, ignoring consecutive
    /// duplicates and keeping the list bounded.
    pub(super) fn record_prompt_history(&mut self, prompt: &str) {
        let prompt = prompt.trim();
        if prompt.is_empty() {
            return;
        }
        if self
            .prompt_history
            .last()
            .is_some_and(|last| last == prompt)
        {
            return;
        }
        self.prompt_history.push(prompt.to_string());
        const MAX_HISTORY: usize = 200;
        if self.prompt_history.len() > MAX_HISTORY {
            let overflow = self.prompt_history.len() - MAX_HISTORY;
            self.prompt_history.drain(..overflow);
        }
    }

    pub(super) fn composer_snapshot(&self) -> ComposerSnapshot {
        ComposerSnapshot {
            input: self.input.clone(),
            cursor: self.cursor,
            paste_chunks: self.paste_chunks.clone(),
        }
    }

    pub(super) fn restore_composer_snapshot(&mut self, snapshot: ComposerSnapshot) {
        self.input = snapshot.input;
        self.cursor = snapshot.cursor.min(self.input.chars().count());
        self.paste_chunks = snapshot.paste_chunks;
    }

    /// Save the current composer before a mutation. `kind` merges consecutive
    /// typing/deletion runs into a single undo entry; `None` always starts a
    /// new entry.
    pub(super) fn record_composer_edit(&mut self, kind: Option<ComposerEditKind>) {
        let merge =
            kind.is_some() && kind == self.last_composer_edit && !self.undo_stack.is_empty();
        if !merge {
            self.undo_stack.push(self.composer_snapshot());
            if self.undo_stack.len() > MAX_COMPOSER_UNDO {
                let overflow = self.undo_stack.len() - MAX_COMPOSER_UNDO;
                self.undo_stack.drain(..overflow);
            }
        }
        self.redo_stack.clear();
        self.last_composer_edit = kind;
    }

    pub(super) fn break_composer_edit(&mut self) {
        self.last_composer_edit = None;
    }

    pub(super) fn clear_composer_undo(&mut self) {
        self.undo_stack.clear();
        self.redo_stack.clear();
        self.last_composer_edit = None;
    }

    pub(super) fn undo_composer(&mut self) {
        let Some(previous) = self.undo_stack.pop() else {
            self.status = "nothing to undo".into();
            return;
        };
        let current = self.composer_snapshot();
        self.redo_stack.push(current);
        self.restore_composer_snapshot(previous);
        self.last_composer_edit = None;
        self.reset_history_nav();
        self.status = "undo".into();
    }

    pub(super) fn redo_composer(&mut self) {
        let Some(next) = self.redo_stack.pop() else {
            self.status = "nothing to redo".into();
            return;
        };
        let current = self.composer_snapshot();
        self.undo_stack.push(current);
        if self.undo_stack.len() > MAX_COMPOSER_UNDO {
            let overflow = self.undo_stack.len() - MAX_COMPOSER_UNDO;
            self.undo_stack.drain(..overflow);
        }
        self.restore_composer_snapshot(next);
        self.last_composer_edit = None;
        self.reset_history_nav();
        self.status = "redo".into();
    }

    /// Drop placeholder chunks whose tokens are no longer present in the
    /// composer after an edit touched part of the token text.
    pub(super) fn prune_paste_chunks(&mut self) {
        let input = &self.input;
        self.paste_chunks
            .retain(|chunk| input.contains(&chunk.token));
    }

    /// Move the cursor one word left (Ctrl/Alt+Left).
    pub(super) fn move_cursor_word_left(&mut self) {
        let chars: Vec<char> = self.input.chars().collect();
        self.cursor = word_left_index(&chars, self.cursor);
        self.break_composer_edit();
    }

    /// Move the cursor one word right (Ctrl/Alt+Right).
    pub(super) fn move_cursor_word_right(&mut self) {
        let chars: Vec<char> = self.input.chars().collect();
        self.cursor = word_right_index(&chars, self.cursor);
        self.break_composer_edit();
    }

    /// Delete from the cursor back to the start of the previous word.
    pub(super) fn delete_word_before_cursor(&mut self) {
        let chars: Vec<char> = self.input.chars().collect();
        let start = word_left_index(&chars, self.cursor);
        if start >= self.cursor {
            return;
        }
        self.record_composer_edit(None);
        let bytes: Vec<usize> = self.input.char_indices().map(|(index, _)| index).collect();
        let start_byte = bytes.get(start).copied().unwrap_or(self.input.len());
        let end_byte = bytes.get(self.cursor).copied().unwrap_or(self.input.len());
        self.input.replace_range(start_byte..end_byte, "");
        self.cursor = start;
        self.prune_paste_chunks();
        self.reset_history_nav();
    }

    /// Delete from the cursor forward to the end of the next word.
    pub(super) fn delete_word_after_cursor(&mut self) {
        let chars: Vec<char> = self.input.chars().collect();
        let end = word_right_index(&chars, self.cursor);
        if end <= self.cursor {
            return;
        }
        self.record_composer_edit(None);
        let bytes: Vec<usize> = self.input.char_indices().map(|(index, _)| index).collect();
        let start_byte = bytes.get(self.cursor).copied().unwrap_or(self.input.len());
        let end_byte = bytes.get(end).copied().unwrap_or(self.input.len());
        self.input.replace_range(start_byte..end_byte, "");
        self.prune_paste_chunks();
        self.reset_history_nav();
    }

    /// Delete the character after the cursor, treating a paste placeholder as
    /// one atomic unit when it starts at the cursor.
    pub(super) fn delete_after_cursor(&mut self) {
        let byte = self.byte_index();
        let after = &self.input[byte..];
        if let Some(chunk) = self
            .paste_chunks
            .iter()
            .find(|chunk| after.starts_with(&chunk.token))
        {
            let token = chunk.token.clone();
            self.record_composer_edit(None);
            self.input.replace_range(byte..byte + token.len(), "");
            self.paste_chunks.retain(|chunk| chunk.token != token);
            self.reset_history_nav();
            return;
        }
        if byte >= self.input.len() {
            return;
        }
        self.record_composer_edit(Some(ComposerEditKind::Deleting));
        let n = self.input[byte..].chars().next().unwrap().len_utf8();
        self.input.replace_range(byte..byte + n, "");
        self.prune_paste_chunks();
        self.reset_history_nav();
    }

    /// Replace placeholder tokens in composer text with their full pasted
    /// contents, preserving order and any surrounding typed text.
    pub(super) fn expand_pastes(&self, input: &str) -> String {
        let mut expanded = input.to_string();
        for chunk in &self.paste_chunks {
            expanded = expanded.replace(&chunk.token, &chunk.text);
        }
        expanded
    }

    /// Remove one placeholder token immediately before the composer cursor.
    /// Returns `true` when a token was deleted so callers skip normal
    /// character deletion.
    pub(super) fn remove_paste_token_before_cursor(&mut self) -> bool {
        let index = self.byte_index();
        let before = &self.input[..index];
        let Some(chunk) = self
            .paste_chunks
            .iter()
            .find(|chunk| before.ends_with(&chunk.token))
        else {
            return false;
        };
        let token = chunk.token.clone();
        let token_chars = token.chars().count();
        self.input.truncate(index - token.len());
        self.cursor = self.cursor.saturating_sub(token_chars);
        self.paste_chunks.retain(|chunk| chunk.token != token);
        true
    }

    /// Insert arbitrary pasted text at the composer cursor. Small pastes stay
    /// inline; large pastes become placeholder tokens that expand on submit.
    pub(super) fn insert_composer_paste(&mut self, text: &str) {
        self.record_composer_edit(None);
        let lines = text.split('\n').count();
        let chars = text.chars().count();
        let large = chars >= LARGE_PASTE_CHARS || lines >= LARGE_PASTE_LINES;
        let inserted = if large {
            let index = self
                .paste_chunks
                .iter()
                .filter_map(|chunk| {
                    chunk
                        .token
                        .strip_prefix("[Pasted text #")?
                        .split_once(' ')
                        .and_then(|(number, _)| number.parse::<usize>().ok())
                })
                .max()
                .unwrap_or(0)
                + 1;
            let token = paste_token(index, text);
            self.paste_chunks.push(PastedChunk {
                token: token.clone(),
                text: text.to_string(),
            });
            self.status = format!(
                "pasted {lines} line(s), {} chars as {} · expands on send",
                format_tokens(chars as u64),
                token
            );
            token
        } else {
            text.to_string()
        };
        self.reset_history_nav();
        let index = self.byte_index();
        self.input.insert_str(index, &inserted);
        self.cursor += inserted.chars().count();
        self.palette_selected = 0;
        self.palette_dismissed = false;
    }

    /// Handle a terminal paste event in whichever text field is active.
    /// Composer pastes preserve multiline text; modal single-line inputs get
    /// newlines flattened and other modals ignore paste entirely.
    pub fn paste_text(&mut self, raw: &str) {
        let normalized = normalize_pasted_text(raw);
        if normalized.is_empty() {
            return;
        }
        if normalized.chars().count() > MAX_PASTE_CHARS {
            self.status = format!(
                "paste ignored: {} chars exceeds the {} char limit",
                normalized.chars().count(),
                MAX_PASTE_CHARS
            );
            return;
        }

        if self.pending.is_some() {
            return;
        }
        if self.question.is_some() {
            let flattened = single_line_paste(&normalized);
            if let Some(question) = self.question.as_mut()
                && question.editing
            {
                for character in flattened.chars() {
                    if question.input.chars().count() >= 500 {
                        break;
                    }
                    let index = question
                        .input
                        .char_indices()
                        .nth(question.cursor)
                        .map(|(index, _)| index)
                        .unwrap_or(question.input.len());
                    question.input.insert(index, character);
                    question.cursor += 1;
                }
                question.notice = None;
            }
            return;
        }
        if self.search_open {
            self.search_query.push_str(&single_line_paste(&normalized));
            self.update_search_live();
            return;
        }
        if self.git_modal.is_some() || self.diff_entry.is_some() {
            return;
        }
        if self.rename.is_some() {
            let flattened = single_line_paste(&normalized);
            if let Some(rename) = self.rename.as_mut() {
                let index = rename
                    .input
                    .char_indices()
                    .nth(rename.cursor)
                    .map(|(index, _)| index)
                    .unwrap_or(rename.input.len());
                rename.input.insert_str(index, &flattened);
                rename.cursor += flattened.chars().count();
            }
            return;
        }
        if self.mcp_open
            || self.help_open
            || self.status_open
            || self.trace_open
            || self.tasks_open
            || self.permissions_modal.is_some()
        {
            return;
        }
        if self.session_picker_open {
            if self.session_picker_filtering && self.session_delete_confirm.is_none() {
                self.session_filter
                    .push_str(&single_line_paste(&normalized));
                self.session_picker_selected = 0;
            }
            return;
        }
        if self.model_picker_open || self.fork_picker_open {
            return;
        }
        if self.settings.open {
            if self.settings.editing.is_none() {
                return;
            }
            let kind = self.settings.field().kind();
            let Some(editing) = self.settings.editing.as_mut() else {
                return;
            };
            let flattened = single_line_paste(&normalized);
            match kind {
                SettingKind::Number => {
                    editing.extend(flattened.chars().filter(char::is_ascii_digit));
                }
                SettingKind::Text => {
                    editing.extend(flattened.chars().filter(|c| !c.is_control()));
                }
                SettingKind::Bool | SettingKind::Choice => {}
            }
            return;
        }
        if let Some(prompt) = self.auth_prompt.as_mut() {
            if !matches!(prompt.prompt, AuthPrompt::Select { .. }) {
                let flattened = single_line_paste(&normalized);
                prompt
                    .input
                    .extend(flattened.chars().filter(|c| !c.is_control()));
            }
            return;
        }

        self.insert_composer_paste(&normalized);
    }

    /// Drop history browsing state after the composer is edited or submitted.
    pub(super) fn reset_history_nav(&mut self) {
        self.history_index = None;
        self.history_draft.clear();
    }
}
