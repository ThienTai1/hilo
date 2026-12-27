//! Git and permissions modal presentation state.

use super::*;

/// Snapshot shown by the `/git` modal. Built from read-only Git probes and
/// presentation-only tool diffs; it is never sent to the model.
#[derive(Debug, Clone, Default)]
pub struct GitModal {
    pub status: Option<hilo_core::project::git::GitStatus>,
    pub diff: String,
    pub agent_files: Vec<String>,
    pub scroll: usize,
}

impl GitModal {
    pub fn plain_text(&self) -> String {
        let mut text = String::new();
        match &self.status {
            None => text.push_str("Not a git repository (or git is unavailable)."),
            Some(status) if !status.dirty => text.push_str("Working tree clean."),
            Some(status) => {
                text.push_str(&format!("Git status: {}\n", status.summary()));
                if !self.agent_files.is_empty() {
                    text.push_str("Agent-edited files this session:\n");
                    for path in &self.agent_files {
                        text.push_str(&format!("  {path}\n"));
                    }
                }
                text.push_str("Changed files:\n");
                for file in &status.files {
                    text.push_str(&format!("  {}  {}\n", file.status, file.path));
                    if let Some(original) = &file.original_path {
                        text.push_str(&format!("       (from {original})\n"));
                    }
                }
            }
        }
        if !self.diff.trim().is_empty() {
            text.push_str("\nDiff:\n");
            text.push_str(&self.diff);
        }
        text
    }
}

/// Presentation state for the `/permissions` modal. Policy values live in
/// `settings.values`; grants are a read-only snapshot owned by Agent Core.
#[derive(Debug, Clone, Default)]
pub struct PermissionsModal {
    pub selected: usize,
    pub grants: Vec<(String, Risk)>,
    pub rules: Vec<(String, Risk)>,
    pub status: Option<String>,
}

impl PermissionsModal {
    pub const POLICY_ROWS: usize = 4;
    pub const POLICY_LABELS: [&'static str; 4] = [
        "allow repository reads",
        "allow repository writes",
        "auto-approve shell commands",
        "auto-approve destructive commands",
    ];

    pub fn row_count(&self) -> usize {
        Self::POLICY_ROWS + self.grants.len() + self.rules.len()
    }

    pub fn selected_grant(&self) -> Option<(String, Risk)> {
        if self.selected < Self::POLICY_ROWS {
            return None;
        }
        self.grants.get(self.selected - Self::POLICY_ROWS).cloned()
    }

    pub fn selected_rule(&self) -> Option<(String, Risk)> {
        let start = Self::POLICY_ROWS + self.grants.len();
        if self.selected < start {
            return None;
        }
        self.rules.get(self.selected - start).cloned()
    }

    pub fn is_policy_row(&self, index: usize) -> bool {
        index < Self::POLICY_ROWS
    }

    pub fn policy_value(&self, settings: &EditableSettings, index: usize) -> bool {
        match index {
            0 => settings.allow_repo_reads,
            1 => settings.allow_repo_writes,
            2 => settings.auto_approve_shell,
            3 => settings.auto_approve_destructive,
            _ => false,
        }
    }

    pub fn toggle_policy(&self, settings: &mut EditableSettings, index: usize) {
        match index {
            0 => settings.allow_repo_reads = !settings.allow_repo_reads,
            1 => settings.allow_repo_writes = !settings.allow_repo_writes,
            2 => settings.auto_approve_shell = !settings.auto_approve_shell,
            3 => settings.auto_approve_destructive = !settings.auto_approve_destructive,
            _ => {}
        }
    }

    pub fn select(&mut self, index: usize) {
        self.selected = index.min(self.row_count().saturating_sub(1));
        self.status = None;
    }

    pub fn sync_grants(&mut self, grants: Vec<(String, Risk)>) {
        self.sync_state(grants, self.rules.clone());
    }

    pub fn sync_state(&mut self, grants: Vec<(String, Risk)>, rules: Vec<(String, Risk)>) {
        self.grants = grants;
        self.rules = rules;
        self.selected = self.selected.min(self.row_count().saturating_sub(1));
    }
}

pub(crate) fn risk_label(risk: Risk) -> &'static str {
    match risk {
        Risk::ReadOnly => "read-only",
        Risk::RepositoryWrite => "repository write",
        Risk::Shell => "shell",
        Risk::Destructive => "destructive",
        Risk::External => "external",
    }
}
