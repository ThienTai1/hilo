//! Transcript model: the ordered entries the chat view renders.
//!
//! Pure data so it can be reasoned about and tested without GPUI. The view
//! maps entries to elements; streaming events mutate the tail entry.

use std::collections::HashMap;

use hilo_core::session::{EntryKind, Session};

/// One rendered row in the transcript.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Entry {
    /// A prompt the user sent.
    User { text: String },
    /// The assistant's answer, possibly still streaming.
    Assistant {
        text: String,
        /// True while the response is streaming and not yet accepted.
        streaming: bool,
    },
    /// Model reasoning/thinking, shown dimmed.
    Reasoning { text: String, streaming: bool },
    /// A tool call card: name, compact arguments, and final status.
    Tool {
        id: String,
        name: String,
        args: String,
        depth: usize,
        status: ToolStatus,
        /// Preview of the result or error text.
        detail: Option<String>,
    },
    /// A one-line system notice (errors, compaction, usage).
    Notice { text: String },
}

/// Lifecycle of a tool card.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolStatus {
    Pending,
    Running,
    Done,
    Error,
    Cancelled,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Transcript {
    entries: Vec<Entry>,
}

impl Transcript {
    /// Build a transcript from a persisted session, skipping empty assistant
    /// rows and duplicate reasoning emitted by providers such as oMLX.
    pub fn from_session(session: &Session) -> Self {
        let mut transcript = Self::default();
        let mut calls: HashMap<String, (String, String)> = HashMap::new();

        for (index, entry) in session.entries.iter().enumerate() {
            match &entry.kind {
                EntryKind::User { content } => {
                    transcript.push(Entry::User {
                        text: content.clone(),
                    });
                }
                EntryKind::Assistant {
                    content,
                    tool_calls,
                } => {
                    for call in tool_calls {
                        calls.insert(
                            call.id.clone(),
                            (call.name.clone(), compact_json(&call.arguments)),
                        );
                    }
                    if !content.trim().is_empty() {
                        transcript.push(Entry::Assistant {
                            text: content.clone(),
                            streaming: false,
                        });
                    }
                }
                EntryKind::Reasoning { content } => {
                    if content.trim().is_empty() {
                        continue;
                    }
                    let duplicate = transcript
                        .entries
                        .iter()
                        .rev()
                        .find_map(|entry| match entry {
                            Entry::Assistant { text, .. } => Some(text.trim().to_string()),
                            _ => None,
                        })
                        .is_some_and(|answer| !answer.is_empty() && answer == content.trim());
                    // Also check the next persisted entry, because the normal
                    // layout is reasoning followed by its assistant answer.
                    let next_is_duplicate =
                        session
                            .entries
                            .get(index + 1)
                            .is_some_and(|next| match &next.kind {
                                EntryKind::Assistant {
                                    content: answer, ..
                                } => !answer.trim().is_empty() && answer.trim() == content.trim(),
                                _ => false,
                            });
                    if !duplicate && !next_is_duplicate {
                        transcript.push(Entry::Reasoning {
                            text: content.clone(),
                            streaming: false,
                        });
                    }
                }
                EntryKind::ToolResult {
                    tool_call_id,
                    tool_name,
                    content,
                    is_error,
                } => {
                    let cancelled = *is_error
                        && (content.trim() == "cancelled"
                            || content
                                .trim_start()
                                .starts_with("tool call cancelled by user"));
                    let status = if cancelled {
                        ToolStatus::Cancelled
                    } else if *is_error {
                        ToolStatus::Error
                    } else {
                        ToolStatus::Done
                    };
                    let (name, args) = calls
                        .get(tool_call_id)
                        .cloned()
                        .unwrap_or_else(|| (tool_name.clone(), String::new()));
                    transcript.push(Entry::Tool {
                        id: tool_call_id.clone(),
                        name,
                        args,
                        depth: 0,
                        status,
                        detail: Some(content.clone()),
                    });
                }
                EntryKind::Note { content } => transcript.push_notice(content.clone()),
            }
        }
        transcript
    }

    /// Remove reasoning that duplicated the visible answer while keeping the
    /// answer intact.
    pub fn discard_duplicate_reasoning(&mut self) {
        let Some(answer_index) = self
            .entries
            .iter()
            .rposition(|entry| matches!(entry, Entry::Assistant { .. }))
        else {
            return;
        };
        let answer = match &self.entries[answer_index] {
            Entry::Assistant { text, .. } => text.trim().to_string(),
            _ => return,
        };
        if answer.is_empty() || answer_index == 0 {
            return;
        }
        let duplicate = matches!(
            &self.entries[answer_index - 1],
            Entry::Reasoning { text, .. } if text.trim() == answer
        );
        if duplicate {
            self.entries.remove(answer_index - 1);
        }
    }
}

impl Transcript {
    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn push(&mut self, entry: Entry) {
        self.entries.push(entry);
    }

    pub fn push_notice(&mut self, text: impl Into<String>) {
        self.push(Entry::Notice { text: text.into() });
    }

    /// Append streamed assistant text to the trailing assistant entry,
    /// creating one when needed. Returns false when nothing was appended.
    pub fn append_assistant_text(&mut self, text: &str) -> bool {
        if let Some(Entry::Assistant {
            text: existing,
            streaming: true,
        }) = self.entries.last_mut()
        {
            existing.push_str(text);
            return true;
        }
        self.push(Entry::Assistant {
            text: text.to_string(),
            streaming: true,
        });
        true
    }

    /// Append streamed reasoning the same way as assistant text.
    pub fn append_reasoning_text(&mut self, text: &str) -> bool {
        if let Some(Entry::Reasoning {
            text: existing,
            streaming: true,
        }) = self.entries.last_mut()
        {
            existing.push_str(text);
            return true;
        }
        self.push(Entry::Reasoning {
            text: text.to_string(),
            streaming: true,
        });
        true
    }

    /// Mark every streaming entry as finalized.
    pub fn finalize_streaming(&mut self) {
        for entry in &mut self.entries {
            match entry {
                Entry::Assistant { streaming, .. } | Entry::Reasoning { streaming, .. } => {
                    *streaming = false;
                }
                _ => {}
            }
        }
    }

    /// Remove trailing streaming entries (a discarded provider attempt).
    pub fn discard_streaming(&mut self) {
        while matches!(
            self.entries.last(),
            Some(
                Entry::Assistant {
                    streaming: true,
                    ..
                } | Entry::Reasoning {
                    streaming: true,
                    ..
                }
            )
        ) {
            self.entries.pop();
        }
    }

    /// Insert or update a tool card keyed by call id. Cards are appended at
    /// the end so streaming text interleaves in arrival order.
    pub fn upsert_tool(
        &mut self,
        id: &str,
        name: &str,
        args: &str,
        depth: usize,
        status: ToolStatus,
    ) {
        if let Some(position) = self
            .entries
            .iter()
            .position(|entry| matches!(entry, Entry::Tool { id: existing, .. } if existing == id))
        {
            if let Entry::Tool {
                status: existing_status,
                ..
            } = &mut self.entries[position]
            {
                *existing_status = status;
            }
            return;
        }
        self.push(Entry::Tool {
            id: id.to_string(),
            name: name.to_string(),
            args: args.to_string(),
            depth,
            status,
            detail: None,
        });
    }

    /// Attach a result preview to a tool card and set its final status.
    pub fn finish_tool(&mut self, id: &str, status: ToolStatus, detail: Option<String>) {
        if let Some(Entry::Tool {
            status: existing,
            detail: existing_detail,
            ..
        }) = self
            .entries
            .iter_mut()
            .find(|entry| matches!(entry, Entry::Tool { id: existing_id, .. } if existing_id == id))
        {
            *existing = status;
            if detail.is_some() {
                *existing_detail = detail;
            }
        }
    }
}

fn compact_json(value: &serde_json::Value) -> String {
    let rendered = value.to_string();
    if rendered.chars().count() > 160 {
        let short: String = rendered.chars().take(160).collect();
        format!("{short}…")
    } else {
        rendered
    }
}

/// Two-line preview used by collapsed tool cards and find results.
pub fn preview_text(text: &str) -> String {
    let mut lines = text.lines().take(2);
    let first = lines.next().unwrap_or_default();
    let mut preview = truncate(first, 160);
    if let Some(second) = lines.next()
        && !second.trim().is_empty()
    {
        preview.push('\n');
        preview.push_str(&truncate(second, 160));
    }
    preview
}

fn truncate(text: &str, max: usize) -> String {
    if text.chars().count() > max {
        let short: String = text.chars().take(max).collect();
        format!("{short}…")
    } else {
        text.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn assistant_text_streams_into_one_entry() {
        let mut transcript = Transcript::default();
        assert!(transcript.append_assistant_text("Hello"));
        assert!(transcript.append_assistant_text(", world"));
        assert_eq!(transcript.len(), 1);
        assert_eq!(
            transcript.entries()[0],
            Entry::Assistant {
                text: "Hello, world".into(),
                streaming: true
            }
        );
    }

    #[test]
    fn reasoning_starts_a_new_entry_after_text() {
        let mut transcript = Transcript::default();
        transcript.append_assistant_text("answer");
        transcript.append_reasoning_text("thinking");
        assert_eq!(transcript.len(), 2);
        assert!(matches!(transcript.entries()[1], Entry::Reasoning { .. }));
    }

    #[test]
    fn discard_removes_only_streaming_tail() {
        let mut transcript = Transcript::default();
        transcript.push(Entry::User { text: "hi".into() });
        transcript.finalize_streaming();
        transcript.append_assistant_text("partial");
        transcript.discard_streaming();
        assert_eq!(transcript.len(), 1);
        assert!(matches!(transcript.entries()[0], Entry::User { .. }));
    }

    #[test]
    fn tool_cards_are_updated_in_place() {
        let mut transcript = Transcript::default();
        transcript.upsert_tool("t1", "bash", "ls", 0, ToolStatus::Running);
        transcript.finish_tool("t1", ToolStatus::Done, Some("ok".into()));
        assert_eq!(transcript.len(), 1);
        match &transcript.entries()[0] {
            Entry::Tool { status, detail, .. } => {
                assert_eq!(*status, ToolStatus::Done);
                assert_eq!(detail.as_deref(), Some("ok"));
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    fn session_with(entries: Vec<EntryKind>) -> Session {
        let dir = tempfile::tempdir().unwrap();
        let store = hilo_core::session::SessionStore::new(dir.path());
        let mut session = store
            .create(dir.path().to_path_buf(), "endpoint", "model")
            .unwrap();
        for kind in entries {
            session
                .entries
                .push(hilo_core::session::SessionEntry::new(None, kind));
        }
        std::mem::forget(dir);
        session
    }

    #[test]
    fn from_session_restores_messages_tools_and_notices() {
        let call = hilo_core::provider::ToolCall {
            id: "call-1".into(),
            name: "bash".into(),
            arguments: serde_json::json!({"command": "ls"}),
        };
        let session = session_with(vec![
            EntryKind::User {
                content: "list files".into(),
            },
            EntryKind::Assistant {
                content: "checking".into(),
                tool_calls: vec![call],
            },
            EntryKind::ToolResult {
                tool_call_id: "call-1".into(),
                tool_name: "bash".into(),
                content: "a\nb\nc".into(),
                is_error: false,
            },
            EntryKind::Assistant {
                content: "done".into(),
                tool_calls: Vec::new(),
            },
            EntryKind::Note {
                content: "note".into(),
            },
        ]);
        let transcript = Transcript::from_session(&session);
        assert_eq!(transcript.entries().len(), 5);
        assert!(matches!(
            &transcript.entries()[0],
            Entry::User { text } if text == "list files"
        ));
        assert!(matches!(
            &transcript.entries()[1],
            Entry::Assistant { text, streaming: false } if text == "checking"
        ));
        assert!(matches!(
            &transcript.entries()[2],
            Entry::Tool { name, args, status: ToolStatus::Done, detail: Some(detail), .. }
                if name == "bash" && args.contains("ls") && detail == "a\nb\nc"
        ));
        assert!(matches!(
            &transcript.entries()[4],
            Entry::Notice { text } if text == "note"
        ));
    }

    #[test]
    fn from_session_skips_empty_answers_and_duplicate_reasoning() {
        let session = session_with(vec![
            EntryKind::Reasoning {
                content: "same answer".into(),
            },
            EntryKind::Assistant {
                content: "same answer".into(),
                tool_calls: Vec::new(),
            },
            EntryKind::Reasoning {
                content: "distinct reasoning".into(),
            },
            EntryKind::Assistant {
                content: "answer".into(),
                tool_calls: Vec::new(),
            },
            EntryKind::Reasoning {
                content: "   ".into(),
            },
            EntryKind::Assistant {
                content: "  ".into(),
                tool_calls: Vec::new(),
            },
        ]);
        let transcript = Transcript::from_session(&session);
        assert_eq!(
            transcript.entries(),
            &[
                Entry::Assistant {
                    text: "same answer".into(),
                    streaming: false
                },
                Entry::Reasoning {
                    text: "distinct reasoning".into(),
                    streaming: false
                },
                Entry::Assistant {
                    text: "answer".into(),
                    streaming: false
                },
            ]
        );
    }

    #[test]
    fn from_session_marks_cancelled_tool_results() {
        let session = session_with(vec![EntryKind::ToolResult {
            tool_call_id: "missing".into(),
            tool_name: "bash".into(),
            content: "tool call cancelled by user".into(),
            is_error: true,
        }]);
        let transcript = Transcript::from_session(&session);
        assert!(matches!(
            &transcript.entries()[0],
            Entry::Tool {
                status: ToolStatus::Cancelled,
                ..
            }
        ));
    }

    #[test]
    fn discard_duplicate_reasoning_keeps_the_answer() {
        let mut transcript = Transcript::default();
        transcript.append_reasoning_text("same answer");
        transcript.append_assistant_text("same answer");
        transcript.discard_duplicate_reasoning();
        assert_eq!(
            transcript.entries(),
            &[Entry::Assistant {
                text: "same answer".into(),
                streaming: true
            }]
        );
    }

    #[test]
    fn finalize_marks_streaming_entries_done() {
        let mut transcript = Transcript::default();
        transcript.append_assistant_text("done");
        transcript.finalize_streaming();
        assert_eq!(
            transcript.entries()[0],
            Entry::Assistant {
                text: "done".into(),
                streaming: false
            }
        );
    }
}
