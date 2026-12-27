//! Editor commands: project switching, resources, undo, update, git, permissions.

use super::commands::Runtime;
use super::helpers::{build_state, spawn_context_lookup};
use super::*;

impl Runtime<'_> {
    pub(super) fn handle_commands_a(&mut self, command: TuiCommand) -> Result<()> {
        match command {
            TuiCommand::ChangeDirectory(path) => {
                if self.task.is_some() {
                    self.state.status = "wait for the current turn to finish".into();
                    return Ok(());
                }
                let Some(raw_path) = path else {
                    self.state.status =
                        format!("project directory: {}", self.app.project_dir.display());
                    return Ok(());
                };
                let raw_path = raw_path.trim();
                let raw_path = raw_path
                    .strip_prefix('"')
                    .and_then(|path| path.strip_suffix('"'))
                    .or_else(|| {
                        raw_path
                            .strip_prefix('\'')
                            .and_then(|path| path.strip_suffix('\''))
                    })
                    .unwrap_or(raw_path);
                if raw_path.is_empty() {
                    self.state.status = "usage: /cd [path]".into();
                    return Ok(());
                }
                let expanded = if raw_path == "~" {
                    dirs::home_dir().unwrap_or_else(|| PathBuf::from(raw_path))
                } else if let Some(rest) = raw_path.strip_prefix("~/") {
                    dirs::home_dir()
                        .map(|home| home.join(rest))
                        .unwrap_or_else(|| PathBuf::from(raw_path))
                } else {
                    PathBuf::from(raw_path)
                };
                let candidate = if expanded.is_absolute() {
                    expanded
                } else {
                    self.app.project_dir.join(expanded)
                };
                let project_dir = match candidate.canonicalize() {
                    Ok(path) if path.is_dir() => path,
                    Ok(path) => {
                        self.state.status = format!("not a directory: {}", path.display());
                        return Ok(());
                    }
                    Err(error) => {
                        self.state.status =
                            format!("cannot open directory '{}': {error}", candidate.display());
                        return Ok(());
                    }
                };
                let endpoint = self.session.meta.endpoint.clone();
                let model = self.session.meta.model.clone();
                let tool_mode = self.app.settings(&endpoint).tool_mode;
                let next_app = match App::bootstrap(
                    Some(project_dir.clone()),
                    Some(self.app.config_path().to_path_buf()),
                    Some(endpoint),
                ) {
                    Ok(next_app) => next_app,
                    Err(error) => {
                        self.state.status = format!("cannot switch project: {error}");
                        return Ok(());
                    }
                };
                next_app.set_tool_mode(tool_mode);
                let next_session = match next_app.latest_session() {
                    Ok(Some(session)) if next_app.endpoint(&session.meta.endpoint).is_some() => {
                        Ok(session)
                    }
                    Ok(_) => {
                        let mut session = match next_app.new_session() {
                            Ok(session) => session,
                            Err(error) => {
                                self.state.status =
                                    format!("cannot create project session: {error}");
                                return Ok(());
                            }
                        };
                        next_app
                            .select_model(&mut session, &model)
                            .map(|()| session)
                    }
                    Err(error) => Err(error),
                };
                match next_session {
                    Ok(session) => {
                        *self.app = Arc::new(next_app);
                        *self.session = session;
                        self.app.clear_mcp_tools();
                        *self.state = build_state(self.app, self.session);
                        spawn_context_lookup(self.app, self.ui_tx, self.state);
                        self.state.status = format!("project: {}", project_dir.display());
                    }
                    Err(error) => {
                        self.state.status = format!("cannot switch project: {error}");
                    }
                }
            }
            TuiCommand::ReloadResources => {
                let resources = self.app.reload_resources();
                self.state.apply_resources(&resources);
                self.state.refresh_project_files();
                self.state.git_status = self.app.git_status();
                self.state.status = format!(
                    "reloaded {} instruction file(s) and {} skill(s)",
                    resources.sources.len(),
                    resources.skills.len()
                );
            }
            TuiCommand::InitInstructions => match self.app.init_project_instructions() {
                Ok(path) => {
                    let resources = self.app.resources();
                    self.state.apply_resources(&resources);
                    self.state.refresh_project_files();
                    self.state.status = format!(
                        "created {} ({} instruction file(s) loaded)",
                        path.display(),
                        resources.sources.len()
                    );
                    self.state.entries.push(state::TranscriptEntry::new(
                        state::Speaker::System,
                        self.state.status.clone(),
                    ));
                }
                Err(error) => {
                    self.state.status = error.to_string();
                }
            },
            TuiCommand::PinFile(path) => match self.app.pin_project_file(&path) {
                Ok(message) => {
                    self.state.apply_resources(&self.app.resources());
                    self.state.status = message;
                }
                Err(error) => {
                    self.state.status = error.to_string();
                }
            },
            TuiCommand::UnpinFile(path) => match self.app.unpin_project_file(&path) {
                Ok(message) => {
                    self.state.apply_resources(&self.app.resources());
                    self.state.status = message;
                }
                Err(error) => {
                    self.state.status = error.to_string();
                }
            },
            TuiCommand::Undo => {
                if self.task.is_some() {
                    self.state.status = "wait for the current turn to finish".into();
                    return Ok(());
                }
                match self.app.undo_last_turn(self.session) {
                    Ok(outcome) => {
                        let message = outcome.summary();
                        self.state.status = message.clone();
                        self.state
                            .entries
                            .push(state::TranscriptEntry::new(state::Speaker::System, message));
                        self.state.refresh_project_files();
                        self.state.git_status = self.app.git_status();
                    }
                    Err(error) => {
                        let message = error.to_string();
                        self.state.status = message.clone();
                        self.state
                            .entries
                            .push(state::TranscriptEntry::new(state::Speaker::Error, message));
                    }
                }
            }
            TuiCommand::Update => {
                if self.task.is_some() {
                    self.state.status = "wait for the current turn to finish".into();
                    return Ok(());
                }
                if self.state.update_busy {
                    self.state.status = "an update is already running".into();
                    return Ok(());
                }
                self.state.update_busy = true;
                self.state.status = "updating Hilo from source…".into();
                let tx = self.ui_tx.clone();
                tokio::spawn(async move {
                    let progress = tx.clone();
                    let result = hilo_core::update::self_update(move |line| {
                        let _ = progress.send(UiEvent::UpdateProgress(line));
                    })
                    .await;
                    let _ = tx.send(UiEvent::UpdateFinished(result));
                });
            }
            TuiCommand::OpenGit => {
                let status = self.app.git_status();
                let diff = if status.is_some() {
                    self.app.git_diff().unwrap_or_default()
                } else {
                    String::new()
                };
                self.state.git_status = status.clone();
                self.state.git_modal = Some(state::GitModal {
                    status,
                    diff,
                    agent_files: self.state.agent_files.clone(),
                    scroll: 0,
                });
            }
            TuiCommand::OpenPermissions => {
                self.state.open_permissions_modal_with_rules(
                    self.app.permission_grant_list(),
                    self.app.persistent_permission_list(),
                );
            }
            TuiCommand::RevokePermissionGrant { tool, risk } => {
                let removed = self.app.revoke_permission_grant(&tool, risk);
                self.state.refresh_permission_state(
                    self.app.permission_grant_list(),
                    self.app.persistent_permission_list(),
                );
                if let Some(modal) = &mut self.state.permissions_modal {
                    modal.status = Some(if removed {
                        format!(
                            "revoked always-allow for {tool} ({})",
                            state::risk_label(risk)
                        )
                    } else {
                        "grant was already inactive".into()
                    });
                }
            }
            TuiCommand::RevokePersistentRule { tool, risk } => {
                match self.app.revoke_persistent_permission_rule(&tool, risk) {
                    Ok(removed) => {
                        self.state.refresh_permission_state(
                            self.app.permission_grant_list(),
                            self.app.persistent_permission_list(),
                        );
                        if let Some(modal) = &mut self.state.permissions_modal {
                            modal.status = Some(if removed {
                                format!(
                                    "removed persistent rule for {tool} ({})",
                                    state::risk_label(risk)
                                )
                            } else {
                                "rule was already inactive".into()
                            });
                        }
                    }
                    Err(error) => {
                        if let Some(modal) = &mut self.state.permissions_modal {
                            modal.status = Some(format!("failed to save permission rule: {error}"));
                        }
                    }
                }
            }
            TuiCommand::ClearPermissionGrants => {
                self.app.clear_permission_grants();
                self.state.refresh_permission_state(
                    self.app.permission_grant_list(),
                    self.app.persistent_permission_list(),
                );
                if let Some(modal) = &mut self.state.permissions_modal {
                    modal.status = Some("cleared all session grants".into());
                }
            }
            TuiCommand::ClearPersistentRules => {
                match self.app.clear_persistent_permission_rules() {
                    Ok(()) => {
                        self.state.refresh_permission_state(
                            self.app.permission_grant_list(),
                            self.app.persistent_permission_list(),
                        );
                        if let Some(modal) = &mut self.state.permissions_modal {
                            modal.status = Some("cleared all persistent rules".into());
                        }
                    }
                    Err(error) => {
                        if let Some(modal) = &mut self.state.permissions_modal {
                            modal.status =
                                Some(format!("failed to save permission rules: {error}"));
                        }
                    }
                }
            }
            _ => {}
        }
        Ok(())
    }
}
