use hilo_core::config::EditableSettings;
use hilo_core::permission::ApprovalDecision;
use hilo_core::tools::Risk;

use super::state::Action;

/// A typed command the presentation loop executes. Keeping these explicit
/// makes key handling testable without starting the agent or a terminal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TuiCommand {
    Submit(String),
    Steer(String),
    Interrupt,
    CancelTool,
    Approve {
        request_id: String,
        decision: ApprovalDecision,
    },
    SwitchModel(String),
    RunSubagent {
        prompt: String,
        endpoint: Option<String>,
        model: Option<String>,
        background: bool,
    },
    OpenTasks,
    CancelSubagentTask(String),
    ClearFinishedTasks,
    AddOllamaServer {
        name: String,
        base_url: String,
    },
    RemoveEndpoint(String),
    SaveSettings(EditableSettings),
    LoadModels(String),
    SelectModel(String),
    Login(Option<String>),
    Logout(Option<String>),
    NewSession,
    OpenSessions,
    SearchSessions(String),
    ResumeSession(String),
    RenameSession(String),
    RenameSavedSession {
        id: String,
        title: String,
    },
    ExportSession(String),
    ImportSession(String),
    DeleteSession(String),
    OpenForkPicker,
    ForkSession(Option<String>),
    ForkSessionAt {
        entry_index: usize,
        title: Option<String>,
    },
    Compact(Option<String>),
    Copy(String),
    McpCatalog,
    McpToggle {
        name: String,
        enabled: bool,
    },
    McpImportCodex,
    McpSetup(String),
    ChangeDirectory(Option<String>),
    ReloadResources,
    InitInstructions,
    PinFile(String),
    UnpinFile(String),
    Update,
    Undo,
    OpenGit,
    OpenPermissions,
    RevokePermissionGrant {
        tool: String,
        risk: Risk,
    },
    RevokePersistentRule {
        tool: String,
        risk: Risk,
    },
    ClearPermissionGrants,
    ClearPersistentRules,
    Refresh,
    Quit,
}

/// Slash commands understood by the TUI. They are handled by the TUI state or
/// translated into [`TuiCommand`]s; they never reach the model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SlashCommand {
    Help,
    Model(Option<String>),
    Subagent(Option<String>),
    Tasks,
    Server(Option<String>),
    Settings,
    Clear,
    Sidebar,
    Quit,
    Reasoning,
    Login(Option<String>),
    Logout(Option<String>),
    New,
    Sessions(Option<String>),
    Resume(Option<String>),
    Rename(Option<String>),
    Export(Option<String>),
    Import(Option<String>),
    Fork(Option<String>),
    Compact(Option<String>),
    Copy(Option<String>),
    Mcp(Option<String>),
    Cd(Option<String>),
    Reload,
    Init,
    Pin(Option<String>),
    Unpin(Option<String>),
    Update,
    Undo,
    Git,
    Permissions,
    Status,
    Unknown(String),
}

impl SlashCommand {
    pub fn parse(input: &str) -> Option<Self> {
        let input = input.trim();
        let rest = input.strip_prefix('/')?;
        let name = rest.split_whitespace().next().unwrap_or_default();
        let argument = rest
            .trim()
            .strip_prefix(name)
            .map(str::trim)
            .filter(|argument| !argument.is_empty())
            .map(str::to_string);

        Some(match name {
            "help" | "h" | "?" if argument.is_none() => Self::Help,
            "model" | "m" => Self::Model(argument),
            "subagent" | "sub" => Self::Subagent(argument),
            "tasks" if argument.is_none() => Self::Tasks,
            "server" | "ollama" => Self::Server(argument),
            "settings" | "config" if argument.is_none() => Self::Settings,
            "clear" if argument.is_none() => Self::Clear,
            "sidebar" if argument.is_none() => Self::Sidebar,
            "quit" if argument.is_none() => Self::Quit,
            "reasoning" | "think" if argument.is_none() => Self::Reasoning,
            "login" => Self::Login(argument),
            "logout" => Self::Logout(argument),
            "new" if argument.is_none() => Self::New,
            "sessions" => Self::Sessions(argument),
            "resume" => Self::Resume(argument),
            "rename" => Self::Rename(argument),
            "export" => Self::Export(argument),
            "import" => Self::Import(argument),
            "fork" => Self::Fork(argument),
            "compact" => Self::Compact(argument),
            "copy" => Self::Copy(argument),
            "mcp" => Self::Mcp(argument),
            "cd" => Self::Cd(argument),
            "reload" if argument.is_none() => Self::Reload,
            "init" if argument.is_none() => Self::Init,
            "pin" => Self::Pin(argument),
            "unpin" => Self::Unpin(argument),
            "update" if argument.is_none() => Self::Update,
            "undo" if argument.is_none() => Self::Undo,
            "git" if argument.is_none() => Self::Git,
            "permissions" | "perms" if argument.is_none() => Self::Permissions,
            "status" | "metrics" if argument.is_none() => Self::Status,
            _ => Self::Unknown(input.to_string()),
        })
    }
}

impl Action {
    pub fn into_command(self) -> Option<TuiCommand> {
        match self {
            Action::None => None,
            Action::Quit => Some(TuiCommand::Quit),
            Action::Refresh => Some(TuiCommand::Refresh),
            Action::Submit(prompt) => Some(TuiCommand::Submit(prompt)),
            Action::Steer(prompt) => Some(TuiCommand::Steer(prompt)),
            Action::Interrupt => Some(TuiCommand::Interrupt),
            Action::CancelTool => Some(TuiCommand::CancelTool),
            Action::SwitchModel(name) => Some(TuiCommand::SwitchModel(name)),
            Action::RunSubagent {
                prompt,
                endpoint,
                model,
                background,
            } => Some(TuiCommand::RunSubagent {
                prompt,
                endpoint,
                model,
                background,
            }),
            Action::OpenTasks => Some(TuiCommand::OpenTasks),
            Action::CancelSubagentTask(id) => Some(TuiCommand::CancelSubagentTask(id)),
            Action::ClearFinishedTasks => Some(TuiCommand::ClearFinishedTasks),
            Action::AddOllamaServer { name, base_url } => {
                Some(TuiCommand::AddOllamaServer { name, base_url })
            }
            Action::RemoveEndpoint(name) => Some(TuiCommand::RemoveEndpoint(name)),
            Action::SaveSettings(settings) => Some(TuiCommand::SaveSettings(settings)),
            Action::LoadModels(endpoint) => Some(TuiCommand::LoadModels(endpoint)),
            Action::SelectModel(model) => Some(TuiCommand::SelectModel(model)),
            Action::Login(provider) => Some(TuiCommand::Login(provider)),
            Action::Logout(provider) => Some(TuiCommand::Logout(provider)),
            Action::NewSession => Some(TuiCommand::NewSession),
            Action::OpenSessions => Some(TuiCommand::OpenSessions),
            Action::SearchSessions(query) => Some(TuiCommand::SearchSessions(query)),
            Action::ResumeSession(id) => Some(TuiCommand::ResumeSession(id)),
            Action::RenameSession(title) => Some(TuiCommand::RenameSession(title)),
            Action::RenameSavedSession { id, title } => {
                Some(TuiCommand::RenameSavedSession { id, title })
            }
            Action::ExportSession(path) => Some(TuiCommand::ExportSession(path)),
            Action::ImportSession(path) => Some(TuiCommand::ImportSession(path)),
            Action::DeleteSession(id) => Some(TuiCommand::DeleteSession(id)),
            Action::OpenForkPicker => Some(TuiCommand::OpenForkPicker),
            Action::ForkSession(title) => Some(TuiCommand::ForkSession(title)),
            Action::ForkSessionAt { entry_index, title } => {
                Some(TuiCommand::ForkSessionAt { entry_index, title })
            }
            Action::Compact(instructions) => Some(TuiCommand::Compact(instructions)),
            Action::Copy(text) => Some(TuiCommand::Copy(text)),
            Action::McpCatalog => Some(TuiCommand::McpCatalog),
            Action::McpToggle { name, enabled } => Some(TuiCommand::McpToggle { name, enabled }),
            Action::McpImportCodex => Some(TuiCommand::McpImportCodex),
            Action::McpSetup(service) => Some(TuiCommand::McpSetup(service)),
            Action::ChangeDirectory(path) => Some(TuiCommand::ChangeDirectory(path)),
            Action::ReloadResources => Some(TuiCommand::ReloadResources),
            Action::InitInstructions => Some(TuiCommand::InitInstructions),
            Action::PinFile(path) => Some(TuiCommand::PinFile(path)),
            Action::UnpinFile(path) => Some(TuiCommand::UnpinFile(path)),
            Action::Update => Some(TuiCommand::Update),
            Action::Undo => Some(TuiCommand::Undo),
            Action::OpenGit => Some(TuiCommand::OpenGit),
            Action::OpenPermissions => Some(TuiCommand::OpenPermissions),
            Action::RevokePermissionGrant { tool, risk } => {
                Some(TuiCommand::RevokePermissionGrant { tool, risk })
            }
            Action::RevokePersistentRule { tool, risk } => {
                Some(TuiCommand::RevokePersistentRule { tool, risk })
            }
            Action::ClearPermissionGrants => Some(TuiCommand::ClearPermissionGrants),
            Action::ClearPersistentRules => Some(TuiCommand::ClearPersistentRules),
            Action::Approval {
                request_id,
                decision,
            } => Some(TuiCommand::Approve {
                request_id,
                decision,
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_actions_to_typed_commands() {
        assert_eq!(
            Action::Submit("hi".into()).into_command(),
            Some(TuiCommand::Submit("hi".into()))
        );
        assert_eq!(
            Action::Approval {
                request_id: "a1".into(),
                decision: ApprovalDecision::AlwaysAllow,
            }
            .into_command(),
            Some(TuiCommand::Approve {
                request_id: "a1".into(),
                decision: ApprovalDecision::AlwaysAllow,
            })
        );
        assert_eq!(Action::None.into_command(), None);
    }

    #[test]
    fn parses_slash_commands() {
        assert_eq!(SlashCommand::parse("hello"), None);
        assert_eq!(SlashCommand::parse("/help"), Some(SlashCommand::Help));
        assert_eq!(
            SlashCommand::parse("/model"),
            Some(SlashCommand::Model(None))
        );
        assert_eq!(
            SlashCommand::parse("/model cloud"),
            Some(SlashCommand::Model(Some("cloud".into())))
        );
        assert_eq!(
            SlashCommand::parse("/settings"),
            Some(SlashCommand::Settings)
        );
        assert_eq!(SlashCommand::parse("/clear"), Some(SlashCommand::Clear));
        assert_eq!(SlashCommand::parse("/quit"), Some(SlashCommand::Quit));
        assert_eq!(
            SlashCommand::parse("/reasoning"),
            Some(SlashCommand::Reasoning)
        );
        assert_eq!(
            SlashCommand::parse("/login claude"),
            Some(SlashCommand::Login(Some("claude".into())))
        );
        assert_eq!(
            SlashCommand::parse("/logout"),
            Some(SlashCommand::Logout(None))
        );
        assert_eq!(
            SlashCommand::parse("/rename my task"),
            Some(SlashCommand::Rename(Some("my task".into())))
        );
        assert_eq!(
            SlashCommand::parse("/resume abc123"),
            Some(SlashCommand::Resume(Some("abc123".into())))
        );
        assert_eq!(
            SlashCommand::parse("/fork experiment"),
            Some(SlashCommand::Fork(Some("experiment".into())))
        );
        assert_eq!(
            SlashCommand::parse("/compact keep auth notes"),
            Some(SlashCommand::Compact(Some("keep auth notes".into())))
        );
        assert_eq!(
            SlashCommand::parse("/copy 2"),
            Some(SlashCommand::Copy(Some("2".into())))
        );
        assert_eq!(
            SlashCommand::parse("/permissions"),
            Some(SlashCommand::Permissions)
        );
        assert_eq!(SlashCommand::parse("/tasks"), Some(SlashCommand::Tasks));
        assert_eq!(
            SlashCommand::parse("/tasks extra"),
            Some(SlashCommand::Unknown("/tasks extra".into()))
        );
        assert_eq!(SlashCommand::parse("/status"), Some(SlashCommand::Status));
        assert_eq!(SlashCommand::parse("/metrics"), Some(SlashCommand::Status));
        assert_eq!(SlashCommand::parse("/update"), Some(SlashCommand::Update));
        assert_eq!(
            SlashCommand::parse("/update extra"),
            Some(SlashCommand::Unknown("/update extra".into()))
        );
        assert_eq!(SlashCommand::parse("/init"), Some(SlashCommand::Init));
        assert_eq!(
            SlashCommand::parse("/init extra"),
            Some(SlashCommand::Unknown("/init extra".into()))
        );
        assert_eq!(
            SlashCommand::parse("/pin src/lib.rs"),
            Some(SlashCommand::Pin(Some("src/lib.rs".into())))
        );
        assert_eq!(
            SlashCommand::parse("/unpin src/lib.rs"),
            Some(SlashCommand::Unpin(Some("src/lib.rs".into())))
        );
        assert_eq!(SlashCommand::parse("/undo"), Some(SlashCommand::Undo));
        assert_eq!(
            SlashCommand::parse("/undo extra"),
            Some(SlashCommand::Unknown("/undo extra".into()))
        );
        assert_eq!(Action::Undo.into_command(), Some(TuiCommand::Undo));
        assert_eq!(
            Action::InitInstructions.into_command(),
            Some(TuiCommand::InitInstructions)
        );
        assert_eq!(
            Action::PinFile("src/lib.rs".into()).into_command(),
            Some(TuiCommand::PinFile("src/lib.rs".into()))
        );
        assert_eq!(
            Action::UnpinFile("src/lib.rs".into()).into_command(),
            Some(TuiCommand::UnpinFile("src/lib.rs".into()))
        );
        assert_eq!(Action::Update.into_command(), Some(TuiCommand::Update));
        assert_eq!(
            Action::Copy("answer".into()).into_command(),
            Some(TuiCommand::Copy("answer".into()))
        );
        assert_eq!(
            Action::OpenPermissions.into_command(),
            Some(TuiCommand::OpenPermissions)
        );
        assert_eq!(
            Action::ClearPermissionGrants.into_command(),
            Some(TuiCommand::ClearPermissionGrants)
        );
        assert_eq!(
            Action::ClearPersistentRules.into_command(),
            Some(TuiCommand::ClearPersistentRules)
        );
        assert_eq!(
            Action::RevokePersistentRule {
                tool: "bash".into(),
                risk: Risk::Shell,
            }
            .into_command(),
            Some(TuiCommand::RevokePersistentRule {
                tool: "bash".into(),
                risk: Risk::Shell,
            })
        );
        assert_eq!(
            Action::RevokePermissionGrant {
                tool: "bash".into(),
                risk: Risk::Shell,
            }
            .into_command(),
            Some(TuiCommand::RevokePermissionGrant {
                tool: "bash".into(),
                risk: Risk::Shell,
            })
        );
        assert!(matches!(
            SlashCommand::parse("/nope"),
            Some(SlashCommand::Unknown(_))
        ));
    }
}
