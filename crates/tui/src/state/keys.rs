//! Key dispatch for modals, pickers, focus, global shortcuts, and the composer.

use super::*;

impl TuiState {
    pub fn take_approval(&mut self, id: &str) -> Option<PendingApproval> {
        if self
            .pending
            .as_ref()
            .is_some_and(|p| p.info.request_id == id)
        {
            self.pending.take()
        } else {
            None
        }
    }
    pub fn handle_key(&mut self, k: KeyEvent) -> Action {
        if self.cancel_armed && k.code != KeyCode::Esc {
            self.cancel_armed = false;
            self.cancel_tool_armed = false;
        }
        if let Some(p) = &self.pending {
            let id = p.info.request_id.clone();
            let d = match k.code {
                KeyCode::Char('y') | KeyCode::Char('Y') | KeyCode::Enter => ApprovalDecision::Allow,
                KeyCode::Char('a') | KeyCode::Char('A') => ApprovalDecision::AlwaysAllow,
                KeyCode::Char('p') | KeyCode::Char('P') => ApprovalDecision::AlwaysAllowPersistent,
                KeyCode::Char('n') | KeyCode::Char('N') | KeyCode::Esc => ApprovalDecision::Reject,
                KeyCode::Char('c') if k.modifiers.contains(KeyModifiers::CONTROL) => {
                    return Action::Interrupt;
                }
                _ => return Action::None,
            };
            return Action::Approval {
                request_id: id,
                decision: d,
            };
        }
        if self.question.is_some() {
            return self.question_key(k);
        }
        if self.search_open {
            return self.search_key(k);
        }
        if self.git_modal.is_some() {
            return match k.code {
                KeyCode::Esc | KeyCode::Char('q') => {
                    self.git_modal = None;
                    Action::None
                }
                KeyCode::Up => {
                    if let Some(modal) = &mut self.git_modal {
                        modal.scroll = modal.scroll.saturating_sub(1);
                    }
                    Action::None
                }
                KeyCode::Down => {
                    if let Some(modal) = &mut self.git_modal {
                        modal.scroll = modal.scroll.saturating_add(1);
                    }
                    Action::None
                }
                KeyCode::PageUp => {
                    if let Some(modal) = &mut self.git_modal {
                        modal.scroll = modal.scroll.saturating_sub(10);
                    }
                    Action::None
                }
                KeyCode::PageDown => {
                    if let Some(modal) = &mut self.git_modal {
                        modal.scroll = modal.scroll.saturating_add(10);
                    }
                    Action::None
                }
                KeyCode::Char('y') if k.modifiers.contains(KeyModifiers::CONTROL) => self
                    .git_modal
                    .as_ref()
                    .map(|modal| Action::Copy(modal.plain_text()))
                    .unwrap_or(Action::None),
                _ => Action::None,
            };
        }
        if let Some(index) = self.diff_entry {
            return match k.code {
                KeyCode::Esc | KeyCode::Char('q') => {
                    self.diff_entry = None;
                    Action::None
                }
                KeyCode::Up => {
                    self.diff_scroll = self.diff_scroll.saturating_sub(1);
                    Action::None
                }
                KeyCode::Down => {
                    self.diff_scroll = self.diff_scroll.saturating_add(1);
                    Action::None
                }
                KeyCode::PageUp => {
                    self.diff_scroll = self.diff_scroll.saturating_sub(10);
                    Action::None
                }
                KeyCode::PageDown => {
                    self.diff_scroll = self.diff_scroll.saturating_add(10);
                    Action::None
                }
                KeyCode::Char('y') if k.modifiers.contains(KeyModifiers::CONTROL) => self
                    .entries
                    .get(index)
                    .and_then(|entry| entry.diff_detail().map(str::to_owned))
                    .map(Action::Copy)
                    .unwrap_or(Action::None),
                _ => Action::None,
            };
        }
        if self.auth_prompt.is_some() {
            return self.auth_prompt_key(k);
        }
        if self.rename.is_some() {
            return self.rename_key(k);
        }
        if self.mcp_open {
            return match k.code {
                KeyCode::Esc => {
                    self.mcp_open = false;
                    Action::None
                }
                KeyCode::Tab | KeyCode::Left | KeyCode::Right => {
                    self.resource_skills_tab = !self.resource_skills_tab;
                    self.resource_filter.clear();
                    self.mcp_selected = 0;
                    Action::None
                }
                KeyCode::Up => {
                    self.mcp_selected = self.mcp_selected.saturating_sub(1);
                    Action::None
                }
                KeyCode::Down => {
                    let count = if self.resource_skills_tab {
                        self.resource_skill_indices().len()
                    } else {
                        self.resource_mcp_indices().len()
                    };
                    self.mcp_selected = self
                        .mcp_selected
                        .saturating_add(1)
                        .min(count.saturating_sub(1));
                    Action::None
                }
                KeyCode::Backspace => {
                    self.resource_filter.pop();
                    self.mcp_selected = 0;
                    Action::None
                }
                KeyCode::Enter if self.resource_skills_tab => {
                    if let Some(index) = self.resource_skill_indices().get(self.mcp_selected)
                        && let Some((name, _)) = self.skill_commands.get(*index).cloned()
                    {
                        self.record_composer_edit(None);
                        self.input = format!("/skills {name} ");
                        self.cursor = self.input.chars().count();
                        self.mcp_open = false;
                        self.palette_dismissed = false;
                    }
                    Action::None
                }
                KeyCode::Enter | KeyCode::Char(' ') if !self.resource_skills_tab => self
                    .resource_mcp_indices()
                    .get(self.mcp_selected)
                    .and_then(|index| self.mcp_items.get(*index))
                    .map(|tool| Action::McpToggle {
                        name: tool.qualified_name.clone(),
                        enabled: !tool.enabled,
                    })
                    .unwrap_or(Action::None),
                KeyCode::Char(character)
                    if !k
                        .modifiers
                        .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
                {
                    self.resource_filter.push(character);
                    self.mcp_selected = 0;
                    Action::None
                }
                _ => Action::None,
            };
        }
        if self.help_open {
            return match k.code {
                KeyCode::Esc | KeyCode::Enter | KeyCode::Char('q') | KeyCode::Char('?') => {
                    self.help_open = false;
                    Action::None
                }
                KeyCode::Up => {
                    self.help_scroll = self.help_scroll.saturating_sub(1);
                    Action::None
                }
                KeyCode::Down => {
                    self.help_scroll = self.help_scroll.saturating_add(1);
                    Action::None
                }
                KeyCode::PageUp => {
                    self.help_scroll = self.help_scroll.saturating_sub(7);
                    Action::None
                }
                KeyCode::PageDown => {
                    self.help_scroll = self.help_scroll.saturating_add(7);
                    Action::None
                }
                _ => Action::None,
            };
        }
        if self.status_open {
            return match k.code {
                KeyCode::Esc | KeyCode::Enter | KeyCode::Char('q') => {
                    self.status_open = false;
                    Action::None
                }
                KeyCode::Up => {
                    self.status_scroll = self.status_scroll.saturating_sub(1);
                    Action::None
                }
                KeyCode::Down => {
                    self.status_scroll = self.status_scroll.saturating_add(1);
                    Action::None
                }
                KeyCode::PageUp => {
                    self.status_scroll = self.status_scroll.saturating_sub(8);
                    Action::None
                }
                KeyCode::PageDown => {
                    self.status_scroll = self.status_scroll.saturating_add(8);
                    Action::None
                }
                _ => Action::None,
            };
        }
        if self.trace_open {
            return self.trace_key(k);
        }
        if self.tasks_open {
            return self.tasks_key(k);
        }
        if self.permissions_modal.is_some() {
            return self.permissions_key(k);
        }
        // The settings modal owns plain keys before composer history/transcript
        // navigation. Ctrl combinations still fall through so global shortcuts
        // (Ctrl+C/L) and the settings save/clear shortcuts keep working.
        if self.settings.open && !k.modifiers.contains(KeyModifiers::CONTROL) {
            return self.settings_key(k);
        }
        if self.session_picker_open {
            if let Some(id) = self.session_delete_confirm.clone() {
                return match k.code {
                    KeyCode::Char('y') | KeyCode::Char('Y') | KeyCode::Enter => {
                        self.session_delete_confirm = None;
                        Action::DeleteSession(id)
                    }
                    KeyCode::Esc | KeyCode::Char('n') | KeyCode::Char('N') => {
                        self.session_delete_confirm = None;
                        Action::None
                    }
                    _ => Action::None,
                };
            }
            if self.session_picker_filtering {
                return match k.code {
                    KeyCode::Esc | KeyCode::Enter => {
                        self.session_picker_filtering = false;
                        self.clamp_session_picker_selection();
                        Action::None
                    }
                    KeyCode::Up => {
                        self.session_picker_selected =
                            self.session_picker_selected.saturating_sub(1);
                        Action::None
                    }
                    KeyCode::Down => {
                        let count = self.session_picker_len();
                        self.session_picker_selected =
                            (self.session_picker_selected + 1).min(count.saturating_sub(1));
                        Action::None
                    }
                    KeyCode::Backspace => {
                        self.session_filter.pop();
                        self.session_picker_selected = 0;
                        Action::None
                    }
                    KeyCode::Char('u') | KeyCode::Char('U')
                        if k.modifiers.contains(KeyModifiers::CONTROL) =>
                    {
                        self.session_filter.clear();
                        self.session_picker_selected = 0;
                        Action::None
                    }
                    KeyCode::Char(character)
                        if !k
                            .modifiers
                            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
                    {
                        self.session_filter.push(character);
                        self.session_picker_selected = 0;
                        Action::None
                    }
                    _ => Action::None,
                };
            }
            let matches: Vec<SessionMeta> =
                self.session_picker_matches().into_iter().cloned().collect();
            return match k.code {
                KeyCode::Esc => {
                    self.session_picker_open = false;
                    self.session_picker_filtering = false;
                    self.session_delete_confirm = None;
                    Action::None
                }
                KeyCode::Char('/') | KeyCode::Char('f') => {
                    self.session_picker_filtering = true;
                    Action::None
                }
                KeyCode::Char('u') | KeyCode::Char('U')
                    if k.modifiers.contains(KeyModifiers::CONTROL) =>
                {
                    self.session_filter.clear();
                    self.session_picker_selected = 0;
                    Action::None
                }
                KeyCode::Up => {
                    self.session_picker_selected = self.session_picker_selected.saturating_sub(1);
                    Action::None
                }
                KeyCode::Down => {
                    self.session_picker_selected =
                        (self.session_picker_selected + 1).min(matches.len().saturating_sub(1));
                    Action::None
                }
                KeyCode::Home => {
                    self.session_picker_selected = 0;
                    Action::None
                }
                KeyCode::End => {
                    self.session_picker_selected = matches.len().saturating_sub(1);
                    Action::None
                }
                KeyCode::PageUp => {
                    self.session_picker_selected = self.session_picker_selected.saturating_sub(8);
                    Action::None
                }
                KeyCode::PageDown => {
                    self.session_picker_selected =
                        (self.session_picker_selected + 8).min(matches.len().saturating_sub(1));
                    Action::None
                }
                KeyCode::Char('d') | KeyCode::Delete => {
                    if let Some(meta) = matches.get(self.session_picker_selected) {
                        if meta.id.starts_with(&self.session_id) {
                            self.status =
                                "cannot delete the active session; switch sessions first".into();
                        } else {
                            self.session_delete_confirm = Some(meta.id.clone());
                        }
                    }
                    Action::None
                }
                KeyCode::Char('r') => {
                    if let Some(meta) = matches.get(self.session_picker_selected).cloned() {
                        self.open_rename(meta.title.clone());
                        self.rename_target = Some(meta.id);
                    }
                    Action::None
                }
                KeyCode::Enter => {
                    let selected = matches
                        .get(self.session_picker_selected)
                        .map(|meta| meta.id.clone());
                    self.session_picker_open = false;
                    self.session_picker_filtering = false;
                    self.session_delete_confirm = None;
                    selected.map(Action::ResumeSession).unwrap_or(Action::None)
                }
                _ => Action::None,
            };
        }
        if self.model_picker_open {
            return match k.code {
                KeyCode::Esc => {
                    self.model_picker_open = false;
                    Action::None
                }
                KeyCode::Up => {
                    self.model_picker_selected = self.model_picker_selected.saturating_sub(1);
                    Action::None
                }
                KeyCode::Down => {
                    self.model_picker_selected =
                        (self.model_picker_selected + 1).min(self.models.len().saturating_sub(1));
                    Action::None
                }
                // Cycle the endpoint whose models are listed, reloading on change.
                KeyCode::Tab | KeyCode::Right | KeyCode::Left => {
                    let delta = if k.code == KeyCode::Left { -1 } else { 1 };
                    let count = self.endpoints.len();
                    if count > 1 {
                        let current = self
                            .endpoints
                            .iter()
                            .position(|endpoint| endpoint.name == self.model_picker_endpoint_name())
                            .unwrap_or(0);
                        let next = (current as isize + delta).rem_euclid(count as isize) as usize;
                        if let Some(endpoint) = self.endpoints.get(next).cloned() {
                            self.model_picker_endpoint_selected = next;
                            self.select_model_picker_endpoint(&endpoint.name);
                            return Action::LoadModels(endpoint.name);
                        }
                    }
                    Action::None
                }
                KeyCode::Enter => {
                    let endpoint = self.model_picker_endpoint_name();
                    let model = self.models.get(self.model_picker_selected).cloned();
                    self.model_picker_open = false;
                    match model {
                        Some(model) => {
                            if endpoint == self.endpoint {
                                Action::SelectModel(model)
                            } else {
                                // Switching endpoint picks its configured model, then
                                // reopens the picker on that endpoint.
                                Action::SwitchModel(endpoint)
                            }
                        }
                        None => Action::None,
                    }
                }
                _ => Action::None,
            };
        }
        if self.fork_picker_open {
            return match k.code {
                KeyCode::Esc => {
                    self.fork_picker_open = false;
                    Action::None
                }
                KeyCode::Up => {
                    self.fork_picker_selected = self.fork_picker_selected.saturating_sub(1);
                    Action::None
                }
                KeyCode::Down => {
                    self.fork_picker_selected = (self.fork_picker_selected + 1)
                        .min(self.fork_picker_entries.len().saturating_sub(1));
                    Action::None
                }
                KeyCode::PageUp => {
                    self.fork_picker_selected = self.fork_picker_selected.saturating_sub(7);
                    Action::None
                }
                KeyCode::PageDown => {
                    self.fork_picker_selected = (self.fork_picker_selected + 7)
                        .min(self.fork_picker_entries.len().saturating_sub(1));
                    Action::None
                }
                KeyCode::Enter => {
                    self.fork_picker_open = false;
                    self.fork_picker_entries
                        .get(self.fork_picker_selected)
                        .map(|entry| Action::ForkSessionAt {
                            entry_index: entry.entry_index,
                            title: None,
                        })
                        .unwrap_or(Action::None)
                }
                _ => Action::None,
            };
        }
        if let Some(binding) =
            crate::tui::keymap::action_for_key(k, &self.settings.values.keybindings)
        {
            use crate::tui::keymap::BindingAction;
            match binding {
                BindingAction::Search => {
                    self.open_search();
                    return Action::None;
                }
                BindingAction::CopyCodeBlock => return self.copy_code_block_command(None),
                BindingAction::ToggleReasoning => {
                    self.toggle_reasoning();
                    return Action::None;
                }
                BindingAction::CopyLatest if !self.transcript_focus => {
                    return self.copy_command(None);
                }
                _ => {}
            }
        }
        if self.transcript_focus {
            let rows: Vec<usize> = self
                .entries
                .iter()
                .enumerate()
                .filter_map(|(i, e)| {
                    let focusable = matches!(e.speaker, Speaker::Tool)
                        || (self.show_reasoning && matches!(e.speaker, Speaker::Reasoning));
                    focusable.then_some(i)
                })
                .collect();
            if !rows.is_empty() {
                let current = rows
                    .iter()
                    .position(|i| *i == self.focused_entry)
                    .unwrap_or(0);
                match k.code {
                    _ if crate::tui::keymap::matches_action(
                        k,
                        crate::tui::keymap::BindingAction::CopyLatest,
                        &self.settings.values.keybindings,
                    ) =>
                    {
                        if let Some(text) = self.selected_text() {
                            return Action::Copy(text);
                        }
                        let text = self.entries[self.focused_entry].text.clone();
                        if text.trim().is_empty() {
                            self.status = "selected entry has no text".into();
                            return Action::None;
                        } else {
                            return Action::Copy(text);
                        }
                    }
                    KeyCode::Up => self.focused_entry = rows[current.saturating_sub(1)],
                    KeyCode::Down => self.focused_entry = rows[(current + 1).min(rows.len() - 1)],
                    KeyCode::Enter | KeyCode::Char(' ') => {
                        let entry = &mut self.entries[self.focused_entry];
                        entry.expanded = !entry.expanded;
                        entry.touch();
                    }
                    KeyCode::Char('d') | KeyCode::Char('D') => {
                        if self.entries[self.focused_entry].diff_detail().is_some() {
                            self.diff_entry = Some(self.focused_entry);
                            self.diff_scroll = 0;
                        } else {
                            self.status = "focused tool has no diff".into();
                        }
                    }
                    KeyCode::Char('r') | KeyCode::Char('R') => {
                        let entry = &self.entries[self.focused_entry];
                        if entry.tool_status().is_active() {
                            self.status = "wait for the tool to finish before retrying".into();
                        } else if !entry.tool_status().is_retryable() {
                            self.status =
                                "only failed or cancelled bash commands can be retried".into();
                        } else if let Some(command) = entry.tool_command.clone() {
                            self.record_composer_edit(None);
                            self.input = command;
                            self.cursor = self.input.chars().count();
                            self.paste_chunks.clear();
                            self.transcript_focus = false;
                            self.palette_dismissed = true;
                            self.status =
                                "loaded bash command into composer · press Enter to retry".into();
                            return Action::None;
                        } else {
                            self.status = "focused tool has no retryable bash command".into();
                        }
                    }
                    KeyCode::Esc => self.transcript_focus = false,
                    _ => self.transcript_focus = false,
                }
                if self.transcript_focus || matches!(k.code, KeyCode::Esc) {
                    return Action::None;
                }
            }
        }
        self.handle_global_key(k)
    }
}
