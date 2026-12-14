use std::{
    fs::{self, File, OpenOptions},
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
};

use chrono::Utc;

use crate::error::{HiloError, Result};

use super::model::{EntryKind, Session, SessionEntry, SessionMeta};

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

    pub fn meta_path(&self, id: &str) -> PathBuf {
        self.root.join(format!("{id}.json"))
    }

    pub fn log_path(&self, id: &str) -> PathBuf {
        self.root.join(format!("{id}.jsonl"))
    }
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
}
