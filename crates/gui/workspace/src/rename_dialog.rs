//! Session rename and fork dialog models.
//!
//! Fork/rename picker data lives here so the dialog logic can be tested
//! without a GPUI window.

use hilo_core::session::{EntryKind, Session};

/// One selectable message in the fork picker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForkEntry {
    /// Zero-based index into the persisted session entries.
    pub entry_index: usize,
    pub role: &'static str,
    pub preview: String,
}

impl ForkEntry {
    pub fn from_session(session: &Session) -> Vec<Self> {
        session
            .entries
            .iter()
            .enumerate()
            .map(|(entry_index, entry)| {
                let (role, text) = match &entry.kind {
                    EntryKind::User { content } => ("user", content.clone()),
                    EntryKind::Assistant {
                        content,
                        tool_calls,
                    } => {
                        let text = if content.trim().is_empty() && !tool_calls.is_empty() {
                            format!(
                                "tool call: {}",
                                tool_calls
                                    .iter()
                                    .map(|call| call.name.as_str())
                                    .collect::<Vec<_>>()
                                    .join(", ")
                            )
                        } else {
                            content.clone()
                        };
                        ("assistant", text)
                    }
                    EntryKind::ToolResult {
                        tool_name, content, ..
                    } => ("tool", format!("{tool_name}: {content}")),
                    EntryKind::Reasoning { content } => ("reasoning", content.clone()),
                    EntryKind::Note { content } => ("note", content.clone()),
                };
                Self {
                    entry_index,
                    role,
                    preview: collapse_preview(&text, 96),
                }
            })
            .collect()
    }
}

fn collapse_preview(text: &str, max_chars: usize) -> String {
    let normalized = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if normalized.chars().count() > max_chars {
        let short: String = normalized
            .chars()
            .take(max_chars.saturating_sub(1))
            .collect();
        format!("{short}…")
    } else {
        normalized
    }
}
