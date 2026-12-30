//! Transcript selection and filtered resource indices.

use super::*;

impl TuiState {
    pub fn selected_text(&self) -> Option<String> {
        let (start, end) = self.selected_entries?;
        let text = self
            .entries
            .get(start..=end)?
            .iter()
            .filter(|entry| !entry.text.trim().is_empty())
            .map(|entry| entry.text.as_str())
            .collect::<Vec<_>>()
            .join("\n\n");
        (!text.is_empty()).then_some(text)
    }

    pub fn is_entry_selected(&self, index: usize) -> bool {
        self.selected_entries
            .is_some_and(|(start, end)| (start..=end).contains(&index))
    }

    pub fn transcript_mouse_active(&self) -> bool {
        !self.search_open
            && self.diff_entry.is_none()
            && self.git_modal.is_none()
            && !self.tasks_open
            && self.permissions_modal.is_none()
            && self.pending.is_none()
            && self.question.is_none()
            && self.auth_prompt.is_none()
            && self.rename.is_none()
            && !self.mcp_open
            && !self.help_open
            && !self.status_open
            && !self.trace_open
            && !self.session_picker_open
            && !self.model_picker_open
            && !self.fork_picker_open
            && !self.settings.open
    }

    pub(super) fn resource_skill_indices(&self) -> Vec<usize> {
        self.skill_commands
            .iter()
            .enumerate()
            .filter(|(_, (name, description))| {
                let filter = self.resource_filter.to_lowercase();
                name.to_lowercase().contains(&filter)
                    || description.to_lowercase().contains(&filter)
            })
            .map(|(index, _)| index)
            .collect()
    }

    pub(super) fn resource_mcp_indices(&self) -> Vec<usize> {
        self.mcp_items
            .iter()
            .enumerate()
            .filter(|(_, tool)| {
                let filter = self.resource_filter.to_lowercase();
                tool.qualified_name.to_lowercase().contains(&filter)
                    || tool.server.to_lowercase().contains(&filter)
                    || tool.description.to_lowercase().contains(&filter)
            })
            .map(|(index, _)| index)
            .collect()
    }
}
