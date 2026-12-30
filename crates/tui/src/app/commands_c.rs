//! Session, model, auth, copy, compaction, and approval commands.

use super::commands::Runtime;
use super::helpers::{build_state, spawn_context_lookup};
use super::logout::logout_in_tui;
use super::*;

impl Runtime<'_> {
    pub(super) fn handle_commands_c(&mut self, command: TuiCommand) -> Result<()> {
        match command {
            TuiCommand::LoadModels(endpoint) => {
                let app_task = Arc::clone(self.app);
                let tx = self.ui_tx.clone();
                tokio::spawn(async move {
                    let result = app_task.list_models(&endpoint).await;
                    let _ = tx.send(UiEvent::Models(result));
                });
            }
            TuiCommand::SelectModel(model) => match self.app.select_model(self.session, &model) {
                Ok(()) => {
                    self.state.model = model;
                    self.state.context_tokens = None;
                    self.state.sync_context_window();
                    spawn_context_lookup(self.app, self.ui_tx, self.state);
                    self.state.status = "model selected".to_string();
                }
                Err(error) => self.state.status = error.to_string(),
            },
            TuiCommand::NewSession => {
                if self.task.is_some() {
                    self.state.status = "wait for the current turn to finish".to_string();
                    return Ok(());
                }
                match self.app.new_session() {
                    Ok(session) => {
                        self.app.clear_mcp_tools();
                        *self.session = session;
                        *self.state = build_state(self.app, self.session);
                        spawn_context_lookup(self.app, self.ui_tx, self.state);
                        self.state.status = format!("new session {}", self.state.session_id);
                    }
                    Err(error) => {
                        self.state.status = format!("new session failed: {error}");
                    }
                }
            }
            TuiCommand::OpenSessions => {
                if self.task.is_some() {
                    self.state.status = "wait for the current turn to finish".to_string();
                    return Ok(());
                }
                match self.app.sessions() {
                    Ok(sessions) if sessions.is_empty() => {
                        self.state.status = "no saved sessions".to_string();
                    }
                    Ok(sessions) => self.state.open_session_picker(sessions),
                    Err(error) => {
                        self.state.status = format!("could not list sessions: {error}");
                    }
                }
            }
            TuiCommand::SearchSessions(query) => match self.app.search_sessions(&query) {
                Ok(hits) if hits.is_empty() => {
                    self.state.session_picker_open = false;
                    self.state.status = format!("no saved sessions match \"{}\"", query.trim());
                }
                Ok(hits) => {
                    let count = hits.len();
                    self.state.open_session_search(hits, &query);
                    self.state.status = format!("{count} saved session match(es) · Enter resume");
                }
                Err(error) => {
                    self.state.status = format!("could not search sessions: {error}");
                }
            },
            TuiCommand::ResumeSession(id) => {
                if self.task.is_some() {
                    self.state.status = "wait for the current turn to finish".to_string();
                    return Ok(());
                }
                match self.app.resume_session(&id) {
                    Ok(resumed) => {
                        self.app.clear_mcp_tools();
                        *self.session = resumed;
                        *self.state = build_state(self.app, self.session);
                        spawn_context_lookup(self.app, self.ui_tx, self.state);
                        self.state.status = format!("resumed session {}", self.state.session_id);
                    }
                    Err(error) => {
                        // `/resume <text>` falls back to full-text session
                        // search when the argument is not a session id, so the
                        // old `/sessions <query>` behaviour stays available.
                        match self.app.search_sessions(&id) {
                            Ok(hits) if !hits.is_empty() => {
                                let count = hits.len();
                                self.state.open_session_search(hits, &id);
                                self.state.status =
                                    format!("{count} saved session match(es) · Enter resume");
                            }
                            _ => {
                                self.state.session_picker_open = false;
                                self.state.status = format!("resume failed: {error}");
                            }
                        }
                    }
                }
            }
            TuiCommand::RenameSession(title) => {
                if self.task.is_some() {
                    self.state.status = "wait for the current turn to finish".to_string();
                    return Ok(());
                }
                match self.app.rename_session(self.session, Some(&title)) {
                    Ok(()) => {
                        self.state.session_title = self.session.meta.title.clone();
                        let name = self.session.meta.display_name();
                        self.state.status = format!("renamed session to {name}");
                    }
                    Err(error) => {
                        self.state.status = format!("rename failed: {error}");
                    }
                }
            }
            TuiCommand::RenameSavedSession { id, title } => {
                if self.task.is_some() {
                    self.state.status = "wait for the current turn to finish".to_string();
                    return Ok(());
                }
                match self.app.rename_session_by_id(&id, Some(&title)) {
                    Ok(meta) => {
                        let renamed_active = meta.id.starts_with(&self.state.session_id);
                        let name = meta.display_name();
                        match self.app.sessions() {
                            Ok(sessions) => self.state.reload_session_picker(sessions),
                            Err(error) => {
                                self.state.status = format!("could not refresh sessions: {error}");
                                return Ok(());
                            }
                        }
                        if renamed_active {
                            self.state.session_title = meta.title.clone();
                        }
                        self.state.status = format!("renamed session to {name}");
                    }
                    Err(error) => {
                        self.state.status = format!("rename failed: {error}");
                    }
                }
            }
            TuiCommand::ExportSession(raw) => {
                if self.task.is_some() {
                    self.state.status = "wait for the current turn to finish".to_string();
                    return Ok(());
                }
                let path = if raw.trim().is_empty() {
                    self.app.default_export_path(self.session)
                } else {
                    PathBuf::from(raw.trim())
                };
                match self.app.export_session(self.session, &path) {
                    Ok(path) => {
                        self.state.status = format!("exported session to {}", path.display());
                    }
                    Err(error) => {
                        self.state.status = format!("export failed: {error}");
                    }
                }
            }
            TuiCommand::ImportSession(raw) => {
                if self.task.is_some() {
                    self.state.status = "wait for the current turn to finish".to_string();
                    return Ok(());
                }
                match self.app.import_session(Path::new(raw.trim())) {
                    Ok(imported) => {
                        self.app.clear_mcp_tools();
                        *self.session = imported;
                        *self.state = build_state(self.app, self.session);
                        spawn_context_lookup(self.app, self.ui_tx, self.state);
                        self.state.status = format!("imported session {}", self.state.session_id);
                    }
                    Err(error) => {
                        self.state.status = format!("import failed: {error}");
                    }
                }
            }
            TuiCommand::DeleteSession(id) => {
                if self.task.is_some() {
                    self.state.status = "wait for the current turn to finish".to_string();
                    return Ok(());
                }
                match self.app.delete_session(&id) {
                    Ok(meta) => {
                        let name = meta.display_name();
                        match self.app.sessions() {
                            Ok(sessions) => self.state.reload_session_picker(sessions),
                            Err(error) => {
                                self.state.session_delete_confirm = None;
                                self.state.status = format!("could not refresh sessions: {error}");
                                return Ok(());
                            }
                        }
                        self.state.status = format!("deleted session {name}");
                    }
                    Err(error) => {
                        self.state.session_delete_confirm = None;
                        self.state.status = format!("delete failed: {error}");
                    }
                }
            }
            TuiCommand::OpenForkPicker => {
                if self.task.is_some() {
                    self.state.status = "wait for the current turn to finish".to_string();
                    return Ok(());
                }
                let entries = state::ForkEntry::from_session(self.session);
                self.state.open_fork_picker(entries);
            }
            TuiCommand::ForkSession(title) => {
                if self.task.is_some() {
                    self.state.status = "wait for the current turn to finish".to_string();
                    return Ok(());
                }
                let parent = self.session.meta.display_name();
                match self.app.fork_session(self.session, title.as_deref()) {
                    Ok(forked) => {
                        self.app.clear_mcp_tools();
                        *self.session = forked;
                        *self.state = build_state(self.app, self.session);
                        spawn_context_lookup(self.app, self.ui_tx, self.state);
                        self.state.status =
                            format!("forked session {} from {parent}", self.state.session_id);
                    }
                    Err(error) => {
                        self.state.status = format!("fork failed: {error}");
                    }
                }
            }
            TuiCommand::ForkSessionAt { entry_index, title } => {
                if self.task.is_some() {
                    self.state.status = "wait for the current turn to finish".to_string();
                    return Ok(());
                }
                let parent = self.session.meta.display_name();
                match self
                    .app
                    .fork_session_at(self.session, entry_index, title.as_deref())
                {
                    Ok(forked) => {
                        *self.session = forked;
                        *self.state = build_state(self.app, self.session);
                        spawn_context_lookup(self.app, self.ui_tx, self.state);
                        self.state.status = format!(
                            "forked session {} from {parent} at message {}",
                            self.state.session_id,
                            entry_index + 1
                        );
                    }
                    Err(error) => {
                        self.state.status = format!("fork failed: {error}");
                    }
                }
            }
            TuiCommand::Copy(text) => match clipboard::copy_text(&text) {
                Ok(()) => {
                    self.state.status = format!(
                        "copied {} char{} to clipboard",
                        text.chars().count(),
                        if text.chars().count() == 1 { "" } else { "s" }
                    );
                }
                Err(error) => self.state.status = format!("copy failed: {error}"),
            },
            TuiCommand::Compact(instructions) => {
                if self.task.is_some() {
                    self.state.status = "wait for the current turn to finish".to_string();
                    return Ok(());
                }
                let cancel = Cancellation::new();
                *self.cancellation = Some(cancel.clone());
                self.state.start_compaction();
                let app_task = Arc::clone(self.app);
                let tx = self.ui_tx.clone();
                let mut compact_session = self.session.clone();
                *self.task = Some(tokio::spawn(async move {
                    let result = app_task
                        .compact_session_with_cancel(
                            &mut compact_session,
                            instructions.as_deref(),
                            &cancel,
                        )
                        .await;
                    let _ = tx.send(UiEvent::CompactionFinished {
                        session: Box::new(compact_session),
                        result,
                    });
                }));
            }
            TuiCommand::Login(provider) => {
                if self.task.is_some() || self.state.auth_busy {
                    self.state.status = "wait for the current turn to finish".to_string();
                    return Ok(());
                }
                if !self.state.auth_busy {
                    self.state.auth_busy = true;
                    self.state.status = "signing in…".to_string();
                }
                let app_task = Arc::clone(self.app);
                let tx = self.ui_tx.clone();
                tokio::spawn(async move {
                    let mut interaction = ChannelAuthInteraction::new(tx.clone(), true);
                    let result = app_task
                        .auth()
                        .login(
                            provider.as_deref(),
                            LoginOptions::default(),
                            &mut interaction,
                        )
                        .await;
                    let _ = tx.send(UiEvent::AuthFinished(result));
                });
            }
            TuiCommand::Logout(provider) => {
                if self.task.is_some() || self.state.auth_busy {
                    self.state.status = "wait for the current turn to finish".to_string();
                    return Ok(());
                }
                let manager = self.app.auth().clone();
                match logout_in_tui(&manager, provider, self.state, self.ui_tx) {
                    Ok(()) => {}
                    Err(error) => self.state.status = format!("logout failed: {error}"),
                }
            }
            TuiCommand::Approve {
                request_id,
                decision,
            } => {
                if let Some(pending) = self.state.take_approval(&request_id) {
                    let _ = pending.respond.send(decision);
                }
            }
            _ => {}
        }
        Ok(())
    }
}
