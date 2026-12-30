//! Session initialization, configuration, and pickers.

use super::*;

impl TuiState {
    pub fn from_session(s: &Session) -> Self {
        let mut x = Self {
            entries: vec![],
            transcript_cache: RefCell::new(
                crate::tui::components::transcript::TranscriptCache::default(),
            ),
            streaming: String::new(),
            reasoning: String::new(),
            input: String::new(),
            cursor: 0,
            paste_chunks: Vec::new(),
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            last_composer_edit: None,
            running: false,
            pending: None,
            question: None,
            scroll_from_bottom: 0,
            tick: 0,
            status: "ready".into(),
            project: s.meta.project_dir.display().to_string(),
            endpoint: s.meta.endpoint.clone(),
            model: s.meta.model.clone(),
            session_id: s.meta.id.chars().take(8).collect(),
            session_title: s.meta.title.clone(),
            sessions: Vec::new(),
            session_search_snippets: HashMap::new(),
            session_search_query: None,
            session_picker_open: false,
            session_picker_selected: 0,
            session_filter: String::new(),
            session_picker_filtering: false,
            rename_target: None,
            session_delete_confirm: None,
            fork_picker_open: false,
            fork_picker_selected: 0,
            fork_picker_entries: Vec::new(),
            help_open: false,
            mcp_open: false,
            mcp_items: Vec::new(),
            mcp_selected: 0,
            resource_skills_tab: false,
            resource_filter: String::new(),
            help_scroll: 0,
            status_open: false,
            status_scroll: 0,
            trace_open: false,
            trace_lines: Vec::new(),
            trace_follow: true,
            trace_scroll: 0,
            tasks_open: false,
            tasks: Vec::new(),
            tasks_selected: 0,
            settings: SettingsState::new(EditableSettings::default()),
            endpoints: Vec::new(),
            palette_selected: 0,
            palette_dismissed: false,
            show_reasoning: false,
            model_picker_open: false,
            model_picker_selected: 0,
            model_picker_endpoint: None,
            model_picker_endpoint_selected: 0,
            project_branch: None,
            context_files: Vec::new(),
            project_files: Vec::new(),
            skill_commands: Vec::new(),
            selected_entries: None,
            mouse_selection_anchor: None,
            mouse_selection_moved: false,
            diff_entry: None,
            diff_scroll: 0,
            git_status: None,
            agent_files: Vec::new(),
            git_modal: None,
            permissions_modal: None,
            models: Vec::new(),
            models_loading: false,
            models_error: None,
            auth_prompt: None,
            auth_busy: false,
            update_busy: false,
            rename: None,
            focused_entry: 0,
            transcript_focus: false,
            cancel_armed: false,
            cancel_tool_armed: false,
            pending_steering: Vec::new(),
            prompt_queue: Vec::new(),
            prompt_history: Vec::new(),
            history_index: None,
            history_draft: String::new(),
            search_open: false,
            search_query: String::new(),
            search_matches: Vec::new(),
            search_match_index: 0,
            scroll_to_entry: None,
            context_tokens: None,
            context_window: None,
            turn_usage: TokenUsage::default(),
            turn_started: None,
            turn_elapsed: None,
            turn_tool_calls: 0,
            session_metrics: s.meta.metrics.clone(),
            subagent: None,
        };
        let mut tool_commands = std::collections::HashMap::new();
        let mut tool_args = std::collections::HashMap::new();
        for entry in &s.entries {
            if let EntryKind::Assistant { tool_calls, .. } = &entry.kind {
                for call in tool_calls {
                    if call.name == "bash"
                        && let Some(command) = call
                            .arguments
                            .get("command")
                            .and_then(serde_json::Value::as_str)
                    {
                        tool_commands.insert(call.id.clone(), command.to_string());
                    }
                    if let Some(args) = restored_header_args(&call.name, &call.arguments) {
                        tool_args.insert(call.id.clone(), args);
                    }
                }
            }
        }
        for (index, e) in s.entries.iter().enumerate() {
            match &e.kind {
                EntryKind::User { content } => {
                    x.entries.push(TranscriptEntry::new(Speaker::User, content))
                }
                EntryKind::Assistant { content, .. } if !content.trim().is_empty() => x
                    .entries
                    .push(TranscriptEntry::new(Speaker::Assistant, content)),
                EntryKind::Reasoning { content }
                    if !content.trim().is_empty()
                        && !s.entries.get(index + 1).is_some_and(|next| {
                            matches!(
                                &next.kind,
                                EntryKind::Assistant { content: answer, .. }
                                    if !answer.trim().is_empty() && answer.trim() == content.trim()
                            )
                        }) =>
                {
                    x.entries
                        .push(TranscriptEntry::new(Speaker::Reasoning, content))
                }
                EntryKind::ToolResult {
                    tool_call_id,
                    tool_name,
                    content,
                    is_error,
                    ..
                } => {
                    // Restored bash cards keep their output so expanding the
                    // card still shows the command result.
                    let detail = if tool_name == "bash" {
                        content.clone()
                    } else {
                        preview(content)
                    };
                    let header = match tool_args.get(tool_call_id) {
                        Some(args) => format!("{tool_name}  {args}"),
                        None => tool_name.clone(),
                    };
                    let mut t = TranscriptEntry::new(Speaker::Tool, format!("{header}\n{detail}"));
                    // Restored bash cards keep their full output so expanding
                    // the card still shows the command result.
                    let cancelled = *is_error
                        && (content.trim() == "cancelled"
                            || content
                                .trim_start()
                                .starts_with("tool call cancelled by user"));
                    t.tool_status = Some(if cancelled {
                        ToolStatus::Cancelled
                    } else if *is_error {
                        ToolStatus::Failed
                    } else {
                        ToolStatus::Done
                    });
                    t.tool_payload = tool_payload_for(tool_name, None, &detail);
                    t.tool_call_id = Some(tool_call_id.clone());
                    t.tool_command = tool_commands.get(tool_call_id).cloned();
                    x.entries.push(t)
                }
                EntryKind::Note { content } => x
                    .entries
                    .push(TranscriptEntry::new(Speaker::System, content)),
                _ => {}
            }
        }
        for prompt in &s.meta.prompt_history {
            x.record_prompt_history(prompt);
        }
        if x.prompt_history.is_empty() {
            for entry in &s.entries {
                if let EntryKind::User { content } = &entry.kind {
                    x.record_prompt_history(content);
                }
            }
        }
        x
    }
    pub fn configure(
        &mut self,
        endpoints: Vec<hilo_core::app::EndpointSummary>,
        settings: EditableSettings,
    ) {
        self.show_reasoning = settings.show_reasoning;
        self.endpoints = endpoints;
        self.settings = SettingsState::new(settings);
        self.sync_context_window();
    }

    /// Refresh the context-window hint from the active endpoint. Model or
    /// endpoint switches call this; sessions started before endpoints are
    /// configured simply show token counts without a percentage.
    pub fn sync_context_window(&mut self) {
        self.context_window = self
            .endpoints
            .iter()
            .find(|endpoint| endpoint.name == self.endpoint)
            .and_then(|endpoint| endpoint.context_window);
    }
    pub fn configure_context(&mut self, branch: Option<String>, files: Vec<String>) {
        self.project_branch = branch;
        self.context_files = files;
    }

    /// Replace the discovered instruction-file and skill lists after a
    /// `/reload`. Unsaved composer input and open pickers keep their state.
    pub fn apply_resources(&mut self, resources: &hilo_core::resources::ProjectResources) {
        self.context_files = resources
            .sources
            .iter()
            .filter_map(|path| path.file_name()?.to_str().map(str::to_owned))
            .collect();
        self.skill_commands = resources
            .skills
            .iter()
            .map(|skill| (skill.name.clone(), skill.description.clone()))
            .collect();
    }
    /// Populate and open the session picker from a fresh session listing.
    pub fn open_session_picker(&mut self, sessions: Vec<SessionMeta>) {
        self.session_search_snippets.clear();
        self.session_search_query = None;
        self.session_picker_selected = sessions
            .iter()
            .position(|meta| meta.id.starts_with(&self.session_id))
            .unwrap_or(0);
        self.sessions = sessions;
        self.session_picker_open = true;
        self.session_picker_selected = self
            .sessions
            .iter()
            .position(|meta| meta.id.starts_with(&self.session_id))
            .unwrap_or(0);
        self.session_filter.clear();
        self.session_picker_filtering = false;
        self.session_delete_confirm = None;
        self.palette_dismissed = true;
    }

    /// Open the picker with full-text search hits and their excerpts.
    pub fn open_session_search(&mut self, hits: Vec<SessionSearchHit>, query: &str) {
        self.session_search_snippets = hits
            .iter()
            .map(|hit| (hit.meta.id.clone(), hit.snippet.clone()))
            .collect();
        self.session_search_query = Some(query.trim().to_string());
        let sessions: Vec<SessionMeta> = hits.into_iter().map(|hit| hit.meta).collect();
        self.session_picker_selected = 0;
        self.sessions = sessions;
        self.session_picker_open = true;
        self.session_filter.clear();
        self.session_picker_filtering = false;
        self.session_delete_confirm = None;
        self.palette_dismissed = true;
    }

    /// Saved sessions matching the current picker filter, preserving the
    /// store's newest-first ordering. Matching is case-insensitive across
    /// title, id, endpoint, and model.
    pub fn session_picker_matches(&self) -> Vec<&SessionMeta> {
        let needle = self.session_filter.trim().to_lowercase();
        if needle.is_empty() {
            return self.sessions.iter().collect();
        }
        self.sessions
            .iter()
            .filter(|meta| {
                let title = meta.title.as_deref().unwrap_or_default().to_lowercase();
                title.contains(&needle)
                    || meta.id.to_lowercase().contains(&needle)
                    || meta.endpoint.to_lowercase().contains(&needle)
                    || meta.model.to_lowercase().contains(&needle)
            })
            .collect()
    }

    pub fn session_picker_len(&self) -> usize {
        self.session_picker_matches().len()
    }

    /// Clamp the picker cursor to the currently filtered result set.
    pub(super) fn clamp_session_picker_selection(&mut self) {
        let count = self.session_picker_len();
        self.session_picker_selected = self.session_picker_selected.min(count.saturating_sub(1));
    }

    /// Open the fork-point picker with the latest message preselected.
    pub fn open_fork_picker(&mut self, entries: Vec<ForkEntry>) {
        self.fork_picker_selected = entries.len().saturating_sub(1);
        self.fork_picker_entries = entries;
        self.fork_picker_open = true;
        self.palette_dismissed = true;
    }

    /// Refresh an open session picker after deleting an entry.
    pub fn reload_session_picker(&mut self, sessions: Vec<SessionMeta>) {
        self.sessions = sessions;
        self.session_search_snippets.clear();
        self.session_search_query = None;
        self.session_delete_confirm = None;
        if self.sessions.is_empty() {
            self.session_picker_selected = 0;
            self.session_picker_open = false;
            self.session_picker_filtering = false;
            self.session_filter.clear();
        } else {
            self.clamp_session_picker_selection();
        }
    }

    pub fn models_loaded(&mut self, result: hilo_core::Result<Vec<String>>) {
        self.models_loading = false;
        match result {
            Ok(models) => {
                self.models = models;
                self.models_error = None;
            }
            Err(error) => {
                let message = error.to_string();
                self.models_error = Some(message.clone());
                // Surface the failure outside the modal too, so a failed model
                // list (missing key, unreachable server) is still visible
                // after the picker closes or if it is not focused.
                self.status = format!(
                    "model list unavailable for '{}': {message}",
                    self.model_picker_endpoint_name()
                );
            }
        }
        self.model_picker_selected = self
            .models
            .iter()
            .position(|model| model == &self.model)
            .unwrap_or(0);
    }

    /// Open the `/model` picker on the active endpoint's model list and select
    /// the active endpoint in the endpoint column.
    pub fn open_model_picker(&mut self) {
        self.model_picker_endpoint = None;
        self.model_picker_endpoint_selected = self
            .endpoints
            .iter()
            .position(|endpoint| endpoint.name == self.endpoint)
            .unwrap_or(0);
        self.model_picker_open = true;
        self.models_loading = true;
        self.models_error = None;
        self.model_picker_selected = 0;
    }

    /// Endpoint whose models the picker is showing right now.
    pub fn model_picker_endpoint_name(&self) -> String {
        self.model_picker_endpoint
            .clone()
            .unwrap_or_else(|| self.endpoint.clone())
    }

    /// Point the picker's model column at another endpoint and return the
    /// endpoint name to load models for.
    pub fn select_model_picker_endpoint(&mut self, name: &str) {
        self.model_picker_endpoint = Some(name.to_string());
        self.model_picker_selected = 0;
        self.models.clear();
        self.models_error = None;
        self.models_loading = true;
    }

    pub fn endpoint_provider(&self) -> Option<&str> {
        self.endpoints
            .iter()
            .find(|endpoint| endpoint.name == self.endpoint)
            .map(|endpoint| endpoint.provider.as_str())
    }
}

/// Keep only the arguments the card header needs when restoring a session, so
/// resumed `bash`/`edit`/`write` rows still show their command or path without
/// retaining large payloads such as written file contents.
fn restored_header_args(name: &str, arguments: &serde_json::Value) -> Option<String> {
    let keys: &[&str] = match name {
        "bash" => &["command"],
        "edit" | "write" | "read" => &["path"],
        "web_search" => &["query"],
        "web_fetch" => &["url"],
        "execute" => &["code"],
        _ => return None,
    };
    let mut map = serde_json::Map::new();
    for key in keys {
        if let Some(value) = arguments.get(*key) {
            map.insert((*key).to_string(), value.clone());
        }
    }
    if map.is_empty() {
        None
    } else {
        Some(serde_json::Value::Object(map).to_string())
    }
}
