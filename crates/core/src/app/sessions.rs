//! Session lifecycle, search, import/export, fork, and undo helpers.

use std::{
    fs,
    path::{Path, PathBuf},
};

use chrono::Utc;

use crate::error::{HiloError, Result};
use crate::session::{SESSION_ARCHIVE_VERSION, Session, SessionArchive, SessionMeta};

use super::App;
use super::preferences::expand_tilde;

impl App {
    pub fn new_session(&self) -> Result<Session> {
        let config = self.config();
        let preferred = self
            .preferred_endpoint
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        let endpoint = config
            .endpoint(&preferred)
            .unwrap_or_else(|| config.default_endpoint());
        let endpoint_name = endpoint.name.clone();
        let preferred_model = self
            .preferred_model
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
            .filter(|model| !model.trim().is_empty());
        let model = preferred_model.unwrap_or_else(|| endpoint.model.clone());
        self.store
            .create(self.project_dir.clone(), endpoint_name, model)
    }

    pub fn latest_session(&self) -> Result<Option<Session>> {
        self.store.latest_for_project(&self.project_dir)
    }

    pub fn load_session(&self, id: &str) -> Result<Session> {
        let session = self.store.load(id)?;
        if session.meta.project_dir != self.project_dir {
            return Err(HiloError::Session(format!(
                "session '{id}' belongs to {}",
                session.meta.project_dir.display()
            )));
        }
        Ok(session)
    }

    pub fn sessions(&self) -> Result<Vec<SessionMeta>> {
        self.store.for_project(&self.project_dir)
    }

    /// Full-text search across this project's saved session entry logs.
    pub fn search_sessions(&self, query: &str) -> Result<Vec<crate::session::SessionSearchHit>> {
        self.store.search_for_project(&self.project_dir, query)
    }

    /// Restore a session by full id or an unambiguous id prefix.
    pub fn resume_session(&self, query: &str) -> Result<Session> {
        let query = query.trim();
        if query.is_empty() {
            return Err(HiloError::Session("session id must not be empty".into()));
        }
        let sessions = self.sessions()?;
        if let Some(meta) = sessions.iter().find(|meta| meta.id == query) {
            return self.load_session(&meta.id);
        }
        let matches: Vec<_> = sessions
            .iter()
            .filter(|meta| meta.id.starts_with(query))
            .collect();
        match matches.as_slice() {
            [meta] => self.load_session(&meta.id),
            [] => Err(HiloError::Session(format!("session '{query}' not found"))),
            _ => Err(HiloError::Session(format!(
                "session id prefix '{query}' matches {} sessions",
                matches.len()
            ))),
        }
    }

    /// Set or clear a session's display title and persist the metadata.
    pub fn rename_session(&self, session: &mut Session, title: Option<&str>) -> Result<()> {
        session.meta.set_title(title);
        self.store.save_meta(&mut session.meta)
    }

    /// Rename a saved session by full id or unique prefix, returning the
    /// updated metadata. Used by the TUI session picker without resuming it.
    pub fn rename_session_by_id(&self, query: &str, title: Option<&str>) -> Result<SessionMeta> {
        let mut session = self.resume_session(query)?;
        session.meta.set_title(title);
        self.store.save_meta(&mut session.meta)?;
        Ok(session.meta)
    }

    /// Delete a saved session by full id or unique prefix.
    pub fn delete_session(&self, query: &str) -> Result<SessionMeta> {
        let session = self.resume_session(query)?;
        self.store.delete(&session.meta.id)?;
        let _ = fs::remove_dir_all(self.checkpoint_root(&session.meta.id));
        Ok(session.meta)
    }

    /// Fork a session belonging to this project into a new independent
    /// session at its current tip. The source history is left untouched.
    pub fn fork_session(&self, source: &Session, title: Option<&str>) -> Result<Session> {
        self.ensure_project_session(source)?;
        self.store.fork(source, title)
    }

    /// Fork a session through the entry at `entry_index` (zero-based,
    /// inclusive). Completes trailing tool-call pairs when needed.
    pub fn fork_session_at(
        &self,
        source: &Session,
        entry_index: usize,
        title: Option<&str>,
    ) -> Result<Session> {
        self.ensure_project_session(source)?;
        self.store.fork_at(source, entry_index, title)
    }

    pub(super) fn ensure_project_session(&self, session: &Session) -> Result<()> {
        if session.meta.project_dir != self.project_dir {
            return Err(HiloError::Session(format!(
                "session '{}' belongs to {}",
                session.meta.id,
                session.meta.project_dir.display()
            )));
        }
        Ok(())
    }

    pub(super) fn checkpoint_root(&self, session_id: &str) -> PathBuf {
        self.store.root().join("checkpoints").join(session_id)
    }

    /// Restore files changed by the most recent turn that wrote files through
    /// `write`/`edit`, removing that checkpoint so repeated `/undo` walks back.
    pub fn undo_last_turn(&self, session: &Session) -> Result<crate::checkpoint::UndoOutcome> {
        self.ensure_project_session(session)?;
        crate::checkpoint::undo_last(&self.checkpoint_root(&session.meta.id), &self.project_dir)
    }

    /// Default export path inside the project when no explicit path is given.
    pub fn default_export_path(&self, session: &Session) -> PathBuf {
        let short: String = session.meta.id.chars().take(8).collect();
        self.project_dir.join(format!("hilo-session-{short}.json"))
    }

    /// Write a portable JSON archive for a session.
    pub fn export_session(&self, session: &Session, path: &Path) -> Result<PathBuf> {
        let path = expand_tilde(path);
        let archive = SessionArchive {
            version: SESSION_ARCHIVE_VERSION,
            exported_at: Utc::now(),
            session: session.clone(),
        };
        let raw = serde_json::to_string_pretty(&archive)?;
        if let Some(parent) = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
        {
            fs::create_dir_all(parent)?;
        }
        let file_name = path.file_name().ok_or_else(|| {
            HiloError::Session(format!("invalid export path '{}'", path.display()))
        })?;
        let tmp = path.with_file_name(format!("{}.tmp", file_name.to_string_lossy()));
        fs::write(&tmp, raw)?;
        fs::rename(&tmp, &path)?;
        Ok(path)
    }

    /// Import a session archive (or bare session JSON) as a new local session
    /// bound to this project. The archive is never written over an existing id.
    pub fn import_session(&self, path: &Path) -> Result<Session> {
        let path = expand_tilde(path);
        let raw = fs::read_to_string(&path).map_err(|error| {
            HiloError::Session(format!(
                "cannot read session archive '{}': {error}",
                path.display()
            ))
        })?;
        let session = match serde_json::from_str::<SessionArchive>(&raw) {
            Ok(archive) => {
                if archive.version != SESSION_ARCHIVE_VERSION {
                    return Err(HiloError::Session(format!(
                        "unsupported session archive version {} (expected {})",
                        archive.version, SESSION_ARCHIVE_VERSION
                    )));
                }
                archive.session
            }
            Err(archive_error) => serde_json::from_str::<Session>(&raw).map_err(|_| {
                HiloError::Session(format!(
                    "invalid session archive '{}': {archive_error}",
                    path.display()
                ))
            })?,
        };
        self.store.import(session, self.project_dir.clone())
    }
}
