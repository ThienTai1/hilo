//! User actions and palette suggestions dispatched by the TUI.

use super::*;

pub enum Action {
    None,
    Quit,
    Submit(String),
    Steer(String),
    Approval {
        request_id: String,
        decision: ApprovalDecision,
    },
    Refresh,
    Interrupt,
    CancelTool,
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
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SuggestionKind {
    Command,
    File,
}

#[derive(Debug, Clone)]
pub struct Suggestion {
    pub label: String,
    pub completion: String,
    pub detail: String,
    pub kind: SuggestionKind,
    /// Cursor position (in chars) after accepting; defaults to end of input.
    pub cursor: Option<usize>,
}
