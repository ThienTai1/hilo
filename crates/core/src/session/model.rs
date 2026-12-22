use std::path::PathBuf;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::provider::ToolCall;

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
