//! MCP, turn control, subagents, and model/settings commands.

use super::commands::Runtime;
use super::helpers::{
    persist_prompt_history, spawn_context_lookup, spawn_turn, sync_subagent_tasks,
};
use super::*;
use crate::tui::state::SubagentProgressState;
use std::time::Instant;

impl Runtime<'_> {
    pub(super) fn handle_commands_b(&mut self, command: TuiCommand) -> Result<()> {
        match command {
            TuiCommand::McpCatalog => {
                let app_task = Arc::clone(self.app);
                let tx = self.ui_tx.clone();
                tokio::spawn(async move {
                    let _ = tx.send(UiEvent::McpCatalog(app_task.mcp_catalog().await));
                });
            }
            TuiCommand::McpImportCodex => match self.app.import_codex_mcp() {
                Ok(0) => self.state.status = "Codex MCP servers were already imported".into(),
                Ok(count) => {
                    self.state.status =
                        format!("imported {count} Codex MCP server(s); use /mcp to inspect")
                }
                Err(error) => self.state.status = format!("Codex MCP import failed: {error}"),
            },
            TuiCommand::McpSetup(service) => {
                self.state.status = match service.as_str() {
                    "google-calendar" => "Google Calendar: configure and OAuth-authorize its MCP server outside Hilo, then import via /mcp import-codex or add it to Hilo config. See docs/guides/mcp.md".into(),
                    "notion" | "obsidian" => format!(
                        "{service}: configure a compatible MCP server and env-based credentials in Codex, then run /mcp import-codex. See docs/guides/mcp.md"
                    ),
                    _ => "usage: /mcp setup google-calendar|notion|obsidian".into(),
                };
            }
            TuiCommand::McpToggle { name, enabled } => {
                let app_task = Arc::clone(self.app);
                let tx = self.ui_tx.clone();
                tokio::spawn(async move {
                    let result = app_task.set_mcp_tool_enabled(&name, enabled).await;
                    if result.is_ok() {
                        let _ = tx.send(UiEvent::McpCatalog(app_task.mcp_catalog().await));
                    } else {
                        let _ = tx.send(UiEvent::McpCatalog(result.map(|_| Vec::new())));
                    }
                });
            }
            TuiCommand::Submit(prompt) => {
                if self.task.is_some() {
                    return Ok(());
                }
                persist_prompt_history(
                    self.app,
                    self.session,
                    &self.state.prompt_history,
                    &mut self.state.status,
                );
                let (handle, cancel, steering) =
                    spawn_turn(self.app, self.ui_tx, self.session.clone(), prompt);
                *self.task = Some(handle);
                *self.cancellation = Some(cancel);
                *self.steering = Some(steering);
            }
            TuiCommand::Steer(prompt) => {
                if let Some(steering) = self.steering.as_ref() {
                    steering.push(prompt);
                } else if let Some(index) = self
                    .state
                    .pending_steering
                    .iter()
                    .rposition(|pending| pending == &prompt)
                {
                    // Compaction/foreground subagents have no steering inbox;
                    // keep the message as a follow-up instead of dropping it.
                    self.state.pending_steering.remove(index);
                    self.state.prompt_queue.push(prompt);
                    self.state.status =
                        "queued follow-up · will send when the current task ends".into();
                }
            }
            TuiCommand::Interrupt => {
                if let Some(cancellation) = self.cancellation.as_ref() {
                    cancellation.cancel();
                }
            }
            TuiCommand::CancelTool => {
                if let Some(cancellation) = self.cancellation.as_ref() {
                    if self.state.subagent.is_some() {
                        // Foreground `/subagent` progress is a standalone turn,
                        // not a tool inside a parent turn: abort it outright.
                        cancellation.cancel();
                    } else {
                        cancellation.cancel_tool();
                    }
                }
            }
            TuiCommand::RunSubagent {
                prompt,
                endpoint,
                model,
                background,
            } => {
                persist_prompt_history(
                    self.app,
                    self.session,
                    &self.state.prompt_history,
                    &mut self.state.status,
                );
                if background {
                    let id = self
                        .app
                        .spawn_subagent_task(self.session, prompt, endpoint, model);
                    self.state.status = format!("started {id}; use /tasks to inspect or cancel");
                    sync_subagent_tasks(self.app, self.state);
                } else {
                    if self.task.is_some() {
                        self.state.status = "wait for the current turn to finish".to_string();
                        return Ok(());
                    }
                    let app_task = Arc::clone(self.app);
                    let session_snapshot = self.session.clone();
                    let tx = self.ui_tx.clone();
                    let cancel = Cancellation::new();
                    // Store the handle so Esc can interrupt this subagent turn.
                    *self.cancellation = Some(cancel.clone());
                    self.state.subagent = Some(SubagentProgressState {
                        prompt: prompt.clone(),
                        role: "explore",
                        target: match (endpoint.as_deref(), model.as_deref()) {
                            (Some(endpoint), Some(model)) => Some(format!("{endpoint}/{model}")),
                            (Some(endpoint), None) => Some(endpoint.to_string()),
                            _ => None,
                        },
                        tools: 0,
                        errors: 0,
                        started: Instant::now(),
                    });
                    let progress = {
                        let tx = tx.clone();
                        hilo_core::tools::types::SubagentProgress::new(move |activity| {
                            let _ = tx.send(UiEvent::SubagentProgress(activity));
                        })
                    };
                    let subagent_cancel = cancel.clone();
                    *self.task = Some(tokio::spawn(async move {
                        match app_task
                            .run_subagent_with_model_progress(
                                &session_snapshot,
                                &prompt,
                                endpoint.as_deref(),
                                model.as_deref(),
                                &subagent_cancel,
                                Some(progress),
                            )
                            .await
                        {
                            Ok(output) => {
                                let _ = tx.send(UiEvent::Text(output));
                                let _ = tx.send(UiEvent::Finished {
                                    session: Box::new(session_snapshot),
                                    result: Ok(hilo_core::agent::TurnOutcome::default()),
                                });
                            }
                            Err(error) => {
                                let _ = tx.send(UiEvent::Finished {
                                    session: Box::new(session_snapshot),
                                    result: Err(error),
                                });
                            }
                        }
                    }));
                }
            }
            TuiCommand::OpenTasks => {
                self.state.tasks_open = true;
                sync_subagent_tasks(self.app, self.state);
            }
            TuiCommand::CancelSubagentTask(id) => {
                if self.app.cancel_subagent_task(&id) {
                    self.state.status = format!("cancelling {id}…");
                } else {
                    self.state.status = format!("{id} is not running");
                }
                sync_subagent_tasks(self.app, self.state);
            }
            TuiCommand::ClearFinishedTasks => {
                let removed = self.app.clear_finished_subagent_tasks();
                sync_subagent_tasks(self.app, self.state);
                self.state.status = if removed == 0 {
                    "no finished tasks to clear".into()
                } else {
                    format!("cleared {removed} finished self.task(s)")
                };
            }
            TuiCommand::SwitchModel(name) => {
                if self.task.is_some() {
                    self.state.status = "wait for the current turn to finish".to_string();
                    return Ok(());
                }
                match self.app.switch_endpoint(self.session, &name) {
                    Ok(endpoint) => {
                        self.state.endpoint = endpoint.name;
                        self.state.model = endpoint.model;
                        self.state.context_tokens = None;
                        self.state.sync_context_window();
                        spawn_context_lookup(self.app, self.ui_tx, self.state);
                        self.state.status = "model switched".to_string();
                    }
                    Err(error) => {
                        self.state.status = error.to_string();
                    }
                }
            }
            TuiCommand::AddOllamaServer { name, base_url } => {
                if self.task.is_some() {
                    self.state.status = "wait for the current turn to finish".to_string();
                    return Ok(());
                }
                match self.app.add_ollama_endpoint(&name, &base_url, None) {
                    Ok(summary) => {
                        self.state.endpoints = self.app.endpoints();
                        if let Ok(endpoint) = self.app.switch_endpoint(self.session, &summary.name)
                        {
                            self.state.endpoint = endpoint.name.clone();
                            self.state.model = endpoint.model;
                            self.state.context_tokens = None;
                            self.state.sync_context_window();
                            spawn_context_lookup(self.app, self.ui_tx, self.state);
                        }
                        self.state.models_loading = true;
                        self.state.models_error = None;
                        let app_task = Arc::clone(self.app);
                        let tx = self.ui_tx.clone();
                        let endpoint_name = summary.name.clone();
                        tokio::spawn(async move {
                            let result = app_task.list_models(&endpoint_name).await;
                            let _ = tx.send(UiEvent::Models(result));
                        });
                        self.state.status = format!(
                            "added Ollama server '{}' ({}); checking connection…",
                            summary.name, base_url
                        );
                    }
                    Err(error) => {
                        self.state.status = error.to_string();
                    }
                }
            }
            TuiCommand::RemoveEndpoint(name) => {
                if self.task.is_some() {
                    self.state.status = "wait for the current turn to finish".to_string();
                    return Ok(());
                }
                match self.app.remove_endpoint(&name) {
                    Ok(()) => {
                        self.state.endpoints = self.app.endpoints();
                        if self.state.endpoint == name
                            && let Some(first) = self.state.endpoints.first().cloned()
                            && let Ok(endpoint) =
                                self.app.switch_endpoint(self.session, &first.name)
                        {
                            self.state.endpoint = endpoint.name;
                            self.state.model = endpoint.model;
                            self.state.context_tokens = None;
                            self.state.sync_context_window();
                            spawn_context_lookup(self.app, self.ui_tx, self.state);
                        }
                        self.state.status = format!("removed endpoint '{name}'");
                    }
                    Err(error) => {
                        self.state.status = error.to_string();
                    }
                }
            }
            TuiCommand::SaveSettings(settings) => {
                let endpoint = self.session.meta.endpoint.clone();
                match self.app.save_settings(&endpoint, &settings) {
                    Ok(path) => {
                        let saved = self.app.settings(&endpoint);
                        self.state.endpoints = self.app.endpoints();
                        self.state.settings.saved = saved.clone();
                        self.state.settings.values = saved;
                        self.state.settings.editing = None;
                        self.state.settings.status = None;
                        self.state.show_reasoning = self.state.settings.values.show_reasoning;
                        self.state.context_window = None;
                        self.state.sync_context_window();
                        spawn_context_lookup(self.app, self.ui_tx, self.state);
                        if let Some(modal) = &mut self.state.permissions_modal {
                            modal.status = Some(format!(
                                "permission policy saved to {} (applies to future turns)",
                                path.display()
                            ));
                        }
                        self.state.status = format!("settings saved to {}", path.display());
                    }
                    Err(error) => {
                        let message = format!("settings save failed: {error}");
                        self.state.settings.status = Some(message.clone());
                        if let Some(modal) = &mut self.state.permissions_modal {
                            modal.status = Some(message.clone());
                        }
                        self.state.status = message;
                    }
                }
            }
            _ => {}
        }
        Ok(())
    }
}
