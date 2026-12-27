//! Shared mutable context and command dispatch for the TUI loop.

use super::*;

/// Borrowed view of the active loop state passed to TUI command handlers.
pub(super) struct Runtime<'a> {
    pub(super) app: &'a mut Arc<App>,
    pub(super) session: &'a mut Session,
    pub(super) state: &'a mut TuiState,
    pub(super) ui_tx: &'a mpsc::UnboundedSender<UiEvent>,
    pub(super) task: &'a mut Option<tokio::task::JoinHandle<()>>,
    pub(super) cancellation: &'a mut Option<Cancellation>,
    pub(super) steering: &'a mut Option<Steering>,
}

impl Runtime<'_> {
    pub(super) fn handle_command(&mut self, command: TuiCommand) -> Result<()> {
        match &command {
            TuiCommand::ChangeDirectory(..) => self.handle_commands_a(command)?,
            TuiCommand::ReloadResources => self.handle_commands_a(command)?,
            TuiCommand::InitInstructions => self.handle_commands_a(command)?,
            TuiCommand::PinFile(..) => self.handle_commands_a(command)?,
            TuiCommand::UnpinFile(..) => self.handle_commands_a(command)?,
            TuiCommand::Undo => self.handle_commands_a(command)?,
            TuiCommand::Update => self.handle_commands_a(command)?,
            TuiCommand::OpenGit => self.handle_commands_a(command)?,
            TuiCommand::OpenPermissions => self.handle_commands_a(command)?,
            TuiCommand::RevokePermissionGrant { .. } => self.handle_commands_a(command)?,
            TuiCommand::RevokePersistentRule { .. } => self.handle_commands_a(command)?,
            TuiCommand::ClearPermissionGrants => self.handle_commands_a(command)?,
            TuiCommand::ClearPersistentRules => self.handle_commands_a(command)?,
            TuiCommand::McpCatalog => self.handle_commands_b(command)?,
            TuiCommand::McpImportCodex => self.handle_commands_b(command)?,
            TuiCommand::McpSetup(..) => self.handle_commands_b(command)?,
            TuiCommand::McpToggle { .. } => self.handle_commands_b(command)?,
            TuiCommand::Submit(..) => self.handle_commands_b(command)?,
            TuiCommand::Steer(..) => self.handle_commands_b(command)?,
            TuiCommand::Interrupt => self.handle_commands_b(command)?,
            TuiCommand::CancelTool => self.handle_commands_b(command)?,
            TuiCommand::OpenTasks => self.handle_commands_b(command)?,
            TuiCommand::CancelSubagentTask(..) => self.handle_commands_b(command)?,
            TuiCommand::ClearFinishedTasks => self.handle_commands_b(command)?,
            TuiCommand::SwitchModel(..) => self.handle_commands_b(command)?,
            TuiCommand::AddOllamaServer { .. } => self.handle_commands_b(command)?,
            TuiCommand::RemoveEndpoint(..) => self.handle_commands_b(command)?,
            TuiCommand::SaveSettings(..) => self.handle_commands_b(command)?,
            TuiCommand::LoadModels(..) => self.handle_commands_c(command)?,
            TuiCommand::SelectModel(..) => self.handle_commands_c(command)?,
            TuiCommand::NewSession => self.handle_commands_c(command)?,
            TuiCommand::OpenSessions => self.handle_commands_c(command)?,
            TuiCommand::SearchSessions(..) => self.handle_commands_c(command)?,
            TuiCommand::ResumeSession(..) => self.handle_commands_c(command)?,
            TuiCommand::RenameSession(..) => self.handle_commands_c(command)?,
            TuiCommand::RenameSavedSession { .. } => self.handle_commands_c(command)?,
            TuiCommand::ExportSession(..) => self.handle_commands_c(command)?,
            TuiCommand::ImportSession(..) => self.handle_commands_c(command)?,
            TuiCommand::DeleteSession(..) => self.handle_commands_c(command)?,
            TuiCommand::OpenForkPicker => self.handle_commands_c(command)?,
            TuiCommand::ForkSession(..) => self.handle_commands_c(command)?,
            TuiCommand::ForkSessionAt { .. } => self.handle_commands_c(command)?,
            TuiCommand::Copy(..) => self.handle_commands_c(command)?,
            TuiCommand::Compact(..) => self.handle_commands_c(command)?,
            TuiCommand::Login(..) => self.handle_commands_c(command)?,
            TuiCommand::Logout(..) => self.handle_commands_c(command)?,
            _ => {}
        }
        Ok(())
    }
}
