use std::{path::PathBuf, time::Duration};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::provider::{TokenUsage, ToolCall};

/// Cumulative usage metrics for completed turns in one session. Purely
/// informational: never sent to the model, but persisted so `/status`
/// reports the same totals after a restart.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionMetrics {
    #[serde(default)]
    pub turns: usize,
    #[serde(default)]
    pub tool_calls: usize,
    #[serde(default)]
    pub input_tokens: u64,
    #[serde(default)]
    pub output_tokens: u64,
    #[serde(default)]
    pub elapsed_ms: u64,
}

impl SessionMetrics {
    pub fn is_empty(&self) -> bool {
        self.turns == 0
            && self.tool_calls == 0
            && self.input_tokens == 0
            && self.output_tokens == 0
            && self.elapsed_ms == 0
    }

    pub fn total_tokens(&self) -> u64 {
        self.input_tokens.saturating_add(self.output_tokens)
    }

    /// Fold one completed turn into the running session totals.
    pub fn record(&mut self, tool_calls: usize, usage: &TokenUsage, elapsed: Duration) {
        self.turns = self.turns.saturating_add(1);
        self.tool_calls = self.tool_calls.saturating_add(tool_calls);
        self.input_tokens = self
            .input_tokens
            .saturating_add(usage.input_tokens.unwrap_or(0));
        self.output_tokens = self
            .output_tokens
            .saturating_add(usage.output_tokens.unwrap_or(0));
        self.elapsed_ms = self
            .elapsed_ms
            .saturating_add(u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX));
    }
}

/// Session-level metadata, stored next to the append-only entry log.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionMeta {
    pub id: String,
    pub project_dir: PathBuf,
    pub endpoint: String,
    pub model: String,
    #[serde(default)]
    pub title: Option<String>,
    /// Session this one was forked from, when created via `fork`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_session_id: Option<String>,
    /// Input plus output tokens reported by the latest model request. Used
    /// by automatic compaction to detect a near-full context window; cleared
    /// whenever a compaction summary is appended.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_context_tokens: Option<u64>,
    /// Submitted composer prompts for Up/Down recall, oldest first. Kept in
    /// metadata so history survives `/clear`, compaction, and skill expansion.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub prompt_history: Vec<String>,
    /// Totals across completed turns, persisted for `/status`.
    #[serde(default, skip_serializing_if = "SessionMetrics::is_empty")]
    pub metrics: SessionMetrics,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl SessionMeta {
    /// Human-friendly label for pickers and listings. Falls back to a short
    /// session id when the session has no title yet.
    pub fn display_name(&self) -> String {
        match self
            .title
            .as_deref()
            .map(str::trim)
            .filter(|title| !title.is_empty())
        {
            Some(title) => title.to_string(),
            None => self.id.chars().take(8).collect(),
        }
    }

    /// Normalize and store an optional display title. Passing `None`, an
    /// empty string, or whitespace-only text clears the title.
    pub fn set_title(&mut self, title: Option<&str>) {
        self.title = title
            .map(|title| title.split_whitespace().collect::<Vec<_>>().join(" "))
            .filter(|title| !title.is_empty());
    }

    pub fn new(
        project_dir: PathBuf,
        endpoint: impl Into<String>,
        model: impl Into<String>,
    ) -> Self {
        let now = Utc::now();
        Self {
            id: uuid::Uuid::new_v4().simple().to_string(),
            project_dir,
            endpoint: endpoint.into(),
            model: model.into(),
            title: None,
            parent_session_id: None,
            last_context_tokens: None,
            prompt_history: Vec::new(),
            metrics: SessionMetrics::default(),
            created_at: now,
            updated_at: now,
        }
    }
}

/// One persisted event in a session. `parent_id` is reserved for future
/// branching; a `None` value means "child of the previous entry".
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionEntry {
    pub id: String,
    pub parent_id: Option<String>,
    pub timestamp: DateTime<Utc>,
    #[serde(flatten)]
    pub kind: EntryKind,
}

impl SessionEntry {
    pub fn new(parent_id: Option<String>, kind: EntryKind) -> Self {
        Self {
            id: uuid::Uuid::new_v4().simple().to_string(),
            parent_id,
            timestamp: Utc::now(),
            kind,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum EntryKind {
    User {
        content: String,
    },
    Assistant {
        content: String,
        #[serde(default)]
        tool_calls: Vec<ToolCall>,
    },
    ToolResult {
        tool_call_id: String,
        tool_name: String,
        content: String,
        #[serde(default)]
        is_error: bool,
    },
    /// Display-only model reasoning. Never replayed into the model context.
    Reasoning {
        content: String,
    },
    /// Append-only compaction summary. The context builder replays the latest
    /// note plus entries after it, replacing older history in model requests.
    Note {
        content: String,
    },
}

/// Portable JSON envelope written by session export. Import also accepts a
/// bare [`Session`] object for hand-authored files.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionArchive {
    pub version: u32,
    pub exported_at: DateTime<Utc>,
    pub session: Session,
}

pub const SESSION_ARCHIVE_VERSION: u32 = 1;

/// One saved session matched by a full-text search across entry logs.
#[derive(Debug, Clone)]
pub struct SessionSearchHit {
    pub meta: SessionMeta,
    /// Whitespace-normalized excerpt around the first match.
    pub snippet: String,
    /// Total case-insensitive occurrences found in the session.
    pub matches: usize,
}

/// A session is metadata plus an ordered list of entries.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Session {
    pub meta: SessionMeta,
    pub entries: Vec<SessionEntry>,
}

impl Session {
    pub fn new(meta: SessionMeta) -> Self {
        Self {
            meta,
            entries: Vec::new(),
        }
    }

    pub fn last_entry_id(&self) -> Option<String> {
        self.entries.last().map(|entry| entry.id.clone())
    }

    pub fn entry(&self, id: &str) -> Option<&SessionEntry> {
        self.entries.iter().find(|entry| entry.id == id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_metrics_record_and_accumulate_usage() {
        let mut metrics = SessionMetrics::default();
        assert!(metrics.is_empty());
        metrics.record(
            2,
            &TokenUsage {
                input_tokens: Some(1_200),
                output_tokens: Some(80),
            },
            Duration::from_millis(2_400),
        );
        metrics.record(
            1,
            &TokenUsage {
                input_tokens: None,
                output_tokens: Some(20),
            },
            Duration::from_millis(600),
        );
        assert!(!metrics.is_empty());
        assert_eq!(metrics.turns, 2);
        assert_eq!(metrics.tool_calls, 3);
        assert_eq!(metrics.input_tokens, 1_200);
        assert_eq!(metrics.output_tokens, 100);
        assert_eq!(metrics.elapsed_ms, 3_000);
        assert_eq!(metrics.total_tokens(), 1_300);
    }
}
