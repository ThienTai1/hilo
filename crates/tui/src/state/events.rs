//! Application event application and output scrolling.

use super::*;

impl TuiState {
    pub fn apply_event(&mut self, e: UiEvent) {
        match e {
            UiEvent::McpCatalog(result) => match result {
                Ok(items) if items.is_empty() => {
                    self.mcp_items.clear();
                    if self.resource_skills_tab && !self.skill_commands.is_empty() {
                        self.mcp_open = true;
                        self.status = "no MCP tools found; Skills tab is available".into();
                    } else {
                        self.mcp_open = false;
                        self.status = "no MCP tools found; configure servers in Hilo TOML".into();
                    }
                }
                Ok(items) => {
                    self.mcp_items = items;
                    let count = if self.resource_skills_tab {
                        self.resource_skill_indices().len()
                    } else {
                        self.resource_mcp_indices().len()
                    };
                    self.mcp_selected = self.mcp_selected.min(count.saturating_sub(1));
                    self.mcp_open = true;
                    self.status = format!(
                        "{} MCP tools · Enter/Space toggles · Esc closes",
                        self.mcp_items.len()
                    );
                }
                Err(error) => self.status = format!("MCP: {error}"),
            },
            UiEvent::CompactionStarted => self.start_auto_compaction(),
            UiEvent::AutoCompactionFinished(outcome) => self.finish_auto_compaction(&outcome),
            UiEvent::AutoCompactionFailed(message) => self.fail_auto_compaction(&message),
            UiEvent::Reasoning(t) => self.push_reasoning(&t),
            UiEvent::Text(t) => self.push_stream(&t),
            UiEvent::SteeringDelivered(text) => self.deliver_steering(&text),
            UiEvent::AttemptDiscarded => self.discard_partial_response(),
            UiEvent::ReasoningDiscarded => self.discard_duplicate_reasoning(),
            UiEvent::Usage(usage) => {
                if let Some(input) = usage.input_tokens {
                    self.context_tokens = Some(input);
                }
                self.turn_usage.accumulate(&usage);
            }
            UiEvent::ToolPending {
                id,
                name,
                args,
                scope,
            } => self.pending_tool_in(&id, &name, &args, scope),
            UiEvent::ToolStart {
                id,
                name,
                args,
                scope,
            } => self.start_tool_in(&id, &name, &args, scope),
            UiEvent::ToolResult {
                id,
                name,
                is_error,
                preview,
                ui_detail,
                scope,
            } => self.finish_tool_in(&id, &name, is_error, &preview, ui_detail, scope),
            UiEvent::ToolCancelled { id, name, scope } => {
                self.finish_tool_in(&id, &name, true, "cancelled", None, scope);
                if let Some(entry) = self
                    .entries
                    .iter_mut()
                    .rev()
                    .find(|entry| entry.tool_call_id.as_deref() == Some(&id))
                {
                    entry.tool_status = Some(ToolStatus::Cancelled);
                    entry.touch();
                }
            }
            UiEvent::Approval { info, respond } => {
                self.pending = Some(PendingApproval { info, respond })
            }
            UiEvent::Question { request, respond } => self.open_question(request, respond),
            UiEvent::QuestionClosed { request_id } => self.close_question(&request_id),
            UiEvent::Models(result) => self.models_loaded(result),
            UiEvent::ContextWindow {
                endpoint,
                model,
                window,
            } => {
                if self.endpoint == endpoint && self.model == model {
                    self.context_window = window;
                }
            }
            UiEvent::AuthPrompt { prompt, respond } => self.open_auth_prompt(prompt, respond),
            UiEvent::AuthEvent(event) => self.auth_event(event),
            UiEvent::AuthFinished(result) => self.auth_finished(result),
            UiEvent::LogoutFinished(result) => self.logout_finished(result),
            UiEvent::UpdateProgress(line) => {
                let line = line.trim();
                if !line.is_empty() {
                    self.status = line.to_string();
                }
            }
            UiEvent::UpdateFinished(result) => self.update_finished(result),
            UiEvent::CompactionFinished { result, .. } => self.finish_compaction(result),
            UiEvent::ApprovalClosed { request_id } => {
                if self
                    .pending
                    .as_ref()
                    .is_some_and(|pending| pending.info.request_id == request_id)
                {
                    self.pending = None;
                }
            }
            UiEvent::SubagentProgress(activity) => self.subagent_activity(activity),
            UiEvent::Finished { .. } => {}
        }
    }
}

impl TuiState {
    /// Fold one subagent activity event into the live progress block.
    pub fn subagent_activity(&mut self, activity: hilo_core::tools::types::SubagentActivity) {
        use hilo_core::tools::types::SubagentActivity;
        let Some(state) = self.subagent.as_mut() else {
            return;
        };
        match activity {
            SubagentActivity::Step(_) => {}
            SubagentActivity::ToolFinished { ok, .. } => {
                state.tools += 1;
                if !ok {
                    state.errors += 1;
                }
            }
            SubagentActivity::Text(_) => {}
        }
    }
}
