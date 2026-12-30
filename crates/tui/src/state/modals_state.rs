//! Permission and task modal state handlers.

use super::*;

impl TuiState {
    pub fn open_permissions_modal(&mut self, grants: Vec<(String, Risk)>) {
        self.open_permissions_modal_with_rules(grants, Vec::new());
    }

    pub fn open_permissions_modal_with_rules(
        &mut self,
        grants: Vec<(String, Risk)>,
        rules: Vec<(String, Risk)>,
    ) {
        self.permissions_modal = Some(PermissionsModal {
            selected: 0,
            grants,
            rules,
            status: None,
        });
        self.palette_dismissed = true;
        self.cancel_armed = false;
        self.cancel_tool_armed = false;
    }

    pub fn refresh_permission_grants(&mut self, grants: Vec<(String, Risk)>) {
        if let Some(modal) = &mut self.permissions_modal {
            modal.sync_grants(grants);
        }
    }

    pub fn refresh_permission_state(
        &mut self,
        grants: Vec<(String, Risk)>,
        rules: Vec<(String, Risk)>,
    ) {
        if let Some(modal) = &mut self.permissions_modal {
            modal.sync_state(grants, rules);
        }
    }

    /// Refresh background subagent snapshots and return tasks that finished
    /// since the previous sync so the caller can surface their results.
    pub fn sync_tasks(&mut self, tasks: Vec<SubagentTaskSummary>) -> Vec<SubagentTaskSummary> {
        let mut newly_finished = Vec::new();
        for task in &tasks {
            if task.status.is_running() {
                continue;
            }
            let previous = self.tasks.iter().find(|old| old.id == task.id);
            if previous.is_none() || previous.is_some_and(|old| old.status.is_running()) {
                newly_finished.push(task.clone());
            }
        }
        self.tasks = tasks;
        self.tasks_selected = self.tasks_selected.min(self.tasks.len().saturating_sub(1));
        newly_finished
    }

    pub(super) fn tasks_key(&mut self, k: KeyEvent) -> Action {
        let count = self.tasks.len();
        let selected = self.tasks.get(self.tasks_selected).cloned();
        match k.code {
            KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char('Q') => {
                self.tasks_open = false;
                Action::None
            }
            KeyCode::Up => {
                self.tasks_selected = self.tasks_selected.saturating_sub(1);
                Action::None
            }
            KeyCode::Down => {
                if count > 0 {
                    self.tasks_selected = (self.tasks_selected + 1).min(count - 1);
                }
                Action::None
            }
            KeyCode::Enter | KeyCode::Delete | KeyCode::Char('x') | KeyCode::Char('X') => {
                match selected {
                    Some(task) if task.status.is_running() => Action::CancelSubagentTask(task.id),
                    Some(task) => {
                        self.status = format!("task {} is {}", task.id, task.status.label());
                        Action::None
                    }
                    None => Action::None,
                }
            }
            KeyCode::Char('c') => {
                if self.tasks.iter().any(|task| !task.status.is_running()) {
                    Action::ClearFinishedTasks
                } else {
                    self.status = "no finished tasks to clear".into();
                    Action::None
                }
            }
            _ => Action::None,
        }
    }

    pub(super) fn permissions_key(&mut self, k: KeyEvent) -> Action {
        let Some(modal) = self.permissions_modal.as_ref() else {
            return Action::None;
        };
        let selected = modal.selected;
        let row_count = modal.row_count();
        let grants_empty = modal.grants.is_empty();
        let rules_empty = modal.rules.is_empty();
        let selected_grant = modal.selected_grant();
        let selected_rule = modal.selected_rule();
        match k.code {
            KeyCode::Esc | KeyCode::Char('q') => {
                self.permissions_modal = None;
                Action::None
            }
            KeyCode::Up => {
                if let Some(modal) = &mut self.permissions_modal {
                    modal.select(selected.saturating_sub(1));
                }
                Action::None
            }
            KeyCode::Down => {
                if let Some(modal) = &mut self.permissions_modal {
                    modal.select((selected + 1).min(row_count.saturating_sub(1)));
                }
                Action::None
            }
            KeyCode::Enter | KeyCode::Char(' ') => {
                if selected < PermissionsModal::POLICY_ROWS {
                    if let Some(modal) = &self.permissions_modal {
                        modal.toggle_policy(&mut self.settings.values, selected);
                    }
                    if let Some(modal) = &mut self.permissions_modal {
                        modal.status = Some("saving permission policy…".into());
                    }
                    Action::SaveSettings(self.settings.values.clone())
                } else if let Some((tool, risk)) = selected_rule {
                    Action::RevokePersistentRule { tool, risk }
                } else {
                    selected_grant.map_or(Action::None, |(tool, risk)| {
                        Action::RevokePermissionGrant { tool, risk }
                    })
                }
            }
            KeyCode::Delete | KeyCode::Char('x') | KeyCode::Char('X') => {
                if let Some((tool, risk)) = selected_rule {
                    Action::RevokePersistentRule { tool, risk }
                } else {
                    selected_grant.map_or(Action::None, |(tool, risk)| {
                        Action::RevokePermissionGrant { tool, risk }
                    })
                }
            }
            KeyCode::Char('c') => {
                if grants_empty {
                    if let Some(modal) = &mut self.permissions_modal {
                        modal.status = Some("no session grants to clear".into());
                    }
                    Action::None
                } else {
                    Action::ClearPermissionGrants
                }
            }
            KeyCode::Char('C') => {
                if rules_empty {
                    if let Some(modal) = &mut self.permissions_modal {
                        modal.status = Some("no persistent rules to clear".into());
                    }
                    Action::None
                } else {
                    Action::ClearPersistentRules
                }
            }
            _ => Action::None,
        }
    }
}

impl TuiState {
    pub(super) const TRACE_LINE_CAP: usize = 2000;

    /// Append a live trace record, keeping only the newest lines in memory.
    pub fn push_trace_record(&mut self, record: hilo_core::trace::TraceRecord) {
        if self.trace_lines.len() >= Self::TRACE_LINE_CAP {
            let excess = self.trace_lines.len() + 1 - Self::TRACE_LINE_CAP;
            self.trace_lines.drain(..excess);
            if self.trace_scroll > 0 {
                self.trace_scroll = self.trace_scroll.saturating_sub(excess);
            }
        }
        self.trace_lines.push(record);
        if self.trace_follow {
            self.trace_scroll = 0;
        }
    }

    pub(super) fn trace_key(&mut self, k: KeyEvent) -> Action {
        let max_scroll = self.trace_lines.len().saturating_sub(1);
        match k.code {
            KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char('Q') => {
                self.trace_open = false;
                self.trace_follow = true;
                self.trace_scroll = 0;
            }
            KeyCode::Up => {
                self.trace_follow = false;
                self.trace_scroll = (self.trace_scroll + 1).min(max_scroll);
            }
            KeyCode::Down => {
                self.trace_scroll = self.trace_scroll.saturating_sub(1);
                if self.trace_scroll == 0 {
                    self.trace_follow = true;
                }
            }
            KeyCode::PageUp => {
                self.trace_follow = false;
                self.trace_scroll = (self.trace_scroll + 10).min(max_scroll);
            }
            KeyCode::PageDown => {
                self.trace_scroll = self.trace_scroll.saturating_sub(10);
                if self.trace_scroll == 0 {
                    self.trace_follow = true;
                }
            }
            KeyCode::End | KeyCode::Char('f') | KeyCode::Char('F') => {
                self.trace_follow = true;
                self.trace_scroll = 0;
            }
            KeyCode::Char('c') | KeyCode::Char('C') => {
                self.trace_lines.clear();
                self.trace_scroll = 0;
                self.trace_follow = true;
            }
            _ => {}
        }
        Action::None
    }
}
