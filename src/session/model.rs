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
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl SessionMeta {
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
    /// Reserved for future compaction summaries.
    Note {
        content: String,
    },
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
