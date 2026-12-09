use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use tokio::sync::oneshot;

use crate::agent::TurnOutcome;
use crate::session::{EntryKind, Session};

use super::channel::ApprovalInfo;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Speaker {
    User,
    Assistant,
    Reasoning,
    Tool,
    System,
    Error,
}

#[derive(Debug, Clone)]
pub struct TranscriptEntry {
    pub speaker: Speaker,
    pub text: String,
    pub tool_running: bool,
    pub tool_error: bool,
}

impl TranscriptEntry {
    fn new(speaker: Speaker, text: impl Into<String>) -> Self {
        Self {
            speaker,
            text: text.into(),
            tool_running: false,
            tool_error: false,
        }
    }
}

pub struct PendingApproval {
    pub info: ApprovalInfo,
    pub respond: oneshot::Sender<bool>,
}

/// What the event loop should do after a key press.
pub enum Action {
    None,
    Quit,
    Submit(String),
    Approval(bool),
}

/// All mutable presentation state for the TUI.
pub struct TuiState {
    pub entries: Vec<TranscriptEntry>,
    pub streaming: String,
    pub reasoning: String,
    pub input: String,
    pub cursor: usize,
    pub running: bool,
    pub pending: Option<PendingApproval>,
    pub scroll_from_bottom: usize,
    pub tick: usize,
    pub status: String,
    pub project: String,
    pub endpoint: String,
    pub model: String,
    pub session_id: String,
}

impl TuiState {
    pub fn from_session(session: &Session) -> Self {
        let mut state = Self {
            entries: Vec::new(),
            streaming: String::new(),
            reasoning: String::new(),
            input: String::new(),
            cursor: 0,
            running: false,
            pending: None,
            scroll_from_bottom: 0,
            tick: 0,
            status: "ready".to_string(),
            project: session.meta.project_dir.display().to_string(),
            endpoint: session.meta.endpoint.clone(),
            model: session.meta.model.clone(),
            session_id: session.meta.id.clone(),
        };

        // Replay persisted history so resuming a session shows its transcript.
        for entry in &session.entries {
            match &entry.kind {
                EntryKind::User { content } => {
                    state
                        .entries
                        .push(TranscriptEntry::new(Speaker::User, content.clone()));
                }
                EntryKind::Assistant { content, .. } => {
                    if !content.trim().is_empty() {
                        state
                            .entries
                            .push(TranscriptEntry::new(Speaker::Assistant, content.clone()));
                    }
                }
                EntryKind::Reasoning { content } => {
                    if !content.trim().is_empty() {
                        state
                            .entries
                            .push(TranscriptEntry::new(Speaker::Reasoning, content.clone()));
                    }
                }
                EntryKind::ToolResult {
                    tool_name,
                    content,
                    is_error,
                    ..
                } => {
                    let first = content.lines().next().unwrap_or_default();
                    let mut entry =
                        TranscriptEntry::new(Speaker::Tool, format!("{tool_name}\n{first}"));
                    entry.tool_error = *is_error;
                    state.entries.push(entry);
                }
                EntryKind::Note { content } => {
                    state
                        .entries
                        .push(TranscriptEntry::new(Speaker::System, content.clone()));
                }
            }
        }

        state
    }

    pub fn push_user(&mut self, text: impl Into<String>) {
        self.entries.push(TranscriptEntry::new(Speaker::User, text));
    }

    pub fn push_reasoning(&mut self, delta: &str) {
        self.reasoning.push_str(delta);
        self.scroll_from_bottom = 0;
    }

    pub fn flush_reasoning(&mut self) {
        let text = std::mem::take(&mut self.reasoning);
        if !text.trim().is_empty() {
            self.entries
                .push(TranscriptEntry::new(Speaker::Reasoning, text));
        }
    }

    pub fn push_stream(&mut self, delta: &str) {
        self.flush_reasoning();
        self.streaming.push_str(delta);
        self.scroll_from_bottom = 0;
    }

    pub fn flush_stream(&mut self) {
        self.flush_reasoning();
        let text = std::mem::take(&mut self.streaming);
        if !text.trim().is_empty() {
            self.entries
                .push(TranscriptEntry::new(Speaker::Assistant, text));
        }
    }

    pub fn start_tool(&mut self, name: &str, args: &str) {
        self.flush_stream();
        let mut entry = TranscriptEntry::new(Speaker::Tool, format!("{name}  {args}"));
        entry.tool_running = true;
        self.entries.push(entry);
    }

    pub fn finish_tool(&mut self, name: &str, is_error: bool, preview: &str) {
        if let Some(entry) = self
            .entries
            .iter_mut()
            .rev()
            .find(|entry| entry.speaker == Speaker::Tool && entry.tool_running)
        {
            entry.tool_running = false;
            entry.tool_error = is_error;
            if !preview.is_empty() {
                entry.text.push('\n');
                entry.text.push_str(preview);
            }
            return;
        }

        let mut entry = TranscriptEntry::new(Speaker::Tool, format!("{name}\n{preview}"));
        entry.tool_error = is_error;
        self.entries.push(entry);
    }

    pub fn finish(&mut self, result: crate::Result<TurnOutcome>) {
        self.flush_stream();
        self.running = false;
        self.pending = None;
        match result {
            Ok(outcome) => {
                self.status = format!(
                    "done · {} tool call(s) · tokens in {:?} / out {:?}",
                    outcome.tool_calls, outcome.usage.input_tokens, outcome.usage.output_tokens
                );
            }
            Err(error) => {
                self.entries
                    .push(TranscriptEntry::new(Speaker::Error, error.to_string()));
                self.status = "error".to_string();
            }
        }
        self.scroll_from_bottom = 0;
    }

    pub fn handle_key(&mut self, key: KeyEvent) -> Action {
        if self.pending.is_some() {
            return match key.code {
                KeyCode::Char('y') | KeyCode::Char('Y') | KeyCode::Enter => Action::Approval(true),
                KeyCode::Char('n') | KeyCode::Char('N') | KeyCode::Esc => Action::Approval(false),
                KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => Action::Quit,
                _ => Action::None,
            };
        }

        if key.modifiers.contains(KeyModifiers::CONTROL) {
            if matches!(key.code, KeyCode::Char('c')) {
                return Action::Quit;
            }
            return Action::None;
        }

        match key.code {
            KeyCode::Enter => {
                if self.running {
                    self.status = "agent is working; wait for this turn to finish".to_string();
                    return Action::None;
                }
                let prompt = self.input.trim().to_string();
                if prompt.is_empty() {
                    return Action::None;
                }
                self.input.clear();
                self.cursor = 0;
                self.scroll_from_bottom = 0;
                self.push_user(prompt.clone());
                self.running = true;
                self.status = "working…".to_string();
                Action::Submit(prompt)
            }
            KeyCode::Char(c) => {
                let byte = self.byte_index();
                self.input.insert(byte, c);
                self.cursor += 1;
                Action::None
            }
            KeyCode::Backspace => {
                self.backspace();
                Action::None
            }
            KeyCode::Left => {
                self.cursor = self.cursor.saturating_sub(1);
                Action::None
            }
            KeyCode::Right => {
                self.cursor = (self.cursor + 1).min(self.input.chars().count());
                Action::None
            }
            KeyCode::Home => {
                self.cursor = 0;
                Action::None
            }
            KeyCode::End => {
                self.cursor = self.input.chars().count();
                Action::None
            }
            KeyCode::PageUp => {
                self.scroll_from_bottom = self.scroll_from_bottom.saturating_add(8);
                Action::None
            }
            KeyCode::PageDown => {
                self.scroll_from_bottom = self.scroll_from_bottom.saturating_sub(8);
                Action::None
            }
            KeyCode::Esc => {
                self.input.clear();
                self.cursor = 0;
                Action::None
            }
            _ => Action::None,
        }
    }

    fn byte_index(&self) -> usize {
        self.input
            .char_indices()
            .nth(self.cursor)
            .map(|(index, _)| index)
            .unwrap_or(self.input.len())
    }

    fn backspace(&mut self) {
        if self.cursor == 0 {
            return;
        }
        let char_index = self.cursor - 1;
        let Some((start, character)) = self.input.char_indices().nth(char_index) else {
            return;
        };
        let end = start + character.len_utf8();
        self.input.replace_range(start..end, "");
        self.cursor = char_index;
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::session::SessionMeta;

    fn state() -> TuiState {
        let session = Session::new(SessionMeta::new(PathBuf::from("/repo"), "mock", "model"));
        TuiState::from_session(&session)
    }

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    #[test]
    fn edits_input_at_cursor() {
        let mut state = state();
        state.handle_key(key(KeyCode::Char('h')));
        state.handle_key(key(KeyCode::Char('i')));
        state.handle_key(key(KeyCode::Left));
        state.handle_key(key(KeyCode::Char('x')));
        assert_eq!(state.input, "hxi");

        state.handle_key(key(KeyCode::Backspace));
        assert_eq!(state.input, "hi");
        assert_eq!(state.cursor, 1);

        state.handle_key(key(KeyCode::End));
        state.handle_key(key(KeyCode::Char('!')));
        assert_eq!(state.input, "hi!");
    }

    #[test]
    fn enter_submits_and_marks_running() {
        let mut state = state();
        for character in "hello".chars() {
            state.handle_key(key(KeyCode::Char(character)));
        }
        match state.handle_key(key(KeyCode::Enter)) {
            Action::Submit(prompt) => assert_eq!(prompt, "hello"),
            _ => panic!("expected submit"),
        }
        assert!(state.running);
        assert!(state.input.is_empty());
        assert_eq!(state.entries.last().unwrap().speaker, Speaker::User);
    }

    #[test]
    fn streaming_text_flushes_before_tool_activity() {
        let mut state = state();
        state.push_stream("thinking...");
        state.start_tool("read", "{\"path\":\"a\"}");
        assert_eq!(state.entries[0].speaker, Speaker::Assistant);
        assert_eq!(state.entries[0].text, "thinking...");
        assert_eq!(state.entries[1].speaker, Speaker::Tool);
        assert!(state.entries[1].tool_running);

        state.finish_tool("read", false, "ok");
        assert!(!state.entries[1].tool_running);
        assert!(state.entries[1].text.contains("ok"));
    }

    #[test]
    fn reasoning_flushes_before_the_answer() {
        let mut state = state();
        state.push_reasoning("weigh the options");
        state.push_stream("final answer");

        assert_eq!(state.entries[0].speaker, Speaker::Reasoning);
        assert_eq!(state.entries[0].text, "weigh the options");
        assert_eq!(state.streaming, "final answer");

        state.flush_stream();
        assert_eq!(state.entries[1].speaker, Speaker::Assistant);
        assert_eq!(state.entries[1].text, "final answer");
    }

    #[test]
    fn page_keys_adjust_scroll() {
        let mut state = state();
        state.handle_key(key(KeyCode::PageUp));
        assert_eq!(state.scroll_from_bottom, 8);
        state.handle_key(key(KeyCode::PageDown));
        assert_eq!(state.scroll_from_bottom, 0);
    }
}
