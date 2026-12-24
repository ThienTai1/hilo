use std::{
    collections::HashMap,
    fs::{self, File, OpenOptions},
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
};

use chrono::Utc;

use crate::error::{HiloError, Result};

use super::model::{EntryKind, Session, SessionEntry, SessionMeta, SessionSearchHit};

/// Persists sessions as a `<id>.json` metadata file plus an append-only
/// `<id>.jsonl` entry log. Keeping them separate keeps the log append-only
/// while metadata (title, updated_at) stays cheap to update.
#[derive(Debug, Clone)]
pub struct SessionStore {
    root: PathBuf,
}

impl SessionStore {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn create(
        &self,
        project_dir: PathBuf,
        endpoint: impl Into<String>,
        model: impl Into<String>,
    ) -> Result<Session> {
        let meta = SessionMeta::new(project_dir, endpoint, model);
        let mut session = Session::new(meta);
        self.save_meta(&mut session.meta)?;
        let log = self.log_path(&session.meta.id);
        File::create(&log)?;
        Ok(session)
    }

    /// Append an entry to the log and refresh metadata.
    pub fn append(&self, session: &mut Session, kind: EntryKind) -> Result<SessionEntry> {
        let parent_id = session.last_entry_id();
        let entry = SessionEntry::new(parent_id, kind);
        self.write_entry(&session.meta.id, &entry)?;
        session.entries.push(entry.clone());
        self.save_meta(&mut session.meta)?;
        Ok(entry)
    }

    pub fn load(&self, id: &str) -> Result<Session> {
        let meta_path = self.meta_path(id);
        if !meta_path.exists() {
            return Err(HiloError::Session(format!("session '{id}' not found")));
        }
        let meta_raw = fs::read_to_string(&meta_path)?;
        let meta: SessionMeta = serde_json::from_str(&meta_raw)?;
        let entries = self.read_entries(id)?;
        Ok(Session { meta, entries })
    }

    pub fn list(&self) -> Result<Vec<SessionMeta>> {
        if !self.root.exists() {
            return Ok(Vec::new());
        }
        let mut metas = Vec::new();
        for entry in fs::read_dir(&self.root)? {
            let entry = entry?;
            let path = entry.path();
            if path.extension().and_then(|ext| ext.to_str()) != Some("json") {
                continue;
            }
            let raw = fs::read_to_string(&path)?;
            match serde_json::from_str::<SessionMeta>(&raw) {
                Ok(meta) => metas.push(meta),
                Err(error) => {
                    tracing::warn!(path = %path.display(), %error, "skipping unreadable session metadata");
                }
            }
        }
        metas.sort_by_key(|meta| std::cmp::Reverse(meta.updated_at));
        Ok(metas)
    }

    pub fn for_project(&self, project_dir: &Path) -> Result<Vec<SessionMeta>> {
        Ok(self
            .list()?
            .into_iter()
            .filter(|meta| meta.project_dir == project_dir)
            .collect())
    }

    /// Case-insensitive full-text search across the entry logs of this
    /// project's saved sessions. Returns matches newest-first with an excerpt
    /// around the first hit. Empty queries return no results.
    pub fn search_for_project(
        &self,
        project_dir: &Path,
        query: &str,
    ) -> Result<Vec<SessionSearchHit>> {
        let needle = query.trim().to_lowercase();
        if needle.is_empty() {
            return Ok(Vec::new());
        }
        let needle_chars: Vec<char> = needle.chars().collect();
        let mut hits = Vec::new();
        for meta in self.for_project(project_dir)? {
            let session = match self.load(&meta.id) {
                Ok(session) => session,
                Err(error) => {
                    tracing::warn!(id = %meta.id, %error, "skipping unreadable session during search");
                    continue;
                }
            };
            let mut matches = 0usize;
            let mut snippet = None;
            for entry in &session.entries {
                let text = entry_search_text(entry);
                if text.is_empty() {
                    continue;
                }
                if let Some((count, start)) = count_query(&text, &needle_chars)
                    && count > 0
                {
                    matches += count;
                    if snippet.is_none() {
                        snippet = Some(excerpt_around(&text, start, needle_chars.len()));
                    }
                }
            }
            if matches > 0 {
                hits.push(SessionSearchHit {
                    meta,
                    snippet: snippet.unwrap_or_default(),
                    matches,
                });
            }
        }
        Ok(hits)
    }

    pub fn latest_for_project(&self, project_dir: &Path) -> Result<Option<Session>> {
        let latest = self
            .for_project(project_dir)?
            .into_iter()
            .max_by_key(|meta| meta.updated_at);
        match latest {
            Some(meta) => self.load(&meta.id).map(Some),
            None => Ok(None),
        }
    }

    /// Persist session metadata, refreshing `updated_at`. Entry history stays
    /// append-only; metadata is the only mutable part of a session.
    pub fn save_meta(&self, meta: &mut SessionMeta) -> Result<()> {
        meta.updated_at = Utc::now();
        fs::create_dir_all(&self.root)?;
        let path = self.meta_path(&meta.id);
        let tmp = path.with_extension("json.tmp");
        let raw = serde_json::to_string_pretty(meta)?;
        fs::write(&tmp, raw)?;
        fs::rename(tmp, path)?;
        Ok(())
    }

    /// Create an independent fork of a session at its current tip. Entry ids
    /// and parent links are preserved; the source files are never modified.
    pub fn fork(&self, source: &Session, title: Option<&str>) -> Result<Session> {
        self.fork_with_entries(source, source.entries.clone(), title)
    }

    /// Fork through the entry at `cutoff_index` (zero-based, inclusive).
    /// Trailing tool results that complete tool calls in the prefix are
    /// included so the forked history never splits a call/result pair.
    pub fn fork_at(
        &self,
        source: &Session,
        cutoff_index: usize,
        title: Option<&str>,
    ) -> Result<Session> {
        if cutoff_index >= source.entries.len() {
            return Err(HiloError::Session(format!(
                "message {} is out of range; session has {} entries",
                cutoff_index + 1,
                source.entries.len()
            )));
        }
        let end = safe_fork_end(&source.entries, cutoff_index + 1);
        self.fork_with_entries(source, source.entries[..end].to_vec(), title)
    }

    fn fork_with_entries(
        &self,
        source: &Session,
        entries: Vec<SessionEntry>,
        title: Option<&str>,
    ) -> Result<Session> {
        let mut meta = source.meta.clone();
        meta.id = uuid::Uuid::new_v4().simple().to_string();
        meta.parent_session_id = Some(source.meta.id.clone());
        let title = title
            .map(str::trim)
            .filter(|title| !title.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| format!("{} (fork)", source.meta.display_name()));
        meta.set_title(Some(&title));
        let now = Utc::now();
        meta.created_at = now;
        meta.updated_at = now;
        let mut forked = Session { meta, entries };
        self.write_full(&mut forked)?;
        Ok(forked)
    }

    /// Copy an imported session into this store as a brand-new session. Entry
    /// ids are regenerated (preserving parent links) and the session is bound
    /// to `project_dir` so foreign archives cannot attach to another project.
    pub fn import(&self, mut session: Session, project_dir: PathBuf) -> Result<Session> {
        session.meta.id = uuid::Uuid::new_v4().simple().to_string();
        session.meta.parent_session_id = None;
        session.meta.project_dir = project_dir;
        let title = session.meta.title.take();
        session.meta.set_title(title.as_deref());
        let now = Utc::now();
        session.meta.created_at = now;
        session.meta.updated_at = now;

        let mut remap = HashMap::new();
        for entry in &mut session.entries {
            let old_id = std::mem::take(&mut entry.id);
            let old_parent = entry.parent_id.take();
            let new_id = uuid::Uuid::new_v4().simple().to_string();
            entry.id = new_id.clone();
            entry.parent_id = old_parent.and_then(|parent| remap.get(&parent).cloned());
            remap.insert(old_id, new_id);
        }
        self.write_full(&mut session)?;
        Ok(session)
    }

    /// Replace a session's entry log and metadata. Used by import; normal
    /// conversation writes stay append-only through [`SessionStore::append`].
    fn write_full(&self, session: &mut Session) -> Result<()> {
        fs::create_dir_all(&self.root)?;
        let mut log = String::new();
        for entry in &session.entries {
            log.push_str(&serde_json::to_string(entry)?);
            log.push('\n');
        }
        let log_tmp = self.log_path(&session.meta.id).with_extension("jsonl.tmp");
        fs::write(&log_tmp, log)?;
        fs::rename(&log_tmp, self.log_path(&session.meta.id))?;
        self.save_meta(&mut session.meta)
    }

    fn write_entry(&self, id: &str, entry: &SessionEntry) -> Result<()> {
        fs::create_dir_all(&self.root)?;
        let path = self.log_path(id);
        let mut file = OpenOptions::new().create(true).append(true).open(&path)?;
        let line = serde_json::to_string(entry)?;
        writeln!(file, "{line}")?;
        Ok(())
    }

    fn read_entries(&self, id: &str) -> Result<Vec<SessionEntry>> {
        let path = self.log_path(id);
        if !path.exists() {
            return Ok(Vec::new());
        }
        let file = File::open(&path)?;
        let reader = BufReader::new(file);
        let mut entries = Vec::new();
        for (index, line) in reader.lines().enumerate() {
            let line = line?;
            if line.trim().is_empty() {
                continue;
            }
            match serde_json::from_str::<SessionEntry>(&line) {
                Ok(entry) => entries.push(entry),
                Err(error) => {
                    return Err(HiloError::Session(format!(
                        "failed to parse entry {} of session '{id}': {error}",
                        index + 1
                    )));
                }
            }
        }
        Ok(entries)
    }

    /// Delete a session's metadata and entry log.
    pub fn delete(&self, id: &str) -> Result<()> {
        if id.is_empty() || id.contains('/') || id.contains('\\') || id == "." || id == ".." {
            return Err(HiloError::Session(format!("invalid session id '{id}'")));
        }
        let meta = self.meta_path(id);
        if !meta.exists() {
            return Err(HiloError::Session(format!("session '{id}' not found")));
        }
        fs::remove_file(&meta)?;
        let log = self.log_path(id);
        if log.exists() {
            fs::remove_file(log)?;
        }
        Ok(())
    }

    pub fn meta_path(&self, id: &str) -> PathBuf {
        self.root.join(format!("{id}.json"))
    }

    pub fn log_path(&self, id: &str) -> PathBuf {
        self.root.join(format!("{id}.jsonl"))
    }
}

/// Extend a prefix through immediately following tool results until every
/// assistant tool call inside the prefix has its matching result.
fn safe_fork_end(entries: &[SessionEntry], end: usize) -> usize {
    let mut end = end.min(entries.len());
    loop {
        let mut pending: Vec<&str> = Vec::new();
        for entry in &entries[..end] {
            match &entry.kind {
                EntryKind::Assistant { tool_calls, .. } => {
                    pending.extend(tool_calls.iter().map(|call| call.id.as_str()));
                }
                EntryKind::ToolResult { tool_call_id, .. } => {
                    if let Some(position) = pending.iter().position(|id| *id == tool_call_id) {
                        pending.remove(position);
                    }
                }
                _ => {}
            }
        }
        if pending.is_empty()
            || end >= entries.len()
            || !matches!(entries[end].kind, EntryKind::ToolResult { .. })
        {
            return end;
        }
        end += 1;
    }
}

fn entry_search_text(entry: &SessionEntry) -> String {
    match &entry.kind {
        EntryKind::User { content }
        | EntryKind::Assistant { content, .. }
        | EntryKind::Reasoning { content }
        | EntryKind::Note { content } => content.clone(),
        EntryKind::ToolResult {
            tool_name, content, ..
        } => format!("{tool_name}\n{content}"),
    }
}

/// Count non-overlapping case-insensitive matches and return the char index
/// of the first match in the original text. `needle` is already lowercase.
fn count_query(text: &str, needle: &[char]) -> Option<(usize, usize)> {
    if needle.is_empty() {
        return None;
    }
    let chars: Vec<char> = text.chars().collect();
    let lower: Vec<Vec<char>> = chars
        .iter()
        .map(|c| c.to_lowercase().collect::<Vec<char>>())
        .collect();
    let mut count = 0usize;
    let mut first = None;
    let mut index = 0usize;
    while index < chars.len() {
        if let Some(end) = match_at(&lower, index, needle) {
            if first.is_none() {
                first = Some(index);
            }
            count += 1;
            index = end;
        } else {
            index += 1;
        }
    }
    first.map(|start| (count, start))
}

fn match_at(lower: &[Vec<char>], start: usize, needle: &[char]) -> Option<usize> {
    let mut index = start;
    for expected in needle {
        let piece = lower.get(index)?;
        if piece.len() != 1 || piece[0] != *expected {
            return None;
        }
        index += 1;
    }
    Some(index)
}

fn excerpt_around(text: &str, start_char: usize, needle_len: usize) -> String {
    let chars: Vec<char> = text.chars().collect();
    let context = 32usize;
    let from = start_char.saturating_sub(context);
    let to = (start_char + needle_len + context * 2).min(chars.len());
    let mut excerpt: String = chars[from..to].iter().collect();
    excerpt = excerpt.split_whitespace().collect::<Vec<_>>().join(" ");
    if from > 0 {
        excerpt.insert(0, '…');
    }
    if to < chars.len() {
        excerpt.push('…');
    }
    excerpt
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project() -> PathBuf {
        PathBuf::from("/tmp/example-project")
    }

    #[test]
    fn round_trips_session_entries() {
        let dir = tempfile::tempdir().unwrap();
        let store = SessionStore::new(dir.path());

        let mut session = store.create(project(), "ollama", "qwen2.5").unwrap();
        store
            .append(
                &mut session,
                EntryKind::User {
                    content: "hello".into(),
                },
            )
            .unwrap();
        store
            .append(
                &mut session,
                EntryKind::Assistant {
                    content: "hi".into(),
                    tool_calls: Vec::new(),
                },
            )
            .unwrap();

        let loaded = store.load(&session.meta.id).unwrap();
        assert_eq!(loaded.entries.len(), 2);
        assert_eq!(loaded.meta.endpoint, "ollama");
        assert_eq!(
            loaded.entries[1].parent_id,
            Some(loaded.entries[0].id.clone())
        );
    }

    #[test]
    fn prompt_history_round_trips_in_session_metadata() {
        let dir = tempfile::tempdir().unwrap();
        let store = SessionStore::new(dir.path());
        let mut session = store.create(project(), "ollama", "qwen2.5").unwrap();
        session.meta.prompt_history = vec!["first prompt".into(), "second prompt".into()];
        store.save_meta(&mut session.meta).unwrap();

        let loaded = store.load(&session.meta.id).unwrap();
        assert_eq!(
            loaded.meta.prompt_history,
            vec!["first prompt".to_string(), "second prompt".to_string()]
        );
    }

    #[test]
    fn metadata_without_prompt_history_still_loads() {
        let dir = tempfile::tempdir().unwrap();
        let store = SessionStore::new(dir.path());
        let session = store.create(project(), "ollama", "qwen2.5").unwrap();
        let path = store.meta_path(&session.meta.id);
        let raw = fs::read_to_string(&path).unwrap();
        assert!(!raw.contains("prompt_history"));
        let meta: SessionMeta = serde_json::from_str(&raw).unwrap();
        assert!(meta.prompt_history.is_empty());
        assert_eq!(meta.metrics, crate::session::SessionMetrics::default());
    }

    #[test]
    fn session_metrics_round_trip_through_metadata() {
        let dir = tempfile::tempdir().unwrap();
        let store = SessionStore::new(dir.path());
        let mut session = store.create(project(), "ollama", "qwen2.5").unwrap();
        session.meta.metrics = crate::session::SessionMetrics {
            turns: 4,
            tool_calls: 7,
            input_tokens: 12_000,
            output_tokens: 900,
            elapsed_ms: 8_500,
        };
        store.save_meta(&mut session.meta).unwrap();
        let loaded = store.load(&session.meta.id).unwrap();
        assert_eq!(loaded.meta.metrics, session.meta.metrics);
    }

    #[test]
    fn imports_as_a_new_session_with_fresh_ids_and_links() {
        let dir = tempfile::tempdir().unwrap();
        let store = SessionStore::new(dir.path());
        let source = Session {
            meta: SessionMeta {
                id: "original-id".into(),
                project_dir: PathBuf::from("/other/project"),
                endpoint: "ollama".into(),
                model: "qwen".into(),
                title: Some("  Renamed   session  ".into()),
                parent_session_id: None,
                last_context_tokens: None,
                prompt_history: Vec::new(),
                metrics: crate::session::SessionMetrics::default(),
                created_at: Utc::now(),
                updated_at: Utc::now(),
            },
            entries: vec![
                SessionEntry::new(
                    None,
                    EntryKind::User {
                        content: "hello".into(),
                    },
                ),
                SessionEntry::new(
                    Some("first".into()),
                    EntryKind::Assistant {
                        content: "hi".into(),
                        tool_calls: Vec::new(),
                    },
                ),
            ],
        };
        // Parent links still resolve even if the first id is non-standard.
        let mut source = source;
        source.entries[1].parent_id = Some(source.entries[0].id.clone());

        let imported = store.import(source, PathBuf::from("/repo")).unwrap();
        assert_ne!(imported.meta.id, "original-id");
        assert_eq!(imported.meta.project_dir, PathBuf::from("/repo"));
        assert_eq!(imported.meta.title.as_deref(), Some("Renamed session"));
        assert_eq!(imported.entries.len(), 2);
        assert_ne!(imported.entries[0].id, imported.entries[1].id);
        assert_eq!(
            imported.entries[1].parent_id.as_deref(),
            Some(imported.entries[0].id.as_str())
        );

        let loaded = store.load(&imported.meta.id).unwrap();
        assert_eq!(loaded.entries.len(), 2);
        assert_eq!(loaded.meta.title.as_deref(), Some("Renamed session"));
    }

    #[test]
    fn finds_latest_session_for_project() {
        let dir = tempfile::tempdir().unwrap();
        let store = SessionStore::new(dir.path());

        let older = store.create(project(), "ollama", "a").unwrap();
        let mut newer = store.create(project(), "ollama", "b").unwrap();
        store
            .append(
                &mut newer,
                EntryKind::User {
                    content: "newer".into(),
                },
            )
            .unwrap();

        let latest = store.latest_for_project(&project()).unwrap().unwrap();
        assert_ne!(latest.meta.id, older.meta.id);
        assert_eq!(latest.meta.id, newer.meta.id);
    }

    #[test]
    fn forks_copy_entries_without_modifying_the_source() {
        let dir = tempfile::tempdir().unwrap();
        let store = SessionStore::new(dir.path());
        let mut source = store.create(project(), "ollama", "qwen2.5").unwrap();
        store
            .append(
                &mut source,
                EntryKind::User {
                    content: "hello".into(),
                },
            )
            .unwrap();
        let source_log_before = fs::read_to_string(store.log_path(&source.meta.id)).unwrap();

        let forked = store.fork(&source, None).unwrap();
        assert_ne!(forked.meta.id, source.meta.id);
        assert_eq!(
            forked.meta.parent_session_id.as_deref(),
            Some(source.meta.id.as_str())
        );
        assert!(forked.meta.title.as_deref().unwrap().ends_with("(fork)"));
        assert_eq!(forked.entries.len(), source.entries.len());
        assert_eq!(forked.entries[0].id, source.entries[0].id);
        assert_eq!(
            fs::read_to_string(store.log_path(&source.meta.id)).unwrap(),
            source_log_before
        );
        assert_eq!(store.load(&forked.meta.id).unwrap().entries.len(), 1);
    }

    #[test]
    fn fork_at_includes_complete_tool_call_pairs() {
        let dir = tempfile::tempdir().unwrap();
        let store = SessionStore::new(dir.path());
        let mut source = store.create(project(), "ollama", "qwen2.5").unwrap();
        store
            .append(
                &mut source,
                EntryKind::User {
                    content: "question".into(),
                },
            )
            .unwrap();
        store
            .append(
                &mut source,
                EntryKind::Assistant {
                    content: String::new(),
                    tool_calls: vec![crate::provider::ToolCall {
                        id: "call_1".into(),
                        name: "read".into(),
                        arguments: serde_json::json!({ "path": "a.rs" }),
                    }],
                },
            )
            .unwrap();
        store
            .append(
                &mut source,
                EntryKind::ToolResult {
                    tool_call_id: "call_1".into(),
                    tool_name: "read".into(),
                    content: "body".into(),
                    is_error: false,
                },
            )
            .unwrap();
        store
            .append(
                &mut source,
                EntryKind::Assistant {
                    content: "answer".into(),
                    tool_calls: Vec::new(),
                },
            )
            .unwrap();

        // Selecting the assistant tool-call message includes its result.
        let tool_fork = store.fork_at(&source, 1, Some("after tool call")).unwrap();
        assert_eq!(tool_fork.meta.title.as_deref(), Some("after tool call"));
        assert_eq!(tool_fork.entries.len(), 3);
        assert!(matches!(
            tool_fork.entries[2].kind,
            EntryKind::ToolResult { ref tool_call_id, .. } if tool_call_id == "call_1"
        ));

        // Selecting the result itself also keeps the matching call.
        let result_fork = store.fork_at(&source, 2, None).unwrap();
        assert_eq!(result_fork.entries.len(), 3);

        // Selecting the first user message stops before the tool call.
        let user_fork = store.fork_at(&source, 0, None).unwrap();
        assert_eq!(user_fork.entries.len(), 1);

        let tip_fork = store.fork_at(&source, 3, None).unwrap();
        assert_eq!(tip_fork.entries.len(), 4);
        assert!(store.fork_at(&source, 4, None).is_err());
        // Source history is unchanged.
        assert_eq!(source.entries.len(), 4);
    }

    #[test]
    fn delete_removes_metadata_and_log() {
        let dir = tempfile::tempdir().unwrap();
        let store = SessionStore::new(dir.path());
        let session = store.create(project(), "ollama", "qwen2.5").unwrap();
        assert!(store.meta_path(&session.meta.id).exists());
        assert!(store.log_path(&session.meta.id).exists());

        store.delete(&session.meta.id).unwrap();
        assert!(!store.meta_path(&session.meta.id).exists());
        assert!(!store.log_path(&session.meta.id).exists());
        assert!(store.load(&session.meta.id).is_err());
        assert!(store.delete(&session.meta.id).is_err());
        assert!(store.delete("../escape").is_err());
    }
}
