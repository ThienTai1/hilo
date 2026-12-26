use std::{
    cell::RefCell,
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use super::channel::{ApprovalInfo, UiEvent};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use hilo_core::{
    agent::{CompactionOutcome, ToolScope, TurnOutcome},
    auth::{AuthEvent, AuthPrompt, LoginOutcome, PROVIDERS},
    config::{
        EditableSettings, KeyBindingsConfig, KeyChord, Theme, ThemeColorKey, parse_theme_color,
    },
    error::HiloError,
    interaction::{QuestionAnswer, QuestionRequest, QuestionResponse, UserQuestion},
    permission::ApprovalDecision,
    provider::TokenUsage,
    session::{EntryKind, Session, SessionMeta, SessionMetrics, SessionSearchHit},
    subagent::SubagentTaskSummary,
    tools::Risk,
};
use tokio::sync::oneshot;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Speaker {
    User,
    Assistant,
    Reasoning,
    Tool,
    System,
    Error,
    /// Full-width rule marking an automatic or manual compaction boundary.
    Divider,
}
#[derive(Debug, Clone)]
pub struct TranscriptEntry {
    pub speaker: Speaker,
    pub text: String,
    pub tool_running: bool,
    pub tool_error: bool,
    pub expanded: bool,
    pub ui_detail: Option<String>,
    pub tool_call_id: Option<String>,
    pub tool_pending_approval: bool,
    pub tool_cancelled: bool,
    /// Original bash command for retrying a failed/cancelled tool card.
    pub tool_command: Option<String>,
    pub tool_started_at: Option<Instant>,
    pub tool_elapsed: Option<Duration>,
    /// Position in the tool call tree: root tools have depth 0 and no parent;
    /// Code Mode host calls carry the parent call id and nested depth.
    pub tool_parent_id: Option<String>,
    pub tool_depth: usize,
    /// Bumped whenever text or presentation fields change so the transcript
    /// render cache can reuse unchanged blocks across frames.
    pub(crate) revision: u64,
}
impl TranscriptEntry {
    pub(crate) fn new(s: Speaker, t: impl Into<String>) -> Self {
        Self {
            speaker: s,
            text: t.into(),
            tool_running: false,
            tool_error: false,
            expanded: false,
            ui_detail: None,
            tool_call_id: None,
            tool_pending_approval: false,
            tool_cancelled: false,
            tool_command: None,
            tool_started_at: None,
            tool_elapsed: None,
            tool_parent_id: None,
            tool_depth: 0,
            revision: 0,
        }
    }

    pub(crate) fn touch(&mut self) {
        self.revision = self.revision.wrapping_add(1);
    }
}
/// One forkable point in the persisted session, shown in the message picker.
#[derive(Debug, Clone)]
pub struct ForkEntry {
    /// Zero-based index into the persisted session entries.
    pub entry_index: usize,
    pub role: &'static str,
    pub preview: String,
}

impl ForkEntry {
    pub fn from_session(session: &Session) -> Vec<Self> {
        session
            .entries
            .iter()
            .enumerate()
            .map(|(entry_index, entry)| {
                let (role, preview) = match &entry.kind {
                    EntryKind::User { content } => ("user", fork_preview(content)),
                    EntryKind::Assistant {
                        content,
                        tool_calls,
                    } => {
                        let text = if content.trim().is_empty() && !tool_calls.is_empty() {
                            let names = tool_calls
                                .iter()
                                .map(|call| call.name.as_str())
                                .collect::<Vec<_>>()
                                .join(", ");
                            format!("tool call: {names}")
                        } else {
                            content.clone()
                        };
                        ("assistant", fork_preview(&text))
                    }
                    EntryKind::ToolResult {
                        tool_name, content, ..
                    } => ("tool", fork_preview(&format!("{tool_name}: {content}"))),
                    EntryKind::Reasoning { content } => ("reasoning", fork_preview(content)),
                    EntryKind::Note { content } => ("note", fork_preview(content)),
                };
                Self {
                    entry_index,
                    role,
                    preview,
                }
            })
            .collect()
    }
}

pub struct PendingApproval {
    pub info: ApprovalInfo,
    pub respond: oneshot::Sender<ApprovalDecision>,
}

/// Active multi-question prompt. Questions are answered in order; a single
/// question can be single-select or multi-select with an optional custom /
/// follow-up answer.
pub struct PendingQuestion {
    pub request: QuestionRequest,
    pub index: usize,
    pub selected: usize,
    pub checked: Vec<Vec<bool>>,
    pub custom: Vec<Option<String>>,
    pub editing: bool,
    pub input: String,
    pub cursor: usize,
    pub notice: Option<String>,
    pub respond: oneshot::Sender<Option<QuestionResponse>>,
}

impl PendingQuestion {
    pub fn new(
        request: QuestionRequest,
        respond: oneshot::Sender<Option<QuestionResponse>>,
    ) -> Self {
        let checked = request
            .questions
            .iter()
            .map(|question| vec![false; question.options.len()])
            .collect();
        let custom = vec![None; request.questions.len()];
        Self {
            request,
            index: 0,
            selected: 0,
            checked,
            custom,
            editing: false,
            input: String::new(),
            cursor: 0,
            notice: None,
            respond,
        }
    }

    pub fn current(&self) -> &UserQuestion {
        &self.request.questions[self.index]
    }

    pub fn row_count(&self) -> usize {
        let question = self.current();
        question.options.len() + usize::from(question.allow_custom)
    }

    pub fn is_custom_row(&self) -> bool {
        let question = self.current();
        question.allow_custom && self.selected == question.options.len()
    }

    /// Move to the next question; true means this was the last question and
    /// the response is ready to submit.
    pub fn advance(&mut self) -> bool {
        if self.index + 1 < self.request.questions.len() {
            self.index += 1;
            self.selected = 0;
            self.editing = false;
            self.input.clear();
            self.cursor = 0;
            self.notice = None;
            false
        } else {
            true
        }
    }

    pub fn answer(&self) -> QuestionResponse {
        let answers = self
            .request
            .questions
            .iter()
            .enumerate()
            .map(|(index, question)| {
                let selected = question
                    .options
                    .iter()
                    .zip(self.checked[index].iter())
                    .filter(|(_, checked)| **checked)
                    .map(|(option, _)| option.label.clone())
                    .collect();
                let custom = self.custom[index].clone();
                QuestionAnswer {
                    header: question.header.clone(),
                    question: question.question.clone(),
                    selected,
                    custom,
                }
            })
            .collect();
        QuestionResponse { answers }
    }
}

pub struct PendingAuthPrompt {
    pub prompt: AuthPrompt,
    pub input: String,
    pub selected: usize,
    pub respond: oneshot::Sender<hilo_core::Result<String>>,
}
/// Editable title shown by the `/rename` dialog.
#[derive(Debug, Clone)]
pub struct RenameState {
    pub input: String,
    pub cursor: usize,
}

/// A large pasted block stored out-of-band while the composer displays a
/// compact placeholder token. The token is expanded back to `text` before a
/// prompt is queued or submitted, so the model always receives the full paste.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PastedChunk {
    pub token: String,
    pub text: String,
}

/// Point-in-time composer contents stored on the undo/redo stacks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComposerSnapshot {
    pub input: String,
    pub cursor: usize,
    pub paste_chunks: Vec<PastedChunk>,
}

/// Adjacent edits of the same kind collapse into one undo step so typing or
/// holding Backspace does not require one Ctrl+Z per character.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ComposerEditKind {
    Typing,
    Deleting,
}

/// Maximum undo snapshots retained; bounds memory for very large drafts.
pub const MAX_COMPOSER_UNDO: usize = 100;

/// Pasted text at or above either threshold collapses to a placeholder token.
pub const LARGE_PASTE_CHARS: usize = 800;
pub const LARGE_PASTE_LINES: usize = 10;
/// Hard ceiling for one paste event; larger payloads are ignored rather than
/// blocking the event loop.
pub const MAX_PASTE_CHARS: usize = 1_000_000;

/// Normalize pasted text from terminal/editor conventions into composer text:
/// CRLF/CR become LF, tabs expand to four spaces, control characters other
/// than newline are dropped, and trailing newlines are trimmed.
pub fn normalize_pasted_text(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();
    while let Some(character) = chars.next() {
        match character {
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                out.push('\n');
            }
            '\t' => out.push_str("    "),
            '\n' => out.push('\n'),
            character if character.is_control() => {}
            character => out.push(character),
        }
    }
    let trimmed = out.trim_end_matches('\n');
    trimmed.to_string()
}

/// Collapse pasted text for display as a single-line or multi-line placeholder.
fn paste_token(index: usize, text: &str) -> String {
    let lines = text.split('\n').count();
    let chars = text.chars().count() as u64;
    if lines > 1 {
        format!(
            "[Pasted text #{index} · {} lines · {} chars]",
            lines,
            format_tokens(chars)
        )
    } else {
        format!("[Pasted text #{index} · {} chars]", format_tokens(chars))
    }
}

fn single_line_paste(text: &str) -> String {
    text.replace('\n', " ")
}

fn word_char_class(character: char) -> u8 {
    if character.is_whitespace() {
        0
    } else if character.is_alphanumeric() || character == '_' {
        1
    } else {
        2
    }
}

/// Cursor index at the start of the previous word/punctuation run.
fn word_left_index(chars: &[char], cursor: usize) -> usize {
    let mut index = cursor.min(chars.len());
    while index > 0 && chars[index - 1].is_whitespace() {
        index -= 1;
    }
    if index == 0 {
        return 0;
    }
    let class = word_char_class(chars[index - 1]);
    while index > 0
        && !chars[index - 1].is_whitespace()
        && word_char_class(chars[index - 1]) == class
    {
        index -= 1;
    }
    index
}

/// Cursor index at the end of the next word/punctuation run, skipping any
/// intervening whitespace.
fn word_right_index(chars: &[char], cursor: usize) -> usize {
    let len = chars.len();
    let mut index = cursor.min(len);
    while index < len && chars[index].is_whitespace() {
        index += 1;
    }
    if index >= len {
        return len;
    }
    let class = word_char_class(chars[index]);
    while index < len && !chars[index].is_whitespace() && word_char_class(chars[index]) == class {
        index += 1;
    }
    index
}
pub enum Action {
    None,
    Quit,
    Submit(String),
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingKind {
    Bool,
    Number,
    Choice,
    Text,
}

#[derive(Debug, Clone)]
pub struct SettingRow {
    pub section: &'static str,
    pub label: &'static str,
    pub value: String,
    pub kind: SettingKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BindingId {
    Search,
    CopyLatest,
    CopyCodeBlock,
    ToggleReasoning,
    Refresh,
    Interrupt,
    ToggleSidebar,
}

impl BindingId {
    fn chord(self, bindings: &KeyBindingsConfig) -> &KeyChord {
        match self {
            BindingId::Search => &bindings.search,
            BindingId::CopyLatest => &bindings.copy_latest,
            BindingId::CopyCodeBlock => &bindings.copy_code_block,
            BindingId::ToggleReasoning => &bindings.toggle_reasoning,
            BindingId::Refresh => &bindings.refresh,
            BindingId::Interrupt => &bindings.interrupt,
            BindingId::ToggleSidebar => &bindings.toggle_sidebar,
        }
    }

    fn set(self, bindings: &mut KeyBindingsConfig, chord: KeyChord) {
        match self {
            BindingId::Search => bindings.search = chord,
            BindingId::CopyLatest => bindings.copy_latest = chord,
            BindingId::CopyCodeBlock => bindings.copy_code_block = chord,
            BindingId::ToggleReasoning => bindings.toggle_reasoning = chord,
            BindingId::Refresh => bindings.refresh = chord,
            BindingId::Interrupt => bindings.interrupt = chord,
            BindingId::ToggleSidebar => bindings.toggle_sidebar = chord,
        }
    }

    fn label(self) -> &'static str {
        match self {
            BindingId::Search => "key: search transcript",
            BindingId::CopyLatest => "key: copy latest reply",
            BindingId::CopyCodeBlock => "key: copy latest code block",
            BindingId::ToggleReasoning => "key: toggle reasoning view",
            BindingId::Refresh => "key: refresh screen",
            BindingId::Interrupt => "key: interrupt / quit",
            BindingId::ToggleSidebar => "key: toggle sidebar",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Field {
    BaseUrl,
    Thinking,
    ToolMode,
    Theme,
    ThemeBase,
    ThemeColor(ThemeColorKey),
    ShowReasoning,
    ShowContextUsage,
    AutoScroll,
    Keybinding(BindingId),
    AllowRepoReads,
    AllowRepoWrites,
    AutoApproveShell,
    AutoApproveDestructive,
    MaxToolIterations,
    MaxTurnSecs,
    ToolTimeoutSecs,
    ApprovalTimeoutSecs,
    MaxToolOutputBytes,
    ReadLimitLines,
    ProgramTimeoutSecs,
    ProgramMaxToolCalls,
    ProgramMaxOutputBytes,
}

impl Field {
    const ALL: [Field; 49] = [
        Field::BaseUrl,
        Field::Thinking,
        Field::ToolMode,
        Field::Theme,
        Field::ThemeBase,
        Field::ThemeColor(ThemeColorKey::Accent),
        Field::ThemeColor(ThemeColorKey::User),
        Field::ThemeColor(ThemeColorKey::Assistant),
        Field::ThemeColor(ThemeColorKey::Reasoning),
        Field::ThemeColor(ThemeColorKey::Warning),
        Field::ThemeColor(ThemeColorKey::Error),
        Field::ThemeColor(ThemeColorKey::Body),
        Field::ThemeColor(ThemeColorKey::Muted),
        Field::ThemeColor(ThemeColorKey::Strong),
        Field::ThemeColor(ThemeColorKey::Link),
        Field::ThemeColor(ThemeColorKey::Code),
        Field::ThemeColor(ThemeColorKey::OnAccent),
        Field::ThemeColor(ThemeColorKey::UserBackground),
        Field::ThemeColor(ThemeColorKey::ReasoningBackground),
        Field::ThemeColor(ThemeColorKey::SelectionBackground),
        Field::ThemeColor(ThemeColorKey::CodeBackground),
        Field::ThemeColor(ThemeColorKey::DiffBackground),
        Field::ThemeColor(ThemeColorKey::ToolDoneBackground),
        Field::ThemeColor(ThemeColorKey::ToolRunningBackground),
        Field::ThemeColor(ThemeColorKey::ToolErrorBackground),
        Field::ThemeColor(ThemeColorKey::ToolCancelledBackground),
        Field::ShowReasoning,
        Field::ShowContextUsage,
        Field::AutoScroll,
        Field::Keybinding(BindingId::Search),
        Field::Keybinding(BindingId::CopyLatest),
        Field::Keybinding(BindingId::CopyCodeBlock),
        Field::Keybinding(BindingId::ToggleReasoning),
        Field::Keybinding(BindingId::Refresh),
        Field::Keybinding(BindingId::Interrupt),
        Field::Keybinding(BindingId::ToggleSidebar),
        Field::AllowRepoReads,
        Field::AllowRepoWrites,
        Field::AutoApproveShell,
        Field::AutoApproveDestructive,
        Field::MaxToolIterations,
        Field::MaxTurnSecs,
        Field::ToolTimeoutSecs,
        Field::ApprovalTimeoutSecs,
        Field::MaxToolOutputBytes,
        Field::ReadLimitLines,
        Field::ProgramTimeoutSecs,
        Field::ProgramMaxToolCalls,
        Field::ProgramMaxOutputBytes,
    ];

    fn section(self) -> &'static str {
        match self {
            Field::BaseUrl | Field::Thinking => "Active endpoint",
            Field::ToolMode => "Tools",
            Field::Theme | Field::ShowReasoning | Field::ShowContextUsage | Field::AutoScroll => {
                "Display"
            }
            Field::Keybinding(_) => "Keybindings",
            Field::ThemeBase | Field::ThemeColor(_) => "Custom theme",
            Field::AllowRepoReads
            | Field::AllowRepoWrites
            | Field::AutoApproveShell
            | Field::AutoApproveDestructive => "Permissions",
            Field::MaxToolIterations
            | Field::MaxTurnSecs
            | Field::ToolTimeoutSecs
            | Field::ApprovalTimeoutSecs
            | Field::MaxToolOutputBytes
            | Field::ReadLimitLines => "Runtime limits",
            Field::ProgramTimeoutSecs
            | Field::ProgramMaxToolCalls
            | Field::ProgramMaxOutputBytes => "Code mode",
        }
    }

    fn kind(self) -> SettingKind {
        match self {
            Field::BaseUrl | Field::ThemeColor(_) | Field::Keybinding(_) => SettingKind::Text,
            Field::Thinking
            | Field::ShowReasoning
            | Field::ShowContextUsage
            | Field::AutoScroll
            | Field::AllowRepoReads
            | Field::AllowRepoWrites
            | Field::AutoApproveShell
            | Field::AutoApproveDestructive => SettingKind::Bool,
            Field::Theme | Field::ThemeBase | Field::ToolMode => SettingKind::Choice,
            _ => SettingKind::Number,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Field::BaseUrl => "server URL / IP (endpoint)",
            Field::Thinking => "thinking mode (endpoint)",
            Field::ToolMode => "tool mode",
            Field::Theme => "theme",
            Field::ThemeBase => "base preset",
            Field::ThemeColor(key) => key.label(),
            Field::ShowReasoning => "show reasoning by default",
            Field::ShowContextUsage => "show context usage",
            Field::AutoScroll => "auto-scroll transcript",
            Field::Keybinding(id) => id.label(),
            Field::AllowRepoReads => "allow repository reads",
            Field::AllowRepoWrites => "allow repository writes",
            Field::AutoApproveShell => "auto-approve shell commands",
            Field::AutoApproveDestructive => "auto-approve destructive commands",
            Field::MaxToolIterations => "max tool iterations per turn",
            Field::MaxTurnSecs => "max turn time (seconds)",
            Field::ToolTimeoutSecs => "tool timeout (seconds)",
            Field::ApprovalTimeoutSecs => "approval timeout (seconds)",
            Field::MaxToolOutputBytes => "max tool output (bytes)",
            Field::ReadLimitLines => "read limit (lines)",
            Field::ProgramTimeoutSecs => "program timeout (seconds)",
            Field::ProgramMaxToolCalls => "max tool calls per script",
            Field::ProgramMaxOutputBytes => "max script output (bytes)",
        }
    }

    fn value(self, values: &EditableSettings) -> String {
        fn toggle(value: bool) -> String {
            if value { "on" } else { "off" }.to_string()
        }
        match self {
            Field::BaseUrl => values.base_url.clone(),
            Field::Thinking => toggle(values.thinking),
            Field::ToolMode => values.tool_mode.as_str().to_string(),
            Field::Theme => values.theme.label().to_string(),
            Field::ThemeBase => values.custom_theme.base.label().to_string(),
            Field::ThemeColor(key) => values.custom_theme.get(key).unwrap_or("(base)").to_string(),
            Field::ShowReasoning => toggle(values.show_reasoning),
            Field::ShowContextUsage => toggle(values.show_context_usage),
            Field::AutoScroll => toggle(values.auto_scroll),
            Field::Keybinding(id) => id.chord(&values.keybindings).to_string(),
            Field::AllowRepoReads => toggle(values.allow_repo_reads),
            Field::AllowRepoWrites => toggle(values.allow_repo_writes),
            Field::AutoApproveShell => toggle(values.auto_approve_shell),
            Field::AutoApproveDestructive => toggle(values.auto_approve_destructive),
            Field::MaxToolIterations => values.max_tool_iterations.to_string(),
            Field::MaxTurnSecs => values.max_turn_secs.to_string(),
            Field::ToolTimeoutSecs => values.tool_timeout_secs.to_string(),
            Field::ApprovalTimeoutSecs => values.approval_timeout_secs.to_string(),
            Field::MaxToolOutputBytes => values.max_tool_output_bytes.to_string(),
            Field::ReadLimitLines => values.read_limit_lines.to_string(),
            Field::ProgramTimeoutSecs => values.program_timeout_secs.to_string(),
            Field::ProgramMaxToolCalls => values.program_max_tool_calls.to_string(),
            Field::ProgramMaxOutputBytes => values.program_max_output_bytes.to_string(),
        }
    }

    fn toggle(self, values: &mut EditableSettings) {
        match self {
            Field::Thinking => values.thinking = !values.thinking,
            Field::ShowReasoning => values.show_reasoning = !values.show_reasoning,
            Field::ShowContextUsage => values.show_context_usage = !values.show_context_usage,
            Field::AutoScroll => values.auto_scroll = !values.auto_scroll,
            Field::AllowRepoReads => values.allow_repo_reads = !values.allow_repo_reads,
            Field::AllowRepoWrites => values.allow_repo_writes = !values.allow_repo_writes,
            Field::AutoApproveShell => values.auto_approve_shell = !values.auto_approve_shell,
            Field::AutoApproveDestructive => {
                values.auto_approve_destructive = !values.auto_approve_destructive
            }
            _ => {}
        }
    }

    fn cycle_choice(self, values: &mut EditableSettings, backward: bool) {
        match self {
            Field::Theme => {
                values.theme = if backward {
                    values.theme.previous()
                } else {
                    values.theme.next()
                };
            }
            Field::ThemeBase => {
                values.custom_theme.base = if backward {
                    match values.custom_theme.base {
                        Theme::Light => Theme::Dark,
                        Theme::HighContrast => Theme::Light,
                        _ => Theme::HighContrast,
                    }
                } else {
                    match values.custom_theme.base {
                        Theme::Dark => Theme::Light,
                        Theme::Light => Theme::HighContrast,
                        _ => Theme::Dark,
                    }
                };
            }
            Field::ToolMode => {
                values.tool_mode = if backward {
                    values.tool_mode.previous()
                } else {
                    values.tool_mode.next()
                };
            }
            _ => {}
        }
    }

    fn set_text(self, values: &mut EditableSettings, value: String) {
        if self == Field::BaseUrl {
            values.base_url = value;
        }
    }

    fn set_number(self, values: &mut EditableSettings, value: u64) {
        match self {
            Field::MaxToolIterations => values.max_tool_iterations = value as usize,
            Field::MaxTurnSecs => values.max_turn_secs = value,
            Field::ToolTimeoutSecs => values.tool_timeout_secs = value,
            Field::ApprovalTimeoutSecs => values.approval_timeout_secs = value,
            Field::MaxToolOutputBytes => values.max_tool_output_bytes = value as usize,
            Field::ReadLimitLines => values.read_limit_lines = value as usize,
            Field::ProgramTimeoutSecs => values.program_timeout_secs = value,
            Field::ProgramMaxToolCalls => values.program_max_tool_calls = value as usize,
            Field::ProgramMaxOutputBytes => values.program_max_output_bytes = value as usize,
            _ => {}
        }
    }
}

#[derive(Debug, Clone)]
pub struct SettingsState {
    pub open: bool,
    pub values: EditableSettings,
    pub saved: EditableSettings,
    pub selected: usize,
    pub editing: Option<String>,
    pub status: Option<String>,
}

impl SettingsState {
    fn new(values: EditableSettings) -> Self {
        Self {
            open: false,
            values: values.clone(),
            saved: values,
            selected: 0,
            editing: None,
            status: None,
        }
    }

    pub fn rows(&self) -> Vec<SettingRow> {
        Field::ALL
            .iter()
            .map(|field| SettingRow {
                section: field.section(),
                label: field.label(),
                value: field.value(&self.values),
                kind: field.kind(),
            })
            .collect()
    }

    fn field(&self) -> Field {
        Field::ALL[self.selected.min(Field::ALL.len() - 1)]
    }

    fn move_selection(&mut self, delta: isize) {
        let max = Field::ALL.len() - 1;
        let next = (self.selected as isize + delta).clamp(0, max as isize) as usize;
        self.selected = next;
        self.status = None;
    }

    fn activate(&mut self) {
        let field = self.field();
        match field.kind() {
            SettingKind::Bool => {
                field.toggle(&mut self.values);
                self.status = None;
            }
            SettingKind::Choice => {
                field.cycle_choice(&mut self.values, false);
                self.status = None;
            }
            SettingKind::Number => {
                self.editing = Some(field.value(&self.values));
                self.status = None;
            }
            SettingKind::Text => {
                // URLs are replaced as a whole; prefill nothing so a LAN IP
                // can be typed immediately. Color overrides start from the
                // current value (or empty for an inherited token).
                let initial = match field {
                    Field::ThemeColor(key) => self
                        .values
                        .custom_theme
                        .get(key)
                        .unwrap_or_default()
                        .to_string(),
                    Field::Keybinding(id) => id.chord(&self.values.keybindings).to_string(),
                    _ => String::new(),
                };
                self.editing = Some(initial);
                self.status = None;
            }
        }
    }

    fn cycle_selected(&mut self, backward: bool) {
        let field = self.field();
        if field.kind() == SettingKind::Choice {
            field.cycle_choice(&mut self.values, backward);
            self.status = None;
        }
    }

    /// Commit the in-progress edit. Returns false and keeps editing active
    /// when a numeric field is not a whole number or text is empty.
    fn commit(&mut self) -> bool {
        let Some(raw) = self.editing.as_ref() else {
            return true;
        };
        let field = self.field();
        match field.kind() {
            SettingKind::Text => {
                if let Field::ThemeColor(key) = field {
                    let value = raw.trim();
                    if value.is_empty() {
                        self.values.custom_theme.set(key, None);
                    } else if parse_theme_color(value).is_some() {
                        self.values.custom_theme.set(key, Some(value.to_string()));
                    } else {
                        self.status =
                            Some("invalid color (use a name, indexed:N, or #RRGGBB)".into());
                        return false;
                    }
                    self.editing = None;
                    self.status = None;
                    return true;
                }
                if let Field::Keybinding(id) = field {
                    let Some(chord) = KeyChord::parse(raw) else {
                        self.status =
                            Some("invalid key binding (use modifier+key, e.g. ctrl+f)".into());
                        return false;
                    };
                    let mut updated = (*self.values.keybindings).clone();
                    id.set(&mut updated, chord);
                    if let Err(error) = updated.validate() {
                        self.status = Some(error.to_string());
                        return false;
                    }
                    *self.values.keybindings = updated;
                    self.editing = None;
                    self.status = None;
                    return true;
                }
                let value = raw.trim();
                if value.is_empty() {
                    self.status = Some("enter a server URL or IP address".into());
                    return false;
                }
                field.set_text(&mut self.values, value.to_string());
                self.editing = None;
                self.status = None;
                true
            }
            SettingKind::Number => match raw.trim().parse::<u64>() {
                Ok(value) => {
                    field.set_number(&mut self.values, value);
                    self.editing = None;
                    self.status = None;
                    true
                }
                Err(_) => {
                    self.status = Some("enter a whole number".into());
                    false
                }
            },
            SettingKind::Bool | SettingKind::Choice => {
                self.editing = None;
                self.status = None;
                true
            }
        }
    }
}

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

pub struct TuiState {
    pub entries: Vec<TranscriptEntry>,
    /// Cached rendered transcript blocks, invalidated by entry revisions.
    pub(crate) transcript_cache: RefCell<crate::tui::components::transcript::TranscriptCache>,
    pub streaming: String,
    pub reasoning: String,
    pub input: String,
    pub cursor: usize,
    /// Large paste blocks referenced by placeholder tokens in `input`.
    pub paste_chunks: Vec<PastedChunk>,
    /// Composer undo/redo history and the edit kind currently being coalesced.
    pub undo_stack: Vec<ComposerSnapshot>,
    pub redo_stack: Vec<ComposerSnapshot>,
    last_composer_edit: Option<ComposerEditKind>,
    pub running: bool,
    pub pending: Option<PendingApproval>,
    pub question: Option<PendingQuestion>,
    pub scroll_from_bottom: usize,
    pub tick: usize,
    pub status: String,
    pub project: String,
    pub endpoint: String,
    pub model: String,
    pub session_id: String,
    pub session_title: Option<String>,
    pub sessions: Vec<SessionMeta>,
    /// Full-text search excerpts for the saved-session picker, keyed by id.
    pub session_search_snippets: HashMap<String, String>,
    /// Active saved-session full-text query when opened from `/sessions <q>`.
    pub session_search_query: Option<String>,
    pub session_picker_open: bool,
    pub session_picker_selected: usize,
    /// Case-insensitive filter applied to the saved-session picker.
    pub session_filter: String,
    /// Whether keystrokes currently edit the session-picker filter instead of
    /// triggering picker actions.
    pub session_picker_filtering: bool,
    /// Session id targeted by the picker's inline rename dialog; `None` means
    /// the rename dialog edits the active session.
    pub rename_target: Option<String>,
    pub session_delete_confirm: Option<String>,
    pub fork_picker_open: bool,
    pub fork_picker_selected: usize,
    pub fork_picker_entries: Vec<ForkEntry>,
    pub help_open: bool,
    pub mcp_open: bool,
    pub mcp_items: Vec<hilo_core::mcp::McpToolSummary>,
    pub mcp_selected: usize,
    pub resource_skills_tab: bool,
    pub resource_filter: String,
    pub help_scroll: usize,
    /// Open `/status` metrics overlay and its scroll offset.
    pub status_open: bool,
    pub status_scroll: usize,
    /// Open `/tasks` modal for background subagent runs.
    pub tasks_open: bool,
    pub tasks: Vec<SubagentTaskSummary>,
    pub tasks_selected: usize,
    pub settings: SettingsState,
    pub endpoints: Vec<hilo_core::app::EndpointSummary>,
    pub palette_selected: usize,
    pub palette_dismissed: bool,
    pub show_reasoning: bool,
    pub sidebar_open: bool,
    pub model_picker_open: bool,
    pub model_picker_selected: usize,
    pub project_branch: Option<String>,
    pub context_files: Vec<String>,
    /// Project-relative paths offered by `@file` mention completion.
    pub project_files: Vec<String>,
    pub skill_commands: Vec<(String, String)>,
    pub selected_entries: Option<(usize, usize)>,
    pub mouse_selection_anchor: Option<usize>,
    pub mouse_selection_moved: bool,
    pub diff_entry: Option<usize>,
    pub diff_scroll: usize,
    /// Latest working-tree summary, refreshed after edits and turns.
    pub git_status: Option<hilo_core::project::git::GitStatus>,
    /// Files the agent edited this session, derived from presentation diffs.
    pub agent_files: Vec<String>,
    pub git_modal: Option<GitModal>,
    /// Open `/permissions` modal: policy toggles plus session grant list.
    pub permissions_modal: Option<PermissionsModal>,
    pub models: Vec<String>,
    pub models_loading: bool,
    pub models_error: Option<String>,
    pub auth_prompt: Option<PendingAuthPrompt>,
    pub auth_busy: bool,
    /// A `/update` pull/rebuild/install task is running.
    pub update_busy: bool,
    pub rename: Option<RenameState>,
    pub focused_entry: usize,
    pub transcript_focus: bool,
    /// First Esc pressed while a turn is running: the next Esc confirms the
    /// cancel action. Cleared when another key is pressed, the tool finishes,
    /// or the turn ends.
    pub cancel_armed: bool,
    /// Whether the armed cancel targets the running tool (`true`) or the whole
    /// response/turn (`false`). Captured on the first Esc.
    pub cancel_tool_armed: bool,
    /// Prompts typed while a turn is running, sent in order when it ends.
    pub prompt_queue: Vec<String>,
    /// Previously submitted prompts for Up/Down recall, oldest first.
    pub prompt_history: Vec<String>,
    /// Current position while browsing history; `None` means the draft.
    pub history_index: Option<usize>,
    /// Composer text saved before history browsing started.
    pub history_draft: String,
    /// Whether the transcript search prompt is open for typing.
    pub search_open: bool,
    /// Active transcript search query; highlights stay after the prompt closes.
    pub search_query: String,
    /// Transcript entry indices that match `search_query`, in display order.
    pub search_matches: Vec<usize>,
    /// Index into `search_matches` for the currently highlighted match.
    pub search_match_index: usize,
    /// Entry to scroll into view on the next render (consumed by transcript).
    pub scroll_to_entry: Option<usize>,
    /// Input tokens of the most recent model request (assembled context size).
    pub context_tokens: Option<u64>,
    /// Maximum context window for the active endpoint/model, from config or
    /// provider metadata.
    pub context_window: Option<usize>,
    /// Token usage accumulated across model requests in the current/last turn.
    pub turn_usage: TokenUsage,
    pub turn_started: Option<Instant>,
    pub turn_elapsed: Option<Duration>,
    /// Tool cards started in the current (or last) turn, including nested
    /// Code Mode calls.
    pub turn_tool_calls: usize,
    /// Cumulative completed-turn metrics restored from and persisted to the
    /// session metadata.
    pub session_metrics: SessionMetrics,
}
/// Compact input/output token summary for status lines, or `None` when the
/// provider has not reported any usage.
pub(crate) fn token_summary(usage: &TokenUsage) -> Option<String> {
    match (usage.input_tokens, usage.output_tokens) {
        (None, None) => None,
        (input, output) => {
            let mut parts = Vec::new();
            if let Some(input) = input {
                parts.push(format!("↑{}", format_tokens(input)));
            }
            if let Some(output) = output {
                parts.push(format!("↓{}", format_tokens(output)));
            }
            Some(parts.join(" "))
        }
    }
}

/// Format a token count for compact display (`999`, `12.3k`, `1.2m`).
pub(crate) fn format_tokens(tokens: u64) -> String {
    fn trim_decimal(value: f64) -> String {
        let formatted = format!("{value:.1}");
        formatted
            .strip_suffix(".0")
            .map(str::to_string)
            .unwrap_or(formatted)
    }
    if tokens < 1_000 {
        tokens.to_string()
    } else if tokens < 1_000_000 {
        format!("{}k", trim_decimal(tokens as f64 / 1_000.0))
    } else {
        format!("{}m", trim_decimal(tokens as f64 / 1_000_000.0))
    }
}

/// Compact wall-clock label for turn runtimes.
pub(crate) fn format_duration(duration: Duration) -> String {
    if duration.as_secs_f64() < 1.0 {
        return format!("{}ms", duration.as_millis());
    }
    let secs = duration.as_secs_f64();
    if secs < 60.0 {
        format!("{secs:.1}s")
    } else {
        let minutes = duration.as_secs() / 60;
        let seconds = duration.as_secs() % 60;
        format!("{minutes}m {seconds:02}s")
    }
}

/// Extract fenced code block bodies from Markdown text, in order. An unclosed
/// fence (for example during streaming) still yields the collected lines.
pub(crate) fn extract_fenced_code_blocks(text: &str) -> Vec<String> {
    let mut blocks = Vec::new();
    let mut current: Vec<&str> = Vec::new();
    let mut in_code = false;
    for line in text.split('\n') {
        if line.trim_start().starts_with("```") {
            if in_code {
                blocks.push(current.join("\n"));
                current.clear();
                in_code = false;
            } else {
                in_code = true;
            }
            continue;
        }
        if in_code {
            current.push(line);
        }
    }
    if in_code && !current.is_empty() {
        blocks.push(current.join("\n"));
    }
    blocks
}

fn format_estimated_cost(cost: f64) -> String {
    if !cost.is_finite() || cost <= 0.0 {
        "~$0.00".into()
    } else if cost < 0.0001 {
        format!("~${cost:.6}")
    } else if cost < 0.01 {
        format!("~${cost:.4}")
    } else if cost < 1.0 {
        format!("~${cost:.3}")
    } else {
        format!("~${cost:.2}")
    }
}

impl TuiState {
    /// Pricing for the active endpoint, when it is a hosted model with known
    /// or configured rates.
    pub fn pricing(&self) -> Option<hilo_core::config::TokenPricing> {
        self.endpoints
            .iter()
            .find(|endpoint| endpoint.name == self.endpoint)
            .and_then(|endpoint| endpoint.pricing)
    }

    /// Estimated cost for an input/output token pair on the active endpoint.
    pub fn format_usage_cost(&self, input: u64, output: u64) -> Option<String> {
        let pricing = self.pricing()?;
        if input == 0 && output == 0 {
            return None;
        }
        Some(format_estimated_cost(pricing.estimate(input, output)))
    }

    /// Estimated cost of the current/last turn.
    pub fn turn_cost(&self) -> Option<String> {
        let input = self.turn_usage.input_tokens.unwrap_or(0);
        let output = self.turn_usage.output_tokens.unwrap_or(0);
        self.format_usage_cost(input, output)
    }

    /// Estimated cost across completed turns in this session.
    pub fn session_cost(&self) -> Option<String> {
        let metrics = &self.session_metrics;
        self.format_usage_cost(metrics.input_tokens, metrics.output_tokens)
    }

    /// Whether any tool call is currently executing.
    pub fn tool_running(&self) -> bool {
        self.entries.iter().any(|entry| entry.tool_running)
    }

    /// Queue the composer text while a turn is running. Slash commands still
    /// wait for an idle turn so they are not replayed unexpectedly.
    fn queue_prompt(&mut self) -> Action {
        let expanded = self.expand_pastes(&self.input);
        let prompt = expanded.trim().to_string();
        if prompt.is_empty() {
            return Action::None;
        }
        if prompt.starts_with('/') {
            self.status = "wait for the current turn to finish before running commands".into();
            return Action::None;
        }
        self.input.clear();
        self.cursor = 0;
        self.paste_chunks.clear();
        self.clear_composer_undo();
        self.reset_history_nav();
        self.palette_dismissed = true;
        self.cancel_armed = false;
        self.cancel_tool_armed = false;
        self.prompt_queue.push(prompt);
        self.status = format!(
            "queued message ({} waiting) · will send when the current turn ends",
            self.prompt_queue.len()
        );
        Action::None
    }

    /// Pop the next queued prompt and mark it as the active turn. Returns
    /// `None` when no prompt is waiting.
    pub fn pop_queued_prompt(&mut self) -> Option<String> {
        if self.prompt_queue.is_empty() {
            return None;
        }
        let prompt = self.prompt_queue.remove(0);
        self.record_prompt_history(&prompt);
        self.push_user(prompt.clone());
        self.running = true;
        self.status = "working…".into();
        self.turn_usage = TokenUsage::default();
        self.turn_started = Some(Instant::now());
        self.turn_elapsed = None;
        self.turn_tool_calls = 0;
        Some(prompt)
    }

    /// Record a submitted prompt at the end of history, ignoring consecutive
    /// duplicates and keeping the list bounded.
    fn record_prompt_history(&mut self, prompt: &str) {
        let prompt = prompt.trim();
        if prompt.is_empty() {
            return;
        }
        if self
            .prompt_history
            .last()
            .is_some_and(|last| last == prompt)
        {
            return;
        }
        self.prompt_history.push(prompt.to_string());
        const MAX_HISTORY: usize = 200;
        if self.prompt_history.len() > MAX_HISTORY {
            let overflow = self.prompt_history.len() - MAX_HISTORY;
            self.prompt_history.drain(..overflow);
        }
    }

    fn composer_snapshot(&self) -> ComposerSnapshot {
        ComposerSnapshot {
            input: self.input.clone(),
            cursor: self.cursor,
            paste_chunks: self.paste_chunks.clone(),
        }
    }

    fn restore_composer_snapshot(&mut self, snapshot: ComposerSnapshot) {
        self.input = snapshot.input;
        self.cursor = snapshot.cursor.min(self.input.chars().count());
        self.paste_chunks = snapshot.paste_chunks;
    }

    /// Save the current composer before a mutation. `kind` merges consecutive
    /// typing/deletion runs into a single undo entry; `None` always starts a
    /// new entry.
    fn record_composer_edit(&mut self, kind: Option<ComposerEditKind>) {
        let merge =
            kind.is_some() && kind == self.last_composer_edit && !self.undo_stack.is_empty();
        if !merge {
            self.undo_stack.push(self.composer_snapshot());
            if self.undo_stack.len() > MAX_COMPOSER_UNDO {
                let overflow = self.undo_stack.len() - MAX_COMPOSER_UNDO;
                self.undo_stack.drain(..overflow);
            }
        }
        self.redo_stack.clear();
        self.last_composer_edit = kind;
    }

    fn break_composer_edit(&mut self) {
        self.last_composer_edit = None;
    }

    fn clear_composer_undo(&mut self) {
        self.undo_stack.clear();
        self.redo_stack.clear();
        self.last_composer_edit = None;
    }

    fn undo_composer(&mut self) {
        let Some(previous) = self.undo_stack.pop() else {
            self.status = "nothing to undo".into();
            return;
        };
        let current = self.composer_snapshot();
        self.redo_stack.push(current);
        self.restore_composer_snapshot(previous);
        self.last_composer_edit = None;
        self.reset_history_nav();
        self.status = "undo".into();
    }

    fn redo_composer(&mut self) {
        let Some(next) = self.redo_stack.pop() else {
            self.status = "nothing to redo".into();
            return;
        };
        let current = self.composer_snapshot();
        self.undo_stack.push(current);
        if self.undo_stack.len() > MAX_COMPOSER_UNDO {
            let overflow = self.undo_stack.len() - MAX_COMPOSER_UNDO;
            self.undo_stack.drain(..overflow);
        }
        self.restore_composer_snapshot(next);
        self.last_composer_edit = None;
        self.reset_history_nav();
        self.status = "redo".into();
    }

    /// Drop placeholder chunks whose tokens are no longer present in the
    /// composer after an edit touched part of the token text.
    fn prune_paste_chunks(&mut self) {
        let input = &self.input;
        self.paste_chunks
            .retain(|chunk| input.contains(&chunk.token));
    }

    /// Move the cursor one word left (Ctrl/Alt+Left).
    fn move_cursor_word_left(&mut self) {
        let chars: Vec<char> = self.input.chars().collect();
        self.cursor = word_left_index(&chars, self.cursor);
        self.break_composer_edit();
    }

    /// Move the cursor one word right (Ctrl/Alt+Right).
    fn move_cursor_word_right(&mut self) {
        let chars: Vec<char> = self.input.chars().collect();
        self.cursor = word_right_index(&chars, self.cursor);
        self.break_composer_edit();
    }

    /// Delete from the cursor back to the start of the previous word.
    fn delete_word_before_cursor(&mut self) {
        let chars: Vec<char> = self.input.chars().collect();
        let start = word_left_index(&chars, self.cursor);
        if start >= self.cursor {
            return;
        }
        self.record_composer_edit(None);
        let bytes: Vec<usize> = self.input.char_indices().map(|(index, _)| index).collect();
        let start_byte = bytes.get(start).copied().unwrap_or(self.input.len());
        let end_byte = bytes.get(self.cursor).copied().unwrap_or(self.input.len());
        self.input.replace_range(start_byte..end_byte, "");
        self.cursor = start;
        self.prune_paste_chunks();
        self.reset_history_nav();
    }

    /// Delete from the cursor forward to the end of the next word.
    fn delete_word_after_cursor(&mut self) {
        let chars: Vec<char> = self.input.chars().collect();
        let end = word_right_index(&chars, self.cursor);
        if end <= self.cursor {
            return;
        }
        self.record_composer_edit(None);
        let bytes: Vec<usize> = self.input.char_indices().map(|(index, _)| index).collect();
        let start_byte = bytes.get(self.cursor).copied().unwrap_or(self.input.len());
        let end_byte = bytes.get(end).copied().unwrap_or(self.input.len());
        self.input.replace_range(start_byte..end_byte, "");
        self.prune_paste_chunks();
        self.reset_history_nav();
    }

    /// Delete the character after the cursor, treating a paste placeholder as
    /// one atomic unit when it starts at the cursor.
    fn delete_after_cursor(&mut self) {
        let byte = self.byte_index();
        let after = &self.input[byte..];
        if let Some(chunk) = self
            .paste_chunks
            .iter()
            .find(|chunk| after.starts_with(&chunk.token))
        {
            let token = chunk.token.clone();
            self.record_composer_edit(None);
            self.input.replace_range(byte..byte + token.len(), "");
            self.paste_chunks.retain(|chunk| chunk.token != token);
            self.reset_history_nav();
            return;
        }
        if byte >= self.input.len() {
            return;
        }
        self.record_composer_edit(Some(ComposerEditKind::Deleting));
        let n = self.input[byte..].chars().next().unwrap().len_utf8();
        self.input.replace_range(byte..byte + n, "");
        self.prune_paste_chunks();
        self.reset_history_nav();
    }

    /// Replace placeholder tokens in composer text with their full pasted
    /// contents, preserving order and any surrounding typed text.
    fn expand_pastes(&self, input: &str) -> String {
        let mut expanded = input.to_string();
        for chunk in &self.paste_chunks {
            expanded = expanded.replace(&chunk.token, &chunk.text);
        }
        expanded
    }

    /// Remove one placeholder token immediately before the composer cursor.
    /// Returns `true` when a token was deleted so callers skip normal
    /// character deletion.
    fn remove_paste_token_before_cursor(&mut self) -> bool {
        let index = self.byte_index();
        let before = &self.input[..index];
        let Some(chunk) = self
            .paste_chunks
            .iter()
            .find(|chunk| before.ends_with(&chunk.token))
        else {
            return false;
        };
        let token = chunk.token.clone();
        let token_chars = token.chars().count();
        self.input.truncate(index - token.len());
        self.cursor = self.cursor.saturating_sub(token_chars);
        self.paste_chunks.retain(|chunk| chunk.token != token);
        true
    }

    /// Insert arbitrary pasted text at the composer cursor. Small pastes stay
    /// inline; large pastes become placeholder tokens that expand on submit.
    fn insert_composer_paste(&mut self, text: &str) {
        self.record_composer_edit(None);
        let lines = text.split('\n').count();
        let chars = text.chars().count();
        let large = chars >= LARGE_PASTE_CHARS || lines >= LARGE_PASTE_LINES;
        let inserted = if large {
            let index = self
                .paste_chunks
                .iter()
                .filter_map(|chunk| {
                    chunk
                        .token
                        .strip_prefix("[Pasted text #")?
                        .split_once(' ')
                        .and_then(|(number, _)| number.parse::<usize>().ok())
                })
                .max()
                .unwrap_or(0)
                + 1;
            let token = paste_token(index, text);
            self.paste_chunks.push(PastedChunk {
                token: token.clone(),
                text: text.to_string(),
            });
            self.status = format!(
                "pasted {lines} line(s), {} chars as {} · expands on send",
                format_tokens(chars as u64),
                token
            );
            token
        } else {
            text.to_string()
        };
        self.reset_history_nav();
        let index = self.byte_index();
        self.input.insert_str(index, &inserted);
        self.cursor += inserted.chars().count();
        self.palette_selected = 0;
        self.palette_dismissed = false;
    }

    /// Handle a terminal paste event in whichever text field is active.
    /// Composer pastes preserve multiline text; modal single-line inputs get
    /// newlines flattened and other modals ignore paste entirely.
    pub fn paste_text(&mut self, raw: &str) {
        let normalized = normalize_pasted_text(raw);
        if normalized.is_empty() {
            return;
        }
        if normalized.chars().count() > MAX_PASTE_CHARS {
            self.status = format!(
                "paste ignored: {} chars exceeds the {} char limit",
                normalized.chars().count(),
                MAX_PASTE_CHARS
            );
            return;
        }

        if self.pending.is_some() {
            return;
        }
        if self.question.is_some() {
            let flattened = single_line_paste(&normalized);
            if let Some(question) = self.question.as_mut()
                && question.editing
            {
                for character in flattened.chars() {
                    if question.input.chars().count() >= 500 {
                        break;
                    }
                    let index = question
                        .input
                        .char_indices()
                        .nth(question.cursor)
                        .map(|(index, _)| index)
                        .unwrap_or(question.input.len());
                    question.input.insert(index, character);
                    question.cursor += 1;
                }
                question.notice = None;
            }
            return;
        }
        if self.search_open {
            self.search_query.push_str(&single_line_paste(&normalized));
            self.update_search_live();
            return;
        }
        if self.git_modal.is_some() || self.diff_entry.is_some() {
            return;
        }
        if self.rename.is_some() {
            let flattened = single_line_paste(&normalized);
            if let Some(rename) = self.rename.as_mut() {
                let index = rename
                    .input
                    .char_indices()
                    .nth(rename.cursor)
                    .map(|(index, _)| index)
                    .unwrap_or(rename.input.len());
                rename.input.insert_str(index, &flattened);
                rename.cursor += flattened.chars().count();
            }
            return;
        }
        if self.mcp_open
            || self.help_open
            || self.status_open
            || self.tasks_open
            || self.permissions_modal.is_some()
        {
            return;
        }
        if self.session_picker_open {
            if self.session_picker_filtering && self.session_delete_confirm.is_none() {
                self.session_filter
                    .push_str(&single_line_paste(&normalized));
                self.session_picker_selected = 0;
            }
            return;
        }
        if self.model_picker_open || self.fork_picker_open {
            return;
        }
        if self.settings.open {
            if self.settings.editing.is_none() {
                return;
            }
            let kind = self.settings.field().kind();
            let Some(editing) = self.settings.editing.as_mut() else {
                return;
            };
            let flattened = single_line_paste(&normalized);
            match kind {
                SettingKind::Number => {
                    editing.extend(flattened.chars().filter(char::is_ascii_digit));
                }
                SettingKind::Text => {
                    editing.extend(flattened.chars().filter(|c| !c.is_control()));
                }
                SettingKind::Bool | SettingKind::Choice => {}
            }
            return;
        }
        if let Some(prompt) = self.auth_prompt.as_mut() {
            if !matches!(prompt.prompt, AuthPrompt::Select { .. }) {
                let flattened = single_line_paste(&normalized);
                prompt
                    .input
                    .extend(flattened.chars().filter(|c| !c.is_control()));
            }
            return;
        }

        self.insert_composer_paste(&normalized);
    }

    /// Drop history browsing state after the composer is edited or submitted.
    fn reset_history_nav(&mut self) {
        self.history_index = None;
        self.history_draft.clear();
    }

    fn has_focusable_transcript_entries(&self) -> bool {
        self.entries.iter().any(|entry| {
            matches!(entry.speaker, Speaker::Tool)
                || (self.show_reasoning && matches!(entry.speaker, Speaker::Reasoning))
        })
    }

    /// Select the first tool/reasoning card for keyboard navigation.
    fn focus_transcript(&mut self) -> bool {
        let Some(index) = self.entries.iter().position(|entry| {
            matches!(entry.speaker, Speaker::Tool)
                || (self.show_reasoning && matches!(entry.speaker, Speaker::Reasoning))
        }) else {
            return false;
        };
        self.transcript_focus = true;
        self.focused_entry = index;
        true
    }

    fn recall_history(&mut self, older: bool) {
        let single_line = !self.input.contains('\n');
        if !single_line {
            return;
        }
        if self.prompt_history.is_empty() {
            return;
        }
        if older {
            match self.history_index {
                None => {
                    self.record_composer_edit(None);
                    self.history_draft = self.input.clone();
                    let index = self.prompt_history.len() - 1;
                    self.history_index = Some(index);
                    self.input = self.prompt_history[index].clone();
                }
                Some(0) => return,
                Some(index) => {
                    self.record_composer_edit(None);
                    self.history_index = Some(index - 1);
                    self.input = self.prompt_history[index - 1].clone();
                }
            }
        } else {
            let Some(index) = self.history_index else {
                return;
            };
            if index + 1 < self.prompt_history.len() {
                self.record_composer_edit(None);
                self.history_index = Some(index + 1);
                self.input = self.prompt_history[index + 1].clone();
            } else {
                self.record_composer_edit(None);
                self.history_index = None;
                self.input = std::mem::take(&mut self.history_draft);
            }
        }
        self.cursor = self.input.chars().count();
        self.palette_dismissed = true;
        self.status = match self.history_index {
            Some(index) => format!(
                "history {}/{} · ↑/↓ browse · Esc clear",
                index + 1,
                self.prompt_history.len()
            ),
            None => "draft restored".into(),
        };
    }

    /// Whether a transcript search query is currently active.
    pub fn search_active(&self) -> bool {
        !self.search_query.trim().is_empty()
    }

    /// Open the search prompt (Ctrl+F). Clears any previous search.
    fn open_search(&mut self) {
        self.search_open = true;
        self.search_query.clear();
        self.search_matches.clear();
        self.search_match_index = 0;
        self.transcript_focus = false;
        self.palette_dismissed = true;
        self.cancel_armed = false;
        self.cancel_tool_armed = false;
        self.status = "search transcript".into();
    }

    fn search_matches_for(&self, query: &str) -> Vec<usize> {
        let query = query.trim().to_lowercase();
        if query.is_empty() {
            return Vec::new();
        }
        self.entries
            .iter()
            .enumerate()
            .filter(|(_, entry)| entry.text.to_lowercase().contains(&query))
            .map(|(index, _)| index)
            .collect()
    }

    /// Recompute live matches while typing in the search prompt.
    fn update_search_live(&mut self) {
        self.search_matches = self.search_matches_for(&self.search_query);
        self.search_match_index = 0;
        self.scroll_to_entry = self.search_matches.first().copied();
    }

    /// Commit a query (from `/find` or the search prompt), compute matches,
    /// and jump to the first hit.
    fn apply_search(&mut self, query: &str) {
        self.search_query = query.trim().to_string();
        self.search_matches = self.search_matches_for(&self.search_query);
        self.search_match_index = 0;
        if let Some(&index) = self.search_matches.first() {
            self.scroll_to_entry = Some(index);
            self.status = format!(
                "match 1/{} · n/N next/prev · Esc clear",
                self.search_matches.len()
            );
        } else if self.search_query.is_empty() {
            self.status = "search cleared".into();
        } else {
            self.status = format!("no matches for \"{}\"", self.search_query);
        }
    }

    /// Cycle through active search hits, wrapping at either end.
    fn cycle_search(&mut self, forward: bool) {
        if self.search_matches.is_empty() {
            self.status = if self.search_active() {
                format!("no matches for \"{}\"", self.search_query.trim())
            } else {
                "no active search · Ctrl+F or /find <text>".into()
            };
            return;
        }
        let count = self.search_matches.len();
        self.search_match_index = if forward {
            (self.search_match_index + 1) % count
        } else {
            (self.search_match_index + count - 1) % count
        };
        let entry = self.search_matches[self.search_match_index];
        self.scroll_to_entry = Some(entry);
        self.status = format!(
            "match {}/{} · n/N next/prev · Esc clear",
            self.search_match_index + 1,
            count
        );
    }

    fn clear_search(&mut self) {
        self.search_open = false;
        self.search_query.clear();
        self.search_matches.clear();
        self.search_match_index = 0;
        self.status = "search cleared".into();
    }

    fn search_key(&mut self, k: KeyEvent) -> Action {
        if let Some(action) =
            crate::tui::keymap::global_action(k, self.running, &self.settings.values.keybindings)
        {
            return action;
        }
        match k.code {
            KeyCode::Esc => {
                self.clear_search();
                Action::None
            }
            KeyCode::Enter => {
                self.search_open = false;
                let query = self.search_query.clone();
                self.apply_search(&query);
                Action::None
            }
            KeyCode::Up => {
                self.cycle_search(false);
                Action::None
            }
            KeyCode::Down | KeyCode::Tab => {
                self.cycle_search(true);
                Action::None
            }
            KeyCode::Backspace => {
                self.search_query.pop();
                self.update_search_live();
                Action::None
            }
            KeyCode::Char('u') | KeyCode::Char('U')
                if k.modifiers.contains(KeyModifiers::CONTROL) =>
            {
                self.search_query.clear();
                self.update_search_live();
                Action::None
            }
            KeyCode::Char(character)
                if !k
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
            {
                self.search_query.push(character);
                self.update_search_live();
                Action::None
            }
            _ => Action::None,
        }
    }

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
            tasks_open: false,
            tasks: Vec::new(),
            tasks_selected: 0,
            settings: SettingsState::new(EditableSettings::default()),
            endpoints: Vec::new(),
            palette_selected: 0,
            palette_dismissed: false,
            show_reasoning: false,
            sidebar_open: true,
            model_picker_open: false,
            model_picker_selected: 0,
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
        };
        let mut tool_commands = std::collections::HashMap::new();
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
                }
            }
        }
        for e in &s.entries {
            match &e.kind {
                EntryKind::User { content } => {
                    x.entries.push(TranscriptEntry::new(Speaker::User, content))
                }
                EntryKind::Assistant { content, .. } if !content.trim().is_empty() => x
                    .entries
                    .push(TranscriptEntry::new(Speaker::Assistant, content)),
                EntryKind::Reasoning { content } if !content.trim().is_empty() => x
                    .entries
                    .push(TranscriptEntry::new(Speaker::Reasoning, content)),
                EntryKind::ToolResult {
                    tool_call_id,
                    tool_name,
                    content,
                    is_error,
                    ..
                } => {
                    let mut t = TranscriptEntry::new(
                        Speaker::Tool,
                        format!("{tool_name}\n{}", preview(content)),
                    );
                    let cancelled = *is_error
                        && (content.trim() == "cancelled"
                            || content
                                .trim_start()
                                .starts_with("tool call cancelled by user"));
                    t.tool_cancelled = cancelled;
                    t.tool_error = *is_error && !cancelled;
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
    fn clamp_session_picker_selection(&mut self) {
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
            Err(error) => self.models_error = Some(error.to_string()),
        }
        self.model_picker_selected = self
            .models
            .iter()
            .position(|model| model == &self.model)
            .unwrap_or(0);
    }

    pub fn endpoint_provider(&self) -> Option<&str> {
        self.endpoints
            .iter()
            .find(|endpoint| endpoint.name == self.endpoint)
            .map(|endpoint| endpoint.provider.as_str())
    }

    pub fn open_question(
        &mut self,
        request: QuestionRequest,
        respond: oneshot::Sender<Option<QuestionResponse>>,
    ) {
        self.question = Some(PendingQuestion::new(request, respond));
        self.palette_dismissed = true;
    }

    pub fn close_question(&mut self, request_id: &str) {
        if self
            .question
            .as_ref()
            .is_some_and(|pending| pending.request.id == request_id)
        {
            self.question = None;
        }
    }

    pub fn open_auth_prompt(
        &mut self,
        prompt: AuthPrompt,
        respond: oneshot::Sender<hilo_core::Result<String>>,
    ) {
        let selected = match &prompt {
            AuthPrompt::Select {
                options, default, ..
            } => default
                .as_deref()
                .and_then(|default| options.iter().position(|option| option.id == default))
                .unwrap_or(0),
            _ => 0,
        };
        self.auth_prompt = Some(PendingAuthPrompt {
            prompt,
            input: String::new(),
            selected,
            respond,
        });
    }

    pub fn auth_finished(&mut self, result: hilo_core::Result<LoginOutcome>) {
        self.auth_busy = false;
        match result {
            Ok(outcome) => {
                self.status = format!("logged in to {}", outcome.name);
            }
            Err(error) => {
                self.status = format!("login failed: {error}");
                self.entries.push(TranscriptEntry::new(
                    Speaker::Error,
                    format!("login failed: {error}"),
                ));
            }
        }
    }

    pub fn update_finished(&mut self, result: hilo_core::Result<hilo_core::update::UpdateOutcome>) {
        self.update_busy = false;
        match result {
            Ok(outcome) => {
                let message = if let Some(tag) = outcome.release_tag.as_deref() {
                    format!(
                        "updated Hilo to release {tag} at {}",
                        outcome.binary.display()
                    )
                } else {
                    match (outcome.changed, outcome.short_commit()) {
                        (true, Some(commit)) => format!(
                            "updated Hilo to {commit} and rebuilt {}",
                            outcome.binary.display()
                        ),
                        (false, Some(commit)) => format!(
                            "Hilo is already up to date ({commit}); rebuilt {}",
                            outcome.binary.display()
                        ),
                        (_, None) => format!("rebuilt Hilo at {}", outcome.binary.display()),
                    }
                };
                self.status = message.clone();
                self.entries
                    .push(TranscriptEntry::new(Speaker::System, message));
            }
            Err(error) => {
                let message = error.to_string();
                self.status = message.clone();
                self.entries
                    .push(TranscriptEntry::new(Speaker::Error, message));
            }
        }
    }

    pub fn logout_finished(&mut self, result: hilo_core::Result<(String, bool)>) {
        match result {
            Ok((provider, true)) => {
                self.status = format!("logged out of {provider}");
                self.entries.push(TranscriptEntry::new(
                    Speaker::System,
                    format!("Logged out of {provider}"),
                ));
            }
            Ok((provider, false)) => {
                self.status = format!("{provider} had no stored credential");
            }
            Err(error) => {
                self.status = format!("logout failed: {error}");
                self.entries
                    .push(TranscriptEntry::new(Speaker::Error, error.to_string()));
            }
        }
    }

    pub fn auth_event(&mut self, event: AuthEvent) {
        match event {
            AuthEvent::Url { url, instructions } => {
                let mut text = String::new();
                if let Some(instructions) = instructions {
                    text.push_str(&instructions);
                    text.push('\n');
                }
                text.push_str(&url);
                self.entries
                    .push(TranscriptEntry::new(Speaker::System, text));
                self.status = "complete sign-in in your browser".to_string();
            }
            AuthEvent::DeviceCode {
                user_code,
                verification_uri,
                expires_in_seconds,
                ..
            } => {
                let mut text = format!("Open {verification_uri} and enter code: {user_code}");
                if let Some(seconds) = expires_in_seconds {
                    text.push_str(&format!("\nCode expires in {seconds} seconds."));
                }
                self.entries
                    .push(TranscriptEntry::new(Speaker::System, text));
                self.status = "waiting for device authorization".to_string();
            }
            AuthEvent::Progress(message) => self.status = message,
            AuthEvent::Info(message) => {
                self.status = message.clone();
                self.entries
                    .push(TranscriptEntry::new(Speaker::System, message));
            }
        }
    }
    pub fn palette_visible(&self) -> bool {
        !self.palette_dismissed && !self.suggestions().is_empty()
    }

    fn accept_suggestion(&mut self, suggestion: &Suggestion) {
        self.record_composer_edit(None);
        self.input = suggestion.completion.clone();
        self.cursor = suggestion
            .cursor
            .unwrap_or_else(|| self.input.chars().count());
        self.palette_selected = 0;
        self.reset_history_nav();
    }
    pub fn palette_title(&self) -> &'static str {
        if self
            .suggestions()
            .first()
            .is_some_and(|suggestion| suggestion.kind == SuggestionKind::File)
        {
            " Files "
        } else {
            " Commands "
        }
    }

    pub fn suggestions(&self) -> Vec<Suggestion> {
        if self.settings.open
            || self.pending.is_some()
            || self.question.is_some()
            || self.auth_prompt.is_some()
            || self.session_picker_open
            || self.fork_picker_open
            || self.help_open
            || self.tasks_open
            || self.git_modal.is_some()
            || self.permissions_modal.is_some()
        {
            return Vec::new();
        }
        let text = self.input.trim_start();
        if let Some(rest) = text.strip_prefix('/') {
            return self.slash_suggestions(rest);
        }
        self.mention_suggestions()
    }

    fn slash_suggestions(&self, rest: &str) -> Vec<Suggestion> {
        if let Some(prefix) = rest.strip_prefix("model ") {
            return self
                .endpoints
                .iter()
                .filter(|e| e.name.starts_with(prefix.trim()))
                .map(|e| Suggestion {
                    label: e.name.clone(),
                    completion: format!("/model {} ", e.name),
                    detail: format!("{}/{}", e.provider, e.model),
                    kind: SuggestionKind::Command,
                    cursor: None,
                })
                .collect();
        }
        if let Some(prefix) = rest.strip_prefix("login ") {
            let typed = prefix.trim();
            let exact_argument = hilo_core::auth::canonical_provider(typed).is_some();
            return PROVIDERS
                .iter()
                .filter(|spec| {
                    spec.id.starts_with(typed)
                        || spec.aliases.iter().any(|alias| alias.starts_with(typed))
                })
                .map(|spec| Suggestion {
                    label: spec.id.to_string(),
                    completion: if exact_argument {
                        format!("/login {typed} ")
                    } else {
                        format!("/login {} ", spec.id)
                    },
                    detail: spec.name.to_string(),
                    kind: SuggestionKind::Command,
                    cursor: None,
                })
                .collect();
        }
        if let Some(prefix) = rest.strip_prefix("logout ") {
            let typed = prefix.trim();
            let exact_argument = hilo_core::auth::canonical_provider(typed).is_some();
            return PROVIDERS
                .iter()
                .filter(|spec| {
                    spec.id.starts_with(typed)
                        || spec.aliases.iter().any(|alias| alias.starts_with(typed))
                })
                .map(|spec| Suggestion {
                    label: spec.id.to_string(),
                    completion: if exact_argument {
                        format!("/logout {typed} ")
                    } else {
                        format!("/logout {} ", spec.id)
                    },
                    detail: spec.name.to_string(),
                    kind: SuggestionKind::Command,
                    cursor: None,
                })
                .collect();
        }
        if let Some(typed_path) = rest.strip_prefix("cd ") {
            return self.directory_suggestions(typed_path);
        }
        if let Some(prefix) = rest.strip_prefix("skills ") {
            if prefix.contains(char::is_whitespace) {
                return Vec::new();
            }
            return self
                .skill_commands
                .iter()
                .filter(|(name, _)| name.starts_with(prefix))
                .map(|(name, description)| Suggestion {
                    label: format!("/skills {name}"),
                    completion: format!("/skills {name} "),
                    detail: description.clone(),
                    kind: SuggestionKind::Command,
                    cursor: None,
                })
                .collect();
        }
        if rest.contains(char::is_whitespace) {
            return Vec::new();
        }
        [
            ("/help", "show commands"),
            ("/model", "switch endpoint or model"),
            (
                "/subagent",
                "run a subagent: /subagent [--bg] [@server[/model]] <prompt>",
            ),
            ("/tasks", "inspect or cancel background subagent tasks"),
            ("/server", "add or remove Ollama server IPs"),
            ("/mcp", "list and enable or disable MCP tools"),
            (
                "/skills",
                "open the skills picker; run with /skills <name> <request>",
            ),
            ("/reload", "rescan instruction files and skills"),
            (
                "/init",
                "create a starter AGENTS.md from the project layout",
            ),
            ("/pin", "include a repository file in project instructions"),
            (
                "/unpin",
                "remove a repository file from pinned instructions",
            ),
            ("/update", "pull latest Hilo source and rebuild the binary"),
            ("/undo", "restore files changed in the previous turn"),
            (
                "/cd",
                "switch project directory; type a path to browse subfolders",
            ),
            ("/login", "log in to a provider"),
            ("/logout", "remove a stored credential"),
            ("/settings", "edit settings"),
            ("/new", "start a new session"),
            (
                "/sessions",
                "restore a saved session, or search with /sessions <text>",
            ),
            ("/resume", "restore a saved session"),
            ("/rename", "set the session title"),
            ("/export", "export the session as JSON"),
            ("/import", "import a session archive"),
            ("/fork", "fork the current session"),
            ("/compact", "summarize active context"),
            ("/diff", "open the latest tool diff"),
            ("/git", "show git status and diff (UI only)"),
            ("/permissions", "inspect policy and manage session grants"),
            ("/status", "show session metrics and live status"),
            ("/copy", "copy latest reply, or /copy code [n]"),
            ("/find", "search transcript text; n/N cycles matches"),
            ("/clear", "clear transcript"),
            ("/reasoning", "toggle reasoning"),
            ("/quit", "exit Hilo"),
        ]
        .into_iter()
        .filter(|(name, _)| name.strip_prefix('/').unwrap_or(name).starts_with(rest))
        .map(|(label, detail)| Suggestion {
            label: label.into(),
            completion: format!("{label} "),
            detail: detail.into(),
            kind: SuggestionKind::Command,
            cursor: None,
        })
        .collect()
    }

    /// Refresh the cached file list used by `@file` mention completion.
    pub fn refresh_project_files(&mut self) {
        self.project_files = hilo_core::project::list_files(Path::new(&self.project));
    }

    /// Current `@mention` token around the cursor: (start, end, prefix after `@`).
    fn mention_token(&self) -> Option<(usize, usize, String)> {
        let chars: Vec<char> = self.input.chars().collect();
        let cursor = self.cursor.min(chars.len());
        let mut start = cursor;
        while start > 0 && !chars[start - 1].is_whitespace() {
            start -= 1;
        }
        if chars.get(start) != Some(&'@') {
            return None;
        }
        let mut end = cursor;
        while end < chars.len() && !chars[end].is_whitespace() {
            end += 1;
        }
        let prefix: String = chars[start + 1..end].iter().collect();
        if prefix.starts_with('@') {
            return None;
        }
        Some((start, end, prefix))
    }

    fn mention_suggestions(&self) -> Vec<Suggestion> {
        let Some((start, end, prefix)) = self.mention_token() else {
            return Vec::new();
        };
        let needle = prefix.to_lowercase();
        let mut matches: Vec<(u8, &String)> = self
            .project_files
            .iter()
            .filter_map(|path| {
                if needle.is_empty() {
                    return Some((0, path));
                }
                let lower = path.to_lowercase();
                let file_name = lower.rsplit('/').next().unwrap_or(&lower);
                if lower.starts_with(&needle) {
                    Some((0, path))
                } else if file_name.starts_with(&needle) {
                    Some((1, path))
                } else if lower.contains(&needle) {
                    Some((2, path))
                } else {
                    None
                }
            })
            .collect();
        matches.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(b.1)));
        matches.truncate(50);

        let chars: Vec<char> = self.input.chars().collect();
        let before: String = chars[..start].iter().collect();
        let after: String = chars[end..].iter().collect();
        let after = after.trim_start();
        matches
            .into_iter()
            .map(|(_, path)| {
                let mention = if path.chars().any(char::is_whitespace) {
                    format!("@\"{path}\"")
                } else {
                    format!("@{path}")
                };
                let completion = format!("{before}{mention} {after}");
                let cursor = before.chars().count() + mention.chars().count() + 1;
                Suggestion {
                    label: path.clone(),
                    completion,
                    detail: "file".into(),
                    kind: SuggestionKind::File,
                    cursor: Some(cursor),
                }
            })
            .collect()
    }

    fn directory_suggestions(&self, typed: &str) -> Vec<Suggestion> {
        let typed = typed.trim();
        let typed = typed.strip_prefix('"').unwrap_or(typed);
        let typed = typed.strip_suffix('"').unwrap_or(typed);
        let typed = typed.strip_prefix('\'').unwrap_or(typed);
        let typed = typed.strip_suffix('\'').unwrap_or(typed);
        let (parent, prefix) = if typed == "~" {
            ("~/", "")
        } else {
            match typed.rfind('/') {
                Some(index) => (&typed[..=index], &typed[index + 1..]),
                None => ("", typed),
            }
        };

        let parent_path = if parent == "~" || parent.starts_with("~/") {
            let Some(home) = dirs::home_dir() else {
                return Vec::new();
            };
            if parent == "~" {
                home
            } else {
                home.join(parent.trim_start_matches("~/"))
            }
        } else if Path::new(parent).is_absolute() {
            PathBuf::from(parent)
        } else {
            Path::new(&self.project).join(parent)
        };

        let Ok(entries) = fs::read_dir(parent_path) else {
            return Vec::new();
        };
        let mut names = entries
            .filter_map(|entry| entry.ok())
            .filter_map(|entry| {
                let name = entry.file_name().into_string().ok()?;
                if !name.starts_with(prefix)
                    || (name.starts_with('.') && !prefix.starts_with('.'))
                    || !entry.path().is_dir()
                {
                    return None;
                }
                Some(name)
            })
            .collect::<Vec<_>>();
        names.sort_unstable();

        names
            .into_iter()
            .map(|name| {
                let path = format!("{parent}{name}/");
                let argument = if path.chars().any(char::is_whitespace) {
                    format!("\"{path}\"")
                } else {
                    path.clone()
                };
                Suggestion {
                    label: format!("{name}/"),
                    completion: format!("/cd {argument}"),
                    detail: "directory".into(),
                    kind: SuggestionKind::Command,
                    cursor: None,
                }
            })
            .collect()
    }
    /// Latest assistant response: the in-flight stream when present, otherwise
    /// the most recent completed assistant entry.
    pub fn latest_assistant_text(&self) -> Option<String> {
        if !self.streaming.trim().is_empty() {
            return Some(self.streaming.clone());
        }
        self.entries
            .iter()
            .rev()
            .find(|entry| entry.speaker == Speaker::Assistant && !entry.text.trim().is_empty())
            .map(|entry| entry.text.clone())
    }

    /// Resolve `/copy [entry-number | code [n]]`: no argument copies the
    /// latest assistant reply; `code [n]` copies the latest (or nth newest)
    /// fenced code block; a 1-based number copies that visible transcript
    /// entry.
    fn copy_command(&mut self, argument: Option<&str>) -> Action {
        let argument = argument.map(str::trim).filter(|value| !value.is_empty());
        match argument {
            None if self.selected_entries.is_some() => match self.selected_text() {
                Some(text) => Action::Copy(text),
                None => {
                    self.status = "selected transcript entries have no text".into();
                    Action::None
                }
            },
            None | Some("last") => match self.latest_assistant_text() {
                Some(text) => Action::Copy(text),
                None => {
                    self.status = "nothing to copy".into();
                    Action::None
                }
            },
            Some("code" | "block") => self.copy_code_block_command(None),
            Some(raw) if raw.starts_with("code ") || raw.starts_with("block ") => {
                let rest = raw
                    .split_once(' ')
                    .map(|(_, rest)| rest.trim())
                    .unwrap_or("");
                if rest.is_empty() {
                    self.copy_code_block_command(None)
                } else {
                    self.copy_code_block_command(Some(rest))
                }
            }
            Some(raw) => match raw.parse::<usize>() {
                Ok(number) if number > 0 => match self.entries.get(number - 1) {
                    Some(entry) if !entry.text.trim().is_empty() => {
                        Action::Copy(entry.text.clone())
                    }
                    Some(_) => {
                        self.status = format!("entry {number} has no text to copy");
                        Action::None
                    }
                    None => {
                        self.status = format!(
                            "entry {number} is out of range; transcript has {} entries",
                            self.entries.len()
                        );
                        Action::None
                    }
                },
                _ => {
                    self.status = "usage: /copy [entry-number | code [n]]".into();
                    Action::None
                }
            },
        }
    }

    /// Copy the newest fenced code block (or the nth newest when `index` is
    /// given) from the transcript or the in-progress stream.
    fn copy_code_block_command(&mut self, index: Option<&str>) -> Action {
        let which = match index {
            None => 1usize,
            Some(raw) => match raw.trim().parse::<usize>() {
                Ok(value) if value > 0 => value,
                _ => {
                    self.status = "usage: /copy code [n]".into();
                    return Action::None;
                }
            },
        };
        let mut blocks = Vec::new();
        for entry in &self.entries {
            if matches!(entry.speaker, Speaker::Assistant | Speaker::System) {
                blocks.extend(extract_fenced_code_blocks(&entry.text));
            }
        }
        if !self.streaming.trim().is_empty() {
            blocks.extend(extract_fenced_code_blocks(&self.streaming));
        }
        if blocks.is_empty() {
            self.status = "no fenced code block in transcript".into();
            return Action::None;
        }
        if which > blocks.len() {
            self.status = format!(
                "code block {which} is out of range; transcript has {} code block(s)",
                blocks.len()
            );
            return Action::None;
        }
        let block = blocks[blocks.len() - which].clone();
        self.status = format!("copying code block {which} of {}…", blocks.len());
        Action::Copy(block)
    }

    fn toggle_reasoning(&mut self) {
        self.show_reasoning = !self.show_reasoning;
        self.status = format!(
            "reasoning {}",
            if self.show_reasoning { "on" } else { "off" }
        );
    }

    fn submit_or_command(&mut self) -> Action {
        let expanded = self.expand_pastes(&self.input);
        let prompt = expanded.trim().to_string();
        if prompt.is_empty() {
            return Action::None;
        }
        self.input.clear();
        self.cursor = 0;
        self.paste_chunks.clear();
        self.clear_composer_undo();
        self.reset_history_nav();
        self.cancel_armed = false;
        self.cancel_tool_armed = false;
        if let Some(rest) = prompt.strip_prefix('/') {
            let rest = rest.trim();
            let (name, argument) = match rest.split_once(char::is_whitespace) {
                Some((name, argument)) => (name, argument.trim()),
                None => (rest, ""),
            };
            let argument = (!argument.is_empty()).then(|| argument.to_string());
            match name {
                "help" | "h" | "?" => {
                    self.help_open = true;
                    self.help_scroll = 0;
                    self.palette_dismissed = true;
                    return Action::None;
                }
                "status" | "metrics" => {
                    if argument.is_some() {
                        self.status = "usage: /status".into();
                        return Action::None;
                    }
                    self.status_open = true;
                    self.status_scroll = 0;
                    self.palette_dismissed = true;
                    self.cancel_armed = false;
                    self.cancel_tool_armed = false;
                    return Action::None;
                }
                "settings" | "config" => {
                    self.settings.open = true;
                    return Action::None;
                }
                "find" => {
                    match argument {
                        Some(query) => self.apply_search(&query),
                        None => self.open_search(),
                    }
                    return Action::None;
                }
                "clear" => {
                    self.entries.clear();
                    self.transcript_cache.borrow_mut().invalidate();
                    return Action::None;
                }
                "reasoning" | "think" => {
                    self.toggle_reasoning();
                    return Action::None;
                }
                "login" => return Action::Login(argument),
                "logout" => return Action::Logout(argument),
                "quit" => return Action::Quit,
                "new" => return Action::NewSession,
                "sessions" => {
                    return match argument {
                        Some(query) => Action::SearchSessions(query),
                        None => Action::OpenSessions,
                    };
                }
                "resume" => {
                    return match argument {
                        Some(id) => Action::ResumeSession(id),
                        None => Action::OpenSessions,
                    };
                }
                "rename" => {
                    let Some(title) = argument else {
                        self.open_rename(None);
                        return Action::None;
                    };
                    return Action::RenameSession(title);
                }
                "export" => return Action::ExportSession(argument.unwrap_or_default()),
                "compact" => return Action::Compact(argument),
                "copy" => return self.copy_command(argument.as_deref()),
                "skills" => {
                    if argument.is_none() {
                        self.resource_skills_tab = true;
                        self.resource_filter.clear();
                        self.mcp_selected = 0;
                        return Action::McpCatalog;
                    }
                    // With arguments, submit `/skills <name> [request]` so the
                    // core expands the discovered skill for this turn.
                }
                "git" => {
                    if argument.is_some() {
                        self.status = "usage: /git".into();
                        return Action::None;
                    }
                    return Action::OpenGit;
                }
                "permissions" | "perms" => {
                    if argument.is_some() {
                        self.status = "usage: /permissions".into();
                        return Action::None;
                    }
                    return Action::OpenPermissions;
                }
                "diff" => {
                    let entry = if let Some(raw) = argument.as_deref() {
                        match raw.parse::<usize>() {
                            Ok(number) if number > 0 => number - 1,
                            _ => {
                                self.status = "usage: /diff [entry-number]".into();
                                return Action::None;
                            }
                        }
                    } else if let Some(index) = self
                        .entries
                        .iter()
                        .rposition(|entry| entry.ui_detail.is_some())
                    {
                        index
                    } else {
                        self.status = "no diff available in this transcript".into();
                        return Action::None;
                    };
                    if self
                        .entries
                        .get(entry)
                        .is_some_and(|item| item.ui_detail.is_some())
                    {
                        self.diff_entry = Some(entry);
                        self.diff_scroll = 0;
                    } else {
                        self.status = format!("entry {} has no diff", entry + 1);
                    }
                    return Action::None;
                }
                "mcp" => {
                    self.resource_skills_tab = false;
                    self.resource_filter.clear();
                    let Some(argument) = argument else {
                        return Action::McpCatalog;
                    };
                    let mut parts = argument.splitn(2, char::is_whitespace);
                    let verb = parts.next().unwrap_or_default();
                    let tool = parts.next().unwrap_or_default().trim();
                    if verb == "import-codex" && tool.is_empty() {
                        return Action::McpImportCodex;
                    }
                    if verb == "setup" && !tool.is_empty() {
                        return Action::McpSetup(tool.to_owned());
                    }
                    if tool.is_empty() || !matches!(verb, "on" | "off") {
                        self.status =
                            "usage: /mcp [on|off <server__tool> | setup <service> | import-codex]"
                                .into();
                        return Action::None;
                    }
                    return Action::McpToggle {
                        name: tool.to_string(),
                        enabled: verb == "on",
                    };
                }
                "reload" => {
                    if argument.is_some() {
                        self.status = "usage: /reload".into();
                        return Action::None;
                    }
                    return Action::ReloadResources;
                }
                "init" => {
                    if argument.is_some() {
                        self.status = "usage: /init".into();
                        return Action::None;
                    }
                    return Action::InitInstructions;
                }
                "pin" => {
                    let Some(path) = argument else {
                        self.status = "usage: /pin <path>".into();
                        return Action::None;
                    };
                    return Action::PinFile(path);
                }
                "unpin" => {
                    let Some(path) = argument else {
                        self.status = "usage: /unpin <path>".into();
                        return Action::None;
                    };
                    return Action::UnpinFile(path);
                }
                "update" => {
                    if argument.is_some() {
                        self.status = "usage: /update".into();
                        return Action::None;
                    }
                    return Action::Update;
                }
                "undo" => {
                    if argument.is_some() {
                        self.status = "usage: /undo".into();
                        return Action::None;
                    }
                    return Action::Undo;
                }
                "cd" => return Action::ChangeDirectory(argument),
                "fork" => {
                    let Some(raw) = argument else {
                        return Action::OpenForkPicker;
                    };
                    let raw = raw.trim();
                    if raw == "--at" {
                        self.status = "usage: /fork [--at <message>] [title]".into();
                        return Action::None;
                    }
                    if let Some(rest) = raw.strip_prefix("--at ") {
                        let rest = rest.trim();
                        let (number, title) = match rest.split_once(char::is_whitespace) {
                            Some((number, title)) => (
                                number,
                                Some(title.trim().to_string()).filter(|title| !title.is_empty()),
                            ),
                            None => (rest, None),
                        };
                        match number.parse::<usize>() {
                            Ok(number) if number > 0 => {
                                return Action::ForkSessionAt {
                                    entry_index: number - 1,
                                    title,
                                };
                            }
                            _ => {
                                self.status = "usage: /fork [--at <message>] [title]".into();
                                return Action::None;
                            }
                        }
                    }
                    return Action::ForkSession(Some(raw.to_string()));
                }
                "import" => {
                    let Some(path) = argument else {
                        self.status = "usage: /import <path>".to_string();
                        return Action::None;
                    };
                    return Action::ImportSession(path);
                }
                "model" | "m" => {
                    if let Some(name) = argument {
                        return Action::SwitchModel(name);
                    }
                    self.model_picker_selected = self
                        .endpoints
                        .iter()
                        .position(|endpoint| endpoint.name == self.endpoint)
                        .unwrap_or(0);
                    self.model_picker_open = true;
                    self.models_loading = true;
                    self.models_error = None;
                    return Action::LoadModels(self.endpoint.clone());
                }
                "server" | "ollama" => {
                    let Some(arg) = argument else {
                        self.model_picker_selected = self
                            .endpoints
                            .iter()
                            .position(|endpoint| endpoint.name == self.endpoint)
                            .unwrap_or(0);
                        self.model_picker_open = true;
                        self.models_loading = true;
                        self.models_error = None;
                        return Action::LoadModels(self.endpoint.clone());
                    };
                    let mut parts = arg.split_whitespace();
                    match (parts.next(), parts.next(), parts.next()) {
                        (Some("add"), Some(name), Some(base_url)) if parts.next().is_none() => {
                            return Action::AddOllamaServer {
                                name: name.to_string(),
                                base_url: base_url.to_string(),
                            };
                        }
                        (Some("rm" | "remove"), Some(name), None) => {
                            return Action::RemoveEndpoint(name.to_string());
                        }
                        _ => {
                            self.status =
                                "usage: /server add <name> <ip-or-url> | /server rm <name>"
                                    .to_string();
                            return Action::None;
                        }
                    }
                }
                "tasks" => {
                    if argument.is_some() {
                        self.status = "usage: /tasks".to_string();
                        return Action::None;
                    }
                    self.tasks_open = true;
                    self.tasks_selected = 0;
                    self.palette_dismissed = true;
                    self.cancel_armed = false;
                    self.cancel_tool_armed = false;
                    return Action::OpenTasks;
                }
                "subagent" | "sub" => {
                    let Some(arg) = argument else {
                        self.status =
                            "usage: /subagent [--bg] [@endpoint[/model]] <prompt>".to_string();
                        return Action::None;
                    };
                    let mut trimmed = arg.trim();
                    let mut background = false;
                    loop {
                        if let Some(rest) = trimmed.strip_prefix("--bg ") {
                            background = true;
                            trimmed = rest.trim_start();
                            continue;
                        }
                        if let Some(rest) = trimmed.strip_prefix("-b ") {
                            background = true;
                            trimmed = rest.trim_start();
                            continue;
                        }
                        break;
                    }
                    let (endpoint, model, prompt) = if let Some(rest) = trimmed.strip_prefix('@') {
                        let mut parts = rest.splitn(2, char::is_whitespace);
                        let target = parts.next().unwrap_or_default().trim();
                        let prompt = parts.next().unwrap_or_default().trim();
                        if target.is_empty() || prompt.is_empty() {
                            self.status =
                                "usage: /subagent [--bg] [@endpoint[/model]] <prompt>".to_string();
                            return Action::None;
                        }
                        let (endpoint, model) = match target.split_once('/') {
                            Some((endpoint, model)) if !endpoint.is_empty() => (
                                Some(endpoint.to_string()),
                                (!model.is_empty()).then(|| model.to_string()),
                            ),
                            _ => (Some(target.to_string()), None),
                        };
                        (endpoint, model, prompt.to_string())
                    } else {
                        if trimmed.is_empty() {
                            self.status =
                                "usage: /subagent [--bg] [@endpoint[/model]] <prompt>".to_string();
                            return Action::None;
                        }
                        (None, None, trimmed.to_string())
                    };
                    self.record_prompt_history(&format!("/subagent {}", arg.trim()));
                    self.push_user(format!("/subagent {}", arg.trim()));
                    if background {
                        self.status = "starting background subagent…".into();
                    } else {
                        self.running = true;
                        self.status = "subagent working…".into();
                        self.turn_usage = TokenUsage::default();
                        self.turn_tool_calls = 0;
                        self.turn_started = Some(Instant::now());
                        self.turn_elapsed = None;
                    }
                    return Action::RunSubagent {
                        prompt,
                        endpoint,
                        model,
                        background,
                    };
                }
                _ => {}
            }
        }
        self.record_prompt_history(&prompt);
        self.push_user(prompt.clone());
        self.running = true;
        self.status = "working…".into();
        self.turn_usage = TokenUsage::default();
        self.turn_started = Some(Instant::now());
        self.turn_elapsed = None;
        self.turn_tool_calls = 0;
        Action::Submit(prompt)
    }

    fn open_rename(&mut self, initial: Option<String>) {
        self.rename_target = None;
        let title = initial
            .or_else(|| self.session_title.clone())
            .unwrap_or_default();
        let cursor = title.chars().count();
        self.rename = Some(RenameState {
            input: title,
            cursor,
        });
        self.palette_dismissed = true;
    }

    fn rename_key(&mut self, k: KeyEvent) -> Action {
        if let Some(action) =
            crate::tui::keymap::global_action(k, self.running, &self.settings.values.keybindings)
        {
            return action;
        }
        match k.code {
            KeyCode::Esc => {
                self.rename = None;
                self.rename_target = None;
                Action::None
            }
            KeyCode::Enter
                if !k
                    .modifiers
                    .intersects(KeyModifiers::SHIFT | KeyModifiers::ALT) =>
            {
                let title = self
                    .rename
                    .as_ref()
                    .map(|rename| rename.input.trim().to_string())
                    .unwrap_or_default();
                self.rename = None;
                match self.rename_target.take() {
                    Some(id) => Action::RenameSavedSession { id, title },
                    None => Action::RenameSession(title),
                }
            }
            _ => {
                let Some(rename) = self.rename.as_mut() else {
                    return Action::None;
                };
                match k.code {
                    KeyCode::Backspace if rename.cursor > 0 => {
                        let index = rename
                            .input
                            .char_indices()
                            .nth(rename.cursor - 1)
                            .map(|(index, _)| index)
                            .unwrap_or(0);
                        let width = rename.input[index..]
                            .chars()
                            .next()
                            .map_or(0, char::len_utf8);
                        rename.input.replace_range(index..index + width, "");
                        rename.cursor -= 1;
                    }
                    KeyCode::Delete if rename.cursor < rename.input.chars().count() => {
                        let index = rename
                            .input
                            .char_indices()
                            .nth(rename.cursor)
                            .map(|(index, _)| index)
                            .unwrap_or(rename.input.len());
                        let width = rename.input[index..]
                            .chars()
                            .next()
                            .map_or(0, char::len_utf8);
                        rename.input.replace_range(index..index + width, "");
                    }
                    KeyCode::Left => rename.cursor = rename.cursor.saturating_sub(1),
                    KeyCode::Right => {
                        rename.cursor = (rename.cursor + 1).min(rename.input.chars().count());
                    }
                    KeyCode::Home => rename.cursor = 0,
                    KeyCode::End => rename.cursor = rename.input.chars().count(),
                    KeyCode::Char(character)
                        if !k
                            .modifiers
                            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
                    {
                        let index = rename
                            .input
                            .char_indices()
                            .nth(rename.cursor)
                            .map(|(index, _)| index)
                            .unwrap_or(rename.input.len());
                        rename.input.insert(index, character);
                        rename.cursor += 1;
                    }
                    _ => {}
                }
                Action::None
            }
        }
    }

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
            UiEvent::AttemptDiscarded => self.discard_partial_response(),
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
                    entry.tool_cancelled = true;
                    entry.tool_error = false;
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
            UiEvent::Finished { .. } => {}
        }
    }
    fn follow_output(&mut self) {
        if self.settings.values.auto_scroll {
            self.scroll_from_bottom = 0;
        }
    }
    pub fn push_user(&mut self, t: impl Into<String>) {
        self.entries.push(TranscriptEntry::new(Speaker::User, t));
        self.follow_output();
    }
    pub fn push_reasoning(&mut self, t: &str) {
        self.reasoning.push_str(t);
        self.follow_output();
    }
    pub fn push_stream(&mut self, t: &str) {
        self.flush_reasoning();
        self.streaming.push_str(t);
        self.follow_output();
    }
    /// Remove text and reasoning streamed by a failed provider attempt. Only
    /// trailing reasoning entries can belong to the in-flight attempt; earlier
    /// completed turns and tool cards stay in the transcript.
    pub fn discard_partial_response(&mut self) {
        self.streaming.clear();
        self.reasoning.clear();
        while self
            .entries
            .last()
            .is_some_and(|entry| entry.speaker == Speaker::Reasoning)
        {
            self.entries.pop();
        }
    }
    pub fn flush_reasoning(&mut self) {
        let t = std::mem::take(&mut self.reasoning);
        if !t.trim().is_empty() {
            self.entries
                .push(TranscriptEntry::new(Speaker::Reasoning, t));
        }
    }
    pub fn flush_stream(&mut self) {
        self.flush_reasoning();
        let t = std::mem::take(&mut self.streaming);
        if !t.trim().is_empty() {
            self.entries
                .push(TranscriptEntry::new(Speaker::Assistant, t));
        }
    }
    pub fn start_tool(&mut self, id: &str, n: &str, a: &str) {
        self.start_tool_in(id, n, a, ToolScope::root());
    }

    pub fn start_tool_in(&mut self, id: &str, n: &str, a: &str, scope: ToolScope) {
        self.flush_stream();
        if let Some(entry) = self
            .entries
            .iter_mut()
            .rev()
            .find(|entry| entry.tool_call_id.as_deref() == Some(id))
        {
            entry.tool_running = true;
            entry.tool_pending_approval = false;
            entry.tool_started_at = Some(Instant::now());
            entry.tool_parent_id = scope.parent_id;
            entry.tool_depth = scope.depth;
            entry.touch();
            return;
        }
        let mut e = TranscriptEntry::new(Speaker::Tool, format!("{n}  {a}"));
        e.tool_running = true;
        e.tool_started_at = Some(Instant::now());
        e.tool_call_id = Some(id.to_string());
        e.tool_command = bash_command_from_args(n, a);
        e.tool_parent_id = scope.parent_id;
        e.tool_depth = scope.depth;
        self.entries.push(e);
        self.turn_tool_calls = self.turn_tool_calls.saturating_add(1);
        self.follow_output();
    }

    pub fn pending_tool(&mut self, id: &str, n: &str, a: &str) {
        self.pending_tool_in(id, n, a, ToolScope::root());
    }

    pub fn pending_tool_in(&mut self, id: &str, n: &str, a: &str, scope: ToolScope) {
        if let Some(entry) = self
            .entries
            .iter_mut()
            .rev()
            .find(|entry| entry.tool_call_id.as_deref() == Some(id))
        {
            entry.tool_pending_approval = true;
            entry.tool_parent_id = scope.parent_id;
            entry.tool_depth = scope.depth;
            entry.touch();
            return;
        }
        let mut entry = TranscriptEntry::new(Speaker::Tool, format!("{n}  {a}"));
        entry.tool_pending_approval = true;
        entry.tool_call_id = Some(id.to_string());
        entry.tool_command = bash_command_from_args(n, a);
        entry.tool_parent_id = scope.parent_id;
        entry.tool_depth = scope.depth;
        self.entries.push(entry);
        self.turn_tool_calls = self.turn_tool_calls.saturating_add(1);
        self.follow_output();
    }
    /// Track files edited by `write`/`edit` tool diffs for presentation only.
    /// Bash changes are discovered through the Git status snapshot instead.
    pub fn record_agent_files(&mut self, detail: &str) {
        for line in detail.lines() {
            let Some(path) = line
                .strip_prefix("+++ b/")
                .or_else(|| line.strip_prefix("--- a/"))
            else {
                continue;
            };
            let path = path.trim_start_matches("./");
            if !path.is_empty() && !self.agent_files.iter().any(|known| known == path) {
                self.agent_files.push(path.to_string());
            }
        }
    }

    pub fn finish_tool(
        &mut self,
        id: &str,
        n: &str,
        err: bool,
        p: &str,
        ui_detail: Option<String>,
    ) {
        self.finish_tool_in(id, n, err, p, ui_detail, ToolScope::root());
    }

    pub fn finish_tool_in(
        &mut self,
        id: &str,
        n: &str,
        err: bool,
        p: &str,
        ui_detail: Option<String>,
        scope: ToolScope,
    ) {
        self.cancel_armed = false;
        self.cancel_tool_armed = false;
        if !err && let Some(detail) = ui_detail.as_deref() {
            self.record_agent_files(detail);
        }
        let cancelled =
            err && (p == "cancelled" || p.trim_start().starts_with("tool call cancelled by user"));
        let has_detail = ui_detail.is_some();
        if let Some(e) = self
            .entries
            .iter_mut()
            .rev()
            .find(|e| e.tool_call_id.as_deref() == Some(id))
        {
            e.tool_running = false;
            e.tool_pending_approval = false;
            e.tool_elapsed = e.tool_started_at.take().map(|started| started.elapsed());
            e.tool_cancelled = cancelled;
            e.tool_error = err && !cancelled;
            e.ui_detail = ui_detail;
            if has_detail {
                e.expanded = true;
            }
            if !p.is_empty() {
                e.text.push('\n');
                e.text.push_str(p);
            }
            e.touch();
        } else {
            let mut e = TranscriptEntry::new(Speaker::Tool, format!("{n}\n{p}"));
            e.tool_cancelled = cancelled;
            e.tool_error = err && !cancelled;
            e.ui_detail = ui_detail;
            e.expanded = has_detail;
            e.tool_call_id = Some(id.to_string());
            e.tool_parent_id = scope.parent_id;
            e.tool_depth = scope.depth;
            self.entries.push(e);
            self.turn_tool_calls = self.turn_tool_calls.saturating_add(1);
        }
        self.follow_output();
    }
    /// Mark the input as busy while a `/compact` summary request is running.
    pub fn start_compaction(&mut self) {
        self.running = true;
        self.cancel_armed = false;
        self.cancel_tool_armed = false;
        self.turn_started = Some(Instant::now());
        self.turn_elapsed = None;
        self.status = "compacting…".into();
        self.turn_usage = TokenUsage::default();
        self.turn_tool_calls = 0;
    }

    /// Show that automatic compaction is running inside the current turn.
    pub fn start_auto_compaction(&mut self) {
        self.status = "compacting…".into();
    }

    /// Add the compaction divider after an automatic compaction completed
    /// without ending the running turn.
    pub fn finish_auto_compaction(&mut self, outcome: &CompactionOutcome) {
        self.context_tokens = None;
        self.entries.push(TranscriptEntry::new(
            Speaker::Divider,
            compaction_label(outcome),
        ));
        self.status = "working…".into();
        self.follow_output();
    }

    /// Report a recoverable automatic compaction failure; the turn continues.
    pub fn fail_auto_compaction(&mut self, message: &str) {
        self.status = format!("auto-compact failed: {message}");
    }

    /// Apply a compaction result: append the summary as visible context and
    /// release the input. Failures stay in the transcript so the session is
    /// unchanged and can be retried.
    pub fn finish_compaction(&mut self, result: hilo_core::Result<CompactionOutcome>) {
        self.running = false;
        self.turn_elapsed = self.turn_started.take().map(|started| started.elapsed());
        self.turn_tool_calls = 0;
        self.status = match result {
            Ok(outcome) => {
                self.context_tokens = None;
                self.entries.push(TranscriptEntry::new(
                    Speaker::Divider,
                    compaction_label(&outcome),
                ));
                self.entries.push(TranscriptEntry::new(
                    Speaker::System,
                    format!(
                        "Compacted context ({} entries summarized):\n{}",
                        outcome.entries_summarized, outcome.summary
                    ),
                ));
                self.follow_output();
                "context compacted".into()
            }
            Err(HiloError::Cancelled) => "compaction cancelled".into(),
            Err(error) => {
                self.entries.push(TranscriptEntry::new(
                    Speaker::Error,
                    format!("compact failed: {error}"),
                ));
                self.follow_output();
                "compact failed".into()
            }
        };
    }

    pub fn finish(&mut self, r: hilo_core::Result<TurnOutcome>) {
        self.flush_stream();
        self.running = false;
        self.cancel_armed = false;
        self.cancel_tool_armed = false;
        self.pending = None;
        self.question = None;
        self.turn_elapsed = self.turn_started.take().map(|started| started.elapsed());
        self.status = match r {
            Ok(o) => {
                if o.elapsed > Duration::ZERO {
                    self.session_metrics
                        .record(o.tool_calls, &o.total_usage, o.elapsed);
                }
                self.turn_tool_calls = o.tool_calls;
                self.turn_usage = o.total_usage;
                if let Some(input) = o.context_tokens {
                    self.context_tokens = Some(input);
                }
                self.turn_elapsed = Some(o.elapsed);
                let seconds = format_duration(o.elapsed);
                let tokens = token_summary(&self.turn_usage)
                    .map(|summary| format!(" · {summary}"))
                    .unwrap_or_default();
                let cost = self
                    .turn_cost()
                    .map(|cost| format!(" · est {cost}"))
                    .unwrap_or_default();
                if o.tool_calls == 0 {
                    format!("done{tokens}{cost} · {seconds}")
                } else {
                    format!(
                        "done · {} tool call(s){tokens}{cost} · {seconds}",
                        o.tool_calls
                    )
                }
            }
            Err(HiloError::Cancelled) => "interrupted".into(),
            Err(e) => {
                self.entries
                    .push(TranscriptEntry::new(Speaker::Error, e.to_string()));
                "error".into()
            }
        };
    }

    pub fn scroll_transcript(&mut self, toward_top: bool, amount: usize) {
        if toward_top {
            self.scroll_from_bottom = self.scroll_from_bottom.saturating_add(amount);
        } else {
            self.scroll_from_bottom = self.scroll_from_bottom.saturating_sub(amount);
        }
    }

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
            && !self.session_picker_open
            && !self.model_picker_open
            && !self.fork_picker_open
            && !self.settings.open
    }

    fn resource_skill_indices(&self) -> Vec<usize> {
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

    fn resource_mcp_indices(&self) -> Vec<usize> {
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

    fn tasks_key(&mut self, k: KeyEvent) -> Action {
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

    fn permissions_key(&mut self, k: KeyEvent) -> Action {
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
                    .and_then(|entry| entry.ui_detail.clone())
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
                KeyCode::Enter => {
                    self.model_picker_open = false;
                    self.models
                        .get(self.model_picker_selected)
                        .map(|model| Action::SelectModel(model.clone()))
                        .unwrap_or(Action::None)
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
                BindingAction::ToggleSidebar => {
                    self.sidebar_open = !self.sidebar_open;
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
                        if self.entries[self.focused_entry].ui_detail.is_some() {
                            self.diff_entry = Some(self.focused_entry);
                            self.diff_scroll = 0;
                        } else {
                            self.status = "focused tool has no diff".into();
                        }
                    }
                    KeyCode::Char('r') | KeyCode::Char('R') => {
                        let entry = &self.entries[self.focused_entry];
                        if entry.tool_running || entry.tool_pending_approval {
                            self.status = "wait for the tool to finish before retrying".into();
                        } else if !(entry.tool_cancelled || entry.tool_error) {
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
        if self.input.is_empty()
            && self.search_active()
            && matches!(k.code, KeyCode::Char('n') | KeyCode::Char('N'))
            && !k
                .modifiers
                .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
        {
            self.cycle_search(k.code == KeyCode::Char('n'));
            return Action::None;
        }
        if self.input.is_empty()
            && matches!(k.code, KeyCode::Up | KeyCode::Down)
            && !self.prompt_history.is_empty()
            && !k
                .modifiers
                .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
        {
            self.recall_history(k.code == KeyCode::Up);
            return Action::None;
        }
        if self.input.is_empty()
            && matches!(k.code, KeyCode::Up | KeyCode::Down)
            && (k.modifiers.contains(KeyModifiers::ALT) || self.prompt_history.is_empty())
            && self.has_focusable_transcript_entries()
        {
            self.focus_transcript();
            return Action::None;
        }
        if let Some(action) =
            crate::tui::keymap::global_action(k, self.running, &self.settings.values.keybindings)
        {
            return action;
        }
        if k.modifiers.contains(KeyModifiers::CONTROL) {
            if !self.settings.open {
                if matches!(k.code, KeyCode::Char('z') | KeyCode::Char('Z')) {
                    if k.modifiers.contains(KeyModifiers::SHIFT) {
                        self.redo_composer();
                    } else {
                        self.undo_composer();
                    }
                    return Action::None;
                }
                if matches!(k.code, KeyCode::Char('r') | KeyCode::Char('R')) {
                    self.redo_composer();
                    return Action::None;
                }
                if matches!(k.code, KeyCode::Char('w') | KeyCode::Char('W')) {
                    self.delete_word_before_cursor();
                    return Action::None;
                }
                match k.code {
                    KeyCode::Left => {
                        self.move_cursor_word_left();
                        return Action::None;
                    }
                    KeyCode::Right => {
                        self.move_cursor_word_right();
                        return Action::None;
                    }
                    KeyCode::Backspace => {
                        self.delete_word_before_cursor();
                        return Action::None;
                    }
                    KeyCode::Delete => {
                        self.delete_word_after_cursor();
                        return Action::None;
                    }
                    _ => {}
                }
            }
            if self.settings.open && self.settings.editing.is_some() && k.code == KeyCode::Char('u')
            {
                if let Some(v) = &mut self.settings.editing {
                    v.clear();
                }
                return Action::None;
            }
            if self.settings.open && k.code == KeyCode::Char('s') {
                if self.settings.editing.is_some() && !self.settings.commit() {
                    return Action::None;
                }
                return Action::SaveSettings(self.settings.values.clone());
            }
            return match k.code {
                KeyCode::Char('j') => {
                    self.record_composer_edit(None);
                    self.reset_history_nav();
                    self.input.insert(self.byte_index(), '\n');
                    self.cursor += 1;
                    Action::None
                }
                _ => Action::None,
            };
        }
        if self.settings.open {
            return self.settings_key(k);
        }
        if k.code == KeyCode::Esc && self.running {
            if self.cancel_armed {
                let cancel_tool = self.cancel_tool_armed && self.tool_running();
                self.cancel_armed = false;
                self.cancel_tool_armed = false;
                return if cancel_tool {
                    Action::CancelTool
                } else {
                    Action::Interrupt
                };
            }
            self.cancel_armed = true;
            self.cancel_tool_armed = self.tool_running();
            self.palette_dismissed = true;
            return Action::None;
        }
        if self.palette_visible() {
            let suggestions = self.suggestions();
            match k.code {
                KeyCode::Up => {
                    self.palette_selected = self.palette_selected.saturating_sub(1);
                    return Action::None;
                }
                KeyCode::Down => {
                    self.palette_selected =
                        (self.palette_selected + 1).min(suggestions.len().saturating_sub(1));
                    return Action::None;
                }
                KeyCode::Tab => {
                    if let Some(suggestion) = suggestions.get(self.palette_selected) {
                        let suggestion = suggestion.clone();
                        self.accept_suggestion(&suggestion);
                    }
                    return Action::None;
                }
                KeyCode::Esc => {
                    self.palette_dismissed = true;
                    return Action::None;
                }
                KeyCode::Enter
                    if !k
                        .modifiers
                        .intersects(KeyModifiers::SHIFT | KeyModifiers::ALT) =>
                {
                    if let Some(suggestion) = suggestions.get(self.palette_selected) {
                        if suggestion.kind == SuggestionKind::File {
                            let suggestion = suggestion.clone();
                            self.accept_suggestion(&suggestion);
                            return Action::None;
                        }
                        self.accept_suggestion(suggestion);
                        self.input = self.input.trim_end().to_string();
                        self.cursor = self.input.chars().count();
                    }
                    self.palette_dismissed = true;
                    if self.running {
                        return self.queue_prompt();
                    }
                    return self.submit_or_command();
                }
                _ => {}
            }
        }
        if matches!(k.code, KeyCode::Up | KeyCode::Down)
            && !k
                .modifiers
                .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
            && (self.input.is_empty() || !self.input.contains('\n'))
            && (!self.prompt_history.is_empty() || self.history_index.is_some())
        {
            self.recall_history(k.code == KeyCode::Up);
            return Action::None;
        }
        match k.code {
            KeyCode::Enter
                if k.modifiers
                    .intersects(KeyModifiers::SHIFT | KeyModifiers::ALT) =>
            {
                self.record_composer_edit(None);
                self.reset_history_nav();
                self.input.insert(self.byte_index(), '\n');
                self.cursor += 1;
                Action::None
            }
            KeyCode::Enter if !self.running => self.submit_or_command(),
            KeyCode::Enter if self.running => self.queue_prompt(),
            KeyCode::Char('s') if k.modifiers.contains(KeyModifiers::CONTROL) => {
                Action::SaveSettings(self.settings.values.clone())
            }
            KeyCode::Char(c) => {
                self.record_composer_edit(Some(ComposerEditKind::Typing));
                self.reset_history_nav();
                let i = self
                    .input
                    .char_indices()
                    .nth(self.cursor)
                    .map(|(i, _)| i)
                    .unwrap_or(self.input.len());
                self.input.insert(i, c);
                self.cursor += 1;
                self.palette_selected = 0;
                self.palette_dismissed = false;
                Action::None
            }
            KeyCode::Backspace
                if k.modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
            {
                self.delete_word_before_cursor();
                Action::None
            }
            KeyCode::Backspace => {
                self.reset_history_nav();
                let index = self.byte_index();
                let token_before = self
                    .paste_chunks
                    .iter()
                    .any(|chunk| self.input[..index].ends_with(&chunk.token));
                if token_before {
                    self.record_composer_edit(None);
                    self.remove_paste_token_before_cursor();
                } else if self.cursor > 0 {
                    self.record_composer_edit(Some(ComposerEditKind::Deleting));
                    let i = self
                        .input
                        .char_indices()
                        .nth(self.cursor - 1)
                        .map(|(i, _)| i)
                        .unwrap_or(0);
                    let n = self.input[i..].chars().next().unwrap().len_utf8();
                    self.input.replace_range(i..i + n, "");
                    self.cursor -= 1;
                    self.prune_paste_chunks();
                }
                Action::None
            }
            KeyCode::Delete
                if k.modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
            {
                self.delete_word_after_cursor();
                Action::None
            }
            KeyCode::Delete => {
                self.delete_after_cursor();
                Action::None
            }
            KeyCode::Left
                if k.modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
            {
                self.move_cursor_word_left();
                Action::None
            }
            KeyCode::Left => {
                self.break_composer_edit();
                self.cursor = self.cursor.saturating_sub(1);
                Action::None
            }
            KeyCode::Right
                if k.modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
            {
                self.move_cursor_word_right();
                Action::None
            }
            KeyCode::Right => {
                self.break_composer_edit();
                self.cursor = (self.cursor + 1).min(self.input.chars().count());
                Action::None
            }
            KeyCode::Home => {
                self.break_composer_edit();
                self.cursor = 0;
                Action::None
            }
            KeyCode::End => {
                self.break_composer_edit();
                self.cursor = self.input.chars().count();
                Action::None
            }
            KeyCode::PageUp => {
                self.scroll_transcript(true, 8);
                Action::None
            }
            KeyCode::PageDown => {
                self.scroll_transcript(false, 8);
                Action::None
            }
            KeyCode::Esc if self.input.is_empty() && self.search_active() => {
                self.clear_search();
                Action::None
            }
            KeyCode::Esc => {
                if !self.input.is_empty() || !self.paste_chunks.is_empty() {
                    self.record_composer_edit(None);
                    self.input.clear();
                    self.cursor = 0;
                    self.paste_chunks.clear();
                }
                self.reset_history_nav();
                Action::None
            }
            _ => Action::None,
        }
    }
    fn question_key(&mut self, k: KeyEvent) -> Action {
        if let Some(action) =
            crate::tui::keymap::global_action(k, self.running, &self.settings.values.keybindings)
        {
            return action;
        }

        let mut submit = false;
        let mut dismiss = false;
        {
            let Some(p) = self.question.as_mut() else {
                return Action::None;
            };
            let multi = p.current().multi_select;
            let custom_row = p.is_custom_row();

            if p.editing {
                match k.code {
                    KeyCode::Esc => {
                        p.editing = false;
                        p.input.clear();
                        p.cursor = 0;
                        p.notice = None;
                    }
                    KeyCode::Enter => {
                        let text = p.input.trim().to_string();
                        if text.is_empty() {
                            if multi {
                                p.custom[p.index] = None;
                                p.editing = false;
                                p.input.clear();
                                p.cursor = 0;
                                p.notice = None;
                            } else {
                                p.notice =
                                    Some("type an answer or press Esc to choose an option".into());
                            }
                        } else {
                            p.custom[p.index] = Some(text);
                            p.editing = false;
                            p.input.clear();
                            p.cursor = 0;
                            p.notice = None;
                            if !multi && p.advance() {
                                submit = true;
                            }
                        }
                    }
                    KeyCode::Backspace => {
                        if p.cursor > 0 {
                            let index = p
                                .input
                                .char_indices()
                                .nth(p.cursor - 1)
                                .map(|(index, _)| index)
                                .unwrap_or(0);
                            let width = p.input[index..].chars().next().map_or(0, char::len_utf8);
                            p.input.replace_range(index..index + width, "");
                            p.cursor -= 1;
                        }
                    }
                    KeyCode::Delete if p.cursor < p.input.chars().count() => {
                        let index = p
                            .input
                            .char_indices()
                            .nth(p.cursor)
                            .map(|(index, _)| index)
                            .unwrap_or(p.input.len());
                        let width = p.input[index..].chars().next().map_or(0, char::len_utf8);
                        p.input.replace_range(index..index + width, "");
                    }
                    KeyCode::Left => p.cursor = p.cursor.saturating_sub(1),
                    KeyCode::Right => {
                        p.cursor = (p.cursor + 1).min(p.input.chars().count());
                    }
                    KeyCode::Home => p.cursor = 0,
                    KeyCode::End => p.cursor = p.input.chars().count(),
                    KeyCode::Char(c)
                        if !k
                            .modifiers
                            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
                            && p.input.chars().count() < 500 =>
                    {
                        let index = p
                            .input
                            .char_indices()
                            .nth(p.cursor)
                            .map(|(index, _)| index)
                            .unwrap_or(p.input.len());
                        p.input.insert(index, c);
                        p.cursor += 1;
                        p.notice = None;
                    }
                    _ => {}
                }
            } else {
                match k.code {
                    KeyCode::Esc => dismiss = true,
                    KeyCode::Up => {
                        p.selected = p.selected.saturating_sub(1);
                        p.notice = None;
                    }
                    KeyCode::Down => {
                        p.selected = (p.selected + 1).min(p.row_count().saturating_sub(1));
                        p.notice = None;
                    }
                    KeyCode::Char(' ') if multi && !custom_row => {
                        if let Some(checked) = p.checked[p.index].get_mut(p.selected) {
                            *checked = !*checked;
                        }
                        p.notice = None;
                    }
                    KeyCode::Enter if custom_row => {
                        p.editing = true;
                        p.input = p.custom[p.index].clone().unwrap_or_default();
                        p.cursor = p.input.chars().count();
                        p.notice = None;
                    }
                    KeyCode::Enter if multi => {
                        if let Some(checked) = p.checked[p.index].get_mut(p.selected) {
                            *checked = !*checked;
                        }
                        p.notice = None;
                    }
                    KeyCode::Enter => {
                        for (index, checked) in p.checked[p.index].iter_mut().enumerate() {
                            *checked = index == p.selected;
                        }
                        p.notice = None;
                        if p.advance() {
                            submit = true;
                        }
                    }
                    KeyCode::Right | KeyCode::Tab if multi => {
                        let answered = p.checked[p.index].iter().any(|checked| *checked)
                            || p.custom[p.index].is_some();
                        if !answered {
                            p.notice =
                                Some("select at least one option or add a custom answer".into());
                        } else {
                            p.notice = None;
                            if p.advance() {
                                submit = true;
                            }
                        }
                    }
                    _ => {}
                }
            }
        }

        if dismiss {
            if let Some(pending) = self.question.take() {
                let _ = pending.respond.send(None);
            }
        } else if submit && let Some(pending) = self.question.take() {
            let response = pending.answer();
            let _ = pending.respond.send(Some(response));
        }
        Action::None
    }

    fn auth_prompt_key(&mut self, k: KeyEvent) -> Action {
        let is_select = matches!(
            self.auth_prompt.as_ref().map(|pending| &pending.prompt),
            Some(AuthPrompt::Select { .. })
        );
        if is_select {
            match k.code {
                KeyCode::Esc => {
                    if let Some(pending) = self.auth_prompt.take() {
                        let _ = pending
                            .respond
                            .send(Err(HiloError::Auth("cancelled".to_string())));
                    }
                }
                KeyCode::Up => {
                    if let Some(pending) = self.auth_prompt.as_mut() {
                        pending.selected = pending.selected.saturating_sub(1);
                    }
                }
                KeyCode::Down => {
                    if let Some(pending) = self.auth_prompt.as_mut()
                        && let AuthPrompt::Select { options, .. } = &pending.prompt
                    {
                        pending.selected =
                            (pending.selected + 1).min(options.len().saturating_sub(1));
                    }
                }
                KeyCode::Enter => {
                    let answer = self.auth_prompt.as_ref().map(|pending| {
                        if let AuthPrompt::Select {
                            options, default, ..
                        } = &pending.prompt
                        {
                            options
                                .get(pending.selected)
                                .map(|option| option.id.clone())
                                .or_else(|| default.clone())
                                .unwrap_or_default()
                        } else {
                            String::new()
                        }
                    });
                    if let Some(pending) = self.auth_prompt.take()
                        && let Some(answer) = answer
                    {
                        let _ = pending.respond.send(Ok(answer));
                    }
                }
                _ => {}
            }
            return Action::None;
        }

        match k.code {
            KeyCode::Esc => {
                if let Some(pending) = self.auth_prompt.take() {
                    let _ = pending
                        .respond
                        .send(Err(HiloError::Auth("cancelled".to_string())));
                }
            }
            KeyCode::Enter => {
                if let Some(pending) = self.auth_prompt.take() {
                    let value = pending.input.trim().to_string();
                    let _ = pending.respond.send(Ok(value));
                }
            }
            KeyCode::Backspace => {
                if let Some(pending) = self.auth_prompt.as_mut() {
                    pending.input.pop();
                }
            }
            KeyCode::Char(c) => {
                if let Some(pending) = self.auth_prompt.as_mut() {
                    pending.input.push(c);
                }
            }
            _ => {}
        }
        Action::None
    }

    fn byte_index(&self) -> usize {
        self.input
            .char_indices()
            .nth(self.cursor)
            .map(|(i, _)| i)
            .unwrap_or(self.input.len())
    }
    fn settings_key(&mut self, k: KeyEvent) -> Action {
        if self.settings.editing.is_some() {
            match k.code {
                KeyCode::Esc => {
                    self.settings.editing = None;
                    self.settings.status = None;
                }
                KeyCode::Enter => {
                    self.settings.commit();
                }
                KeyCode::Backspace => {
                    if let Some(v) = &mut self.settings.editing {
                        v.pop();
                    }
                }
                KeyCode::Char('u') if k.modifiers.contains(KeyModifiers::CONTROL) => {
                    if let Some(v) = &mut self.settings.editing {
                        v.clear();
                    }
                }
                KeyCode::Char(c) => {
                    let allowed = match self.settings.field().kind() {
                        SettingKind::Number => c.is_ascii_digit(),
                        SettingKind::Text => !c.is_control(),
                        SettingKind::Bool | SettingKind::Choice => false,
                    };
                    if allowed && let Some(v) = &mut self.settings.editing {
                        v.push(c);
                    }
                }
                _ => {}
            }
            return Action::None;
        }
        if k.code == KeyCode::Char('s') {
            return Action::SaveSettings(self.settings.values.clone());
        }
        match k.code {
            KeyCode::Esc => {
                self.settings.values = self.settings.saved.clone();
                self.settings.open = false;
                self.settings.editing = None;
                self.settings.status = None;
            }
            KeyCode::Up => self.settings.move_selection(-1),
            KeyCode::Down | KeyCode::Tab => self.settings.move_selection(1),
            KeyCode::PageUp => self.settings.move_selection(-5),
            KeyCode::PageDown => self.settings.move_selection(5),
            KeyCode::Left => self.settings.cycle_selected(true),
            KeyCode::Right => self.settings.cycle_selected(false),
            KeyCode::Enter | KeyCode::Char(' ') => self.settings.activate(),
            _ => {}
        }
        Action::None
    }
}
fn fork_preview(text: &str) -> String {
    let compact = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let chars = compact.chars().count();
    if chars > 72 {
        let truncated: String = compact.chars().take(72).collect();
        format!("{truncated}…")
    } else {
        compact
    }
}

fn bash_command_from_args(name: &str, args: &str) -> Option<String> {
    if name != "bash" {
        return None;
    }
    serde_json::from_str::<serde_json::Value>(args)
        .ok()?
        .get("command")?
        .as_str()
        .map(str::to_owned)
}

fn preview(t: &str) -> String {
    t.lines()
        .take(2)
        .collect::<Vec<_>>()
        .join("\n")
        .chars()
        .take(180)
        .collect()
}

/// Format a compaction divider label using the summarization request's token
/// usage, e.g. `Compaction - 100K in - 1K out`.
fn compaction_label(outcome: &CompactionOutcome) -> String {
    format!(
        "Compaction - {} in - {} out",
        compact_token_count(outcome.usage.input_tokens),
        compact_token_count(outcome.usage.output_tokens)
    )
}

fn compact_token_count(tokens: Option<u64>) -> String {
    let Some(tokens) = tokens else {
        return "?".into();
    };
    if tokens < 1_000 {
        tokens.to_string()
    } else if tokens < 1_000_000 {
        format!("{}K", trim_compact_decimal(tokens as f64 / 1_000.0))
    } else {
        format!("{}M", trim_compact_decimal(tokens as f64 / 1_000_000.0))
    }
}

fn trim_compact_decimal(value: f64) -> String {
    let formatted = format!("{value:.1}");
    formatted
        .strip_suffix(".0")
        .map(str::to_string)
        .unwrap_or(formatted)
}

#[cfg(test)]
mod model_picker_tests {
    use super::*;
    use hilo_core::{app::EndpointSummary, session::SessionMeta};
    use std::path::PathBuf;

    fn state() -> TuiState {
        let session = Session::new(SessionMeta::new(PathBuf::from("/repo"), "local", "qwen"));
        let mut state = TuiState::from_session(&session);
        state.configure(
            vec![
                EndpointSummary {
                    name: "local".into(),
                    provider: "ollama".into(),
                    model: "qwen2.5".into(),
                    thinking: false,
                    context_window: None,
                    pricing: None,
                },
                EndpointSummary {
                    name: "cloud".into(),
                    provider: "openai".into(),
                    model: "gpt-4o-mini".into(),
                    thinking: false,
                    context_window: None,
                    pricing: Some(hilo_core::config::TokenPricing {
                        input_per_million: 0.15,
                        output_per_million: 0.60,
                    }),
                },
            ],
            state.settings.values.clone(),
        );
        state.models = vec!["qwen2.5".into(), "llama3".into()];
        state
    }

    fn press(state: &mut TuiState, code: KeyCode) -> Action {
        state.handle_key(KeyEvent::new(code, KeyModifiers::NONE))
    }

    #[test]
    fn model_command_opens_picker_with_active_endpoint_selected() {
        let mut state = state();
        state.input = "/model".into();
        assert!(
            matches!(press(&mut state, KeyCode::Enter), Action::LoadModels(name) if name == "local")
        );
        assert!(state.model_picker_open);
        assert_eq!(state.model_picker_selected, 0);
    }

    #[test]
    fn picker_navigation_selects_endpoint_without_submitting_to_model() {
        let mut state = state();
        state.model_picker_open = true;
        press(&mut state, KeyCode::Down);
        assert!(
            matches!(press(&mut state, KeyCode::Enter), Action::SelectModel(name) if name == "llama3")
        );
        assert!(!state.model_picker_open);
    }

    #[test]
    fn picker_navigation_uses_model_count() {
        let mut state = state();
        state.models = vec!["one".into(), "two".into(), "three".into(), "four".into()];
        state.model_picker_open = true;
        for _ in 0..5 {
            press(&mut state, KeyCode::Down);
        }
        assert_eq!(state.model_picker_selected, 3);
        press(&mut state, KeyCode::Up);
        assert_eq!(state.model_picker_selected, 2);
    }

    #[test]
    fn login_command_leaves_busy_flag_to_the_handler() {
        let mut state = state();
        state.input = "/login claude".into();
        assert!(
            matches!(press(&mut state, KeyCode::Enter), Action::Login(Some(provider)) if provider == "claude")
        );
        assert!(!state.auth_busy);
    }

    #[test]
    fn escape_closes_picker_and_named_model_still_switches_directly() {
        let mut state = state();
        state.model_picker_open = true;
        press(&mut state, KeyCode::Esc);
        assert!(!state.model_picker_open);
        state.input = "/model cloud".into();
        assert!(
            matches!(press(&mut state, KeyCode::Enter), Action::SwitchModel(name) if name == "cloud")
        );
    }

    #[test]
    fn attempt_discarded_removes_only_inflight_partial_output() {
        let mut state = state();
        state
            .entries
            .push(TranscriptEntry::new(Speaker::User, "hi"));
        state
            .entries
            .push(TranscriptEntry::new(Speaker::Assistant, "earlier reply"));

        state.apply_event(UiEvent::Reasoning("stale reasoning".into()));
        state.apply_event(UiEvent::Text("stale partial".into()));
        assert_eq!(state.streaming, "stale partial");
        assert_eq!(state.entries.len(), 3, "reasoning was flushed as an entry");

        state.apply_event(UiEvent::AttemptDiscarded);
        assert_eq!(state.streaming, "");
        assert_eq!(state.reasoning, "");
        assert_eq!(
            state.entries.len(),
            2,
            "trailing in-flight reasoning is removed but earlier complete entries remain"
        );
        assert_eq!(state.entries[1].text, "earlier reply");

        state.apply_event(UiEvent::Reasoning("fresh reasoning".into()));
        state.apply_event(UiEvent::Text("fresh answer".into()));
        assert_eq!(state.streaming, "fresh answer");
        assert_eq!(state.entries.len(), 3);
        assert_eq!(state.entries[2].speaker, Speaker::Reasoning);
        assert_eq!(state.entries[2].text, "fresh reasoning");
    }

    #[test]
    fn usage_events_track_context_and_turn_totals() {
        let mut state = state();
        state.apply_event(UiEvent::Usage(TokenUsage {
            input_tokens: Some(1_200),
            output_tokens: Some(80),
        }));
        state.apply_event(UiEvent::Usage(TokenUsage {
            input_tokens: Some(2_000),
            output_tokens: Some(120),
        }));
        assert_eq!(state.context_tokens, Some(2_000));
        assert_eq!(state.turn_usage.input_tokens, Some(3_200));
        assert_eq!(state.turn_usage.output_tokens, Some(200));
    }

    #[test]
    fn finish_uses_outcome_totals_for_status_and_runtime() {
        let mut state = state();
        state.running = true;
        state.turn_started = Some(Instant::now());
        state.finish(Ok(TurnOutcome {
            text: "done".into(),
            tool_calls: 2,
            usage: TokenUsage {
                input_tokens: Some(500),
                output_tokens: Some(40),
            },
            total_usage: TokenUsage {
                input_tokens: Some(900),
                output_tokens: Some(60),
            },
            context_tokens: Some(500),
            elapsed: Duration::from_millis(2_400),
        }));
        assert!(!state.running);
        assert_eq!(state.context_tokens, Some(500));
        assert_eq!(state.turn_usage.output_tokens, Some(60));
        assert_eq!(state.turn_elapsed, Some(Duration::from_millis(2_400)));
        assert!(state.status.contains("2 tool call(s)"));
        assert!(state.status.contains("2.4s"));
    }

    #[test]
    fn restores_saved_history_into_the_transcript() {
        let mut session = Session::new(SessionMeta::new(PathBuf::from("/repo"), "local", "qwen"));
        let first = hilo_core::session::SessionEntry::new(
            None,
            EntryKind::User {
                content: "question".into(),
            },
        );
        let second = hilo_core::session::SessionEntry::new(
            Some(first.id.clone()),
            EntryKind::Assistant {
                content: "answer".into(),
                tool_calls: Vec::new(),
            },
        );
        session.entries = vec![first, second];
        let state = TuiState::from_session(&session);
        assert_eq!(state.entries.len(), 2);
        assert_eq!(state.entries[0].speaker, Speaker::User);
        assert_eq!(state.entries[0].text, "question");
        assert_eq!(state.entries[1].speaker, Speaker::Assistant);
        assert_eq!(state.entries[1].text, "answer");
    }

    #[test]
    fn session_picker_moves_selection_and_resumes() {
        let mut state = state();
        let mut older = SessionMeta::new(PathBuf::from("/repo"), "local", "qwen");
        older.id = "aaaa1111".into();
        let mut newer = SessionMeta::new(PathBuf::from("/repo"), "local", "qwen");
        newer.id = "bbbb2222".into();
        state.open_session_picker(vec![newer, older]);
        assert!(state.session_picker_open);
        press(&mut state, KeyCode::Down);
        assert!(
            matches!(press(&mut state, KeyCode::Enter), Action::ResumeSession(id) if id == "aaaa1111")
        );
        assert!(!state.session_picker_open);
    }

    #[test]
    fn fork_command_opens_picker_or_targets_a_message() {
        let mut state = state();
        state.input = "/fork".into();
        assert!(matches!(
            press(&mut state, KeyCode::Enter),
            Action::OpenForkPicker
        ));
        state.input = "/fork try again".into();
        assert!(matches!(
            press(&mut state, KeyCode::Enter),
            Action::ForkSession(Some(title)) if title == "try again"
        ));
        state.input = "/fork --at 3 retry".into();
        assert!(matches!(
            press(&mut state, KeyCode::Enter),
            Action::ForkSessionAt { entry_index: 2, title: Some(title) } if title == "retry"
        ));
        state.input = "/fork --at nope".into();
        assert!(matches!(press(&mut state, KeyCode::Enter), Action::None));
        assert!(state.status.contains("usage"));
    }

    #[test]
    fn fork_picker_selects_a_specific_persisted_entry() {
        let mut session = Session::new(SessionMeta::new(PathBuf::from("/repo"), "local", "qwen"));
        let mut entries = Vec::new();
        let first = hilo_core::session::SessionEntry::new(
            None,
            EntryKind::User {
                content: "first question".into(),
            },
        );
        let second = hilo_core::session::SessionEntry::new(
            Some(first.id.clone()),
            EntryKind::Assistant {
                content: "second answer".into(),
                tool_calls: Vec::new(),
            },
        );
        entries.push(first);
        entries.push(second);
        session.entries = entries;

        let fork_entries = ForkEntry::from_session(&session);
        assert_eq!(fork_entries.len(), 2);
        assert_eq!(fork_entries[0].role, "user");
        assert_eq!(fork_entries[1].role, "assistant");

        let mut state = TuiState::from_session(&session);
        state.open_fork_picker(fork_entries);
        assert_eq!(state.fork_picker_selected, 1);
        press(&mut state, KeyCode::Up);
        assert!(matches!(
            press(&mut state, KeyCode::Enter),
            Action::ForkSessionAt {
                entry_index: 0,
                title: None
            }
        ));
        assert!(!state.fork_picker_open);

        state.open_fork_picker(ForkEntry::from_session(&session));
        press(&mut state, KeyCode::Esc);
        assert!(!state.fork_picker_open);
    }

    #[test]
    fn session_picker_delete_requires_confirmation_and_protects_active() {
        let mut state = state();
        let mut active = SessionMeta::new(PathBuf::from("/repo"), "local", "qwen");
        active.id = format!("{}full", state.session_id);
        let mut older = SessionMeta::new(PathBuf::from("/repo"), "local", "qwen");
        older.id = "aaaa1111".into();
        state.open_session_picker(vec![active, older]);

        press(&mut state, KeyCode::Char('d'));
        assert!(state.session_delete_confirm.is_none());
        assert!(state.status.contains("active session"));

        press(&mut state, KeyCode::Down);
        press(&mut state, KeyCode::Char('d'));
        assert_eq!(state.session_delete_confirm.as_deref(), Some("aaaa1111"));
        press(&mut state, KeyCode::Esc);
        assert!(state.session_delete_confirm.is_none());

        press(&mut state, KeyCode::Char('d'));
        assert!(
            matches!(press(&mut state, KeyCode::Char('y')), Action::DeleteSession(id) if id == "aaaa1111")
        );
        assert!(state.session_delete_confirm.is_none());
    }

    #[test]
    fn settings_modal_toggles_and_cycles_display_options() {
        let mut state = state();
        state.input = "/settings".into();
        assert!(matches!(press(&mut state, KeyCode::Enter), Action::None));
        assert!(state.settings.open);
        assert_eq!(
            state.settings.rows().len(),
            Field::ALL.len(),
            "settings modal should render every field"
        );
        assert_eq!(state.settings.rows()[0].kind, SettingKind::Text);

        press(&mut state, KeyCode::Down);
        assert!(matches!(press(&mut state, KeyCode::Enter), Action::None));
        assert!(state.settings.values.thinking);
        press(&mut state, KeyCode::Down);
        assert!(matches!(press(&mut state, KeyCode::Enter), Action::None));
        assert_eq!(
            state.settings.values.tool_mode,
            hilo_core::config::ToolMode::Code
        );
        press(&mut state, KeyCode::Down);
        assert!(matches!(press(&mut state, KeyCode::Enter), Action::None));
        assert_eq!(state.settings.values.theme, hilo_core::config::Theme::Light);
        press(&mut state, KeyCode::Left);
        assert_eq!(state.settings.values.theme, hilo_core::config::Theme::Dark);
    }

    #[test]
    fn reload_command_requests_a_resource_rescan_without_arguments() {
        let mut state = state();
        state.status.clear();
        state.input = "/reload".into();
        assert!(matches!(
            press(&mut state, KeyCode::Enter),
            Action::ReloadResources
        ));
        assert!(state.status.is_empty());

        state.input = "/reload extra".into();
        assert!(matches!(press(&mut state, KeyCode::Enter), Action::None));
        assert_eq!(state.status, "usage: /reload");
    }

    #[test]
    fn skills_command_opens_picker_or_runs_a_named_skill() {
        let mut state = state();
        state.skill_commands = vec![
            ("rust-review".into(), "Review Rust changes.".into()),
            ("rust-test".into(), "Write tests.".into()),
        ];
        state.input = "/skills".into();
        assert!(matches!(
            press(&mut state, KeyCode::Enter),
            Action::McpCatalog
        ));
        assert!(state.resource_skills_tab);

        state.input = "/skills rust-review inspect this".into();
        assert!(matches!(
            press(&mut state, KeyCode::Enter),
            Action::Submit(prompt) if prompt == "/skills rust-review inspect this"
        ));

        state.input = "/skills ru".into();
        let suggestions = state.suggestions();
        assert_eq!(suggestions.len(), 2);
        assert_eq!(suggestions[0].label, "/skills rust-review");
        assert_eq!(suggestions[0].completion, "/skills rust-review ");
    }

    #[test]
    fn skills_picker_inserts_the_skills_command() {
        let mut state = state();
        state.skill_commands = vec![("rust-review".into(), "Review Rust changes.".into())];
        state.input = "/skills".into();
        press(&mut state, KeyCode::Enter);
        state.apply_event(UiEvent::McpCatalog(Ok(Vec::new())));
        assert!(state.mcp_open);
        press(&mut state, KeyCode::Enter);
        assert_eq!(state.input, "/skills rust-review ");
        assert!(!state.mcp_open);
    }

    #[test]
    fn approval_closed_clears_only_the_matching_prompt() {
        let mut state = state();
        let info = |id: &str| ApprovalInfo {
            request_id: id.into(),
            tool_name: "bash".into(),
            risk: "Shell".into(),
            summary: "run shell command: git push".into(),
            arguments: "{}".into(),
            ui_detail: None,
            working_dir: "/repo".into(),
        };
        let (respond, _rx) = tokio::sync::oneshot::channel();
        state.pending = Some(PendingApproval {
            info: info("approval_1"),
            respond,
        });
        state.apply_event(UiEvent::ApprovalClosed {
            request_id: "approval_other".into(),
        });
        assert!(state.pending.is_some());
        state.apply_event(UiEvent::ApprovalClosed {
            request_id: "approval_1".into(),
        });
        assert!(state.pending.is_none());
    }

    #[test]
    fn git_command_opens_the_git_modal_only_without_arguments() {
        let mut state = state();
        state.input = "/git".into();
        assert!(matches!(press(&mut state, KeyCode::Enter), Action::OpenGit));

        state.input = "/git status".into();
        assert!(matches!(press(&mut state, KeyCode::Enter), Action::None));
        assert_eq!(state.status, "usage: /git");
    }

    #[test]
    fn tool_results_record_agent_edited_files_for_the_ui_only() {
        let mut state = state();
        state.apply_event(UiEvent::ToolStart {
            id: "call-1".into(),
            name: "edit".into(),
            args: "{}".into(),
            scope: ToolScope::root(),
        });
        state.apply_event(UiEvent::ToolResult {
            id: "call-1".into(),
            name: "edit".into(),
            is_error: false,
            preview: "ok".into(),
            ui_detail: Some("--- a/src/a.rs\n+++ b/src/a.rs\n@@ -1 +1 @@\n-old\n+new\n".into()),
            scope: ToolScope::root(),
        });
        state.apply_event(UiEvent::ToolResult {
            id: "call-2".into(),
            name: "write".into(),
            is_error: false,
            preview: "ok".into(),
            ui_detail: Some("--- /dev/null\n+++ b/tests/new.rs\n@@ -0,0 +1 @@\n+new\n".into()),
            scope: ToolScope::root(),
        });
        assert_eq!(state.agent_files, vec!["src/a.rs", "tests/new.rs"]);

        state.record_agent_files("--- a/src/a.rs\n+++ b/src/a.rs\n");
        assert_eq!(state.agent_files.len(), 2);
    }

    #[test]
    fn git_modal_scrolls_closes_and_copies_status_and_diff() {
        let mut state = state();
        state.git_modal = Some(GitModal {
            status: Some(hilo_core::project::git::GitStatus {
                dirty: true,
                files: vec![hilo_core::project::git::GitFileChange {
                    status: " M".into(),
                    path: "src/a.rs".into(),
                    original_path: None,
                }],
            }),
            diff: "--- a/src/a.rs\n+++ b/src/a.rs\n@@\n+x\n".into(),
            agent_files: vec!["src/a.rs".into()],
            scroll: 0,
        });
        press(&mut state, KeyCode::Down);
        assert_eq!(state.git_modal.as_ref().unwrap().scroll, 1);
        press(&mut state, KeyCode::PageUp);
        assert_eq!(state.git_modal.as_ref().unwrap().scroll, 0);
        let copied = state.handle_key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::CONTROL));
        assert!(matches!(
            copied,
            Action::Copy(text)
                if text.contains("src/a.rs")
                    && text.contains("Agent-edited files")
                    && text.contains("+x")
        ));
        press(&mut state, KeyCode::Esc);
        assert!(state.git_modal.is_none());
    }

    #[test]
    fn apply_resources_refreshes_skill_commands_and_context_files() {
        let mut state = state();
        let resources = hilo_core::resources::ProjectResources {
            instructions: Some("Use tabs.".into()),
            sources: vec![PathBuf::from("/repo/AGENTS.md")],
            skills: vec![hilo_core::resources::Skill {
                name: "rust-review".into(),
                description: "Review Rust changes.".into(),
                path: PathBuf::from("/repo/.agents/skills/rust-review/SKILL.md"),
                disable_model_invocation: false,
            }],
        };
        state.apply_resources(&resources);
        assert_eq!(state.context_files, vec!["AGENTS.md".to_string()]);
        assert_eq!(
            state.skill_commands,
            vec![("rust-review".into(), "Review Rust changes.".into())]
        );
    }

    #[test]
    fn text_setting_accepts_remote_ollama_ip_and_rejects_empty_value() {
        let mut state = state();
        state.input = "/settings".into();
        press(&mut state, KeyCode::Enter);
        assert_eq!(state.settings.selected, 0);
        assert_eq!(state.settings.rows()[0].label, "server URL / IP (endpoint)");

        assert!(matches!(press(&mut state, KeyCode::Enter), Action::None));
        assert_eq!(state.settings.editing.as_deref(), Some(""));
        assert!(matches!(press(&mut state, KeyCode::Enter), Action::None));
        assert!(state.settings.editing.is_some());
        assert!(state.settings.status.is_some());

        for character in "192.168.1.50".chars() {
            press(&mut state, KeyCode::Char(character));
        }
        assert_eq!(state.settings.editing.as_deref(), Some("192.168.1.50"));
        assert!(matches!(press(&mut state, KeyCode::Enter), Action::None));
        assert!(state.settings.editing.is_none());
        assert_eq!(state.settings.values.base_url, "192.168.1.50");

        // Ctrl+S while editing commits the URL before returning the snapshot.
        press(&mut state, KeyCode::Enter);
        for character in "http://gpu.local:11434".chars() {
            press(&mut state, KeyCode::Char(character));
        }
        let saved = state.handle_key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL));
        assert!(matches!(
            saved,
            Action::SaveSettings(values) if values.base_url == "http://gpu.local:11434"
        ));

        // Esc cancels the field edit and leaves the committed URL untouched.
        press(&mut state, KeyCode::Enter);
        for character in "10.0.0.1".chars() {
            press(&mut state, KeyCode::Char(character));
        }
        press(&mut state, KeyCode::Esc);
        assert!(state.settings.editing.is_none());
        assert_eq!(state.settings.values.base_url, "http://gpu.local:11434");

        // Ctrl+U clears an in-progress edit.
        press(&mut state, KeyCode::Enter);
        press(&mut state, KeyCode::Char('1'));
        let _ = state.handle_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
        assert_eq!(state.settings.editing.as_deref(), Some(""));
    }

    #[test]
    fn numeric_setting_edit_validates_before_committing() {
        let mut state = state();
        state.settings.open = true;
        state.settings.selected = state
            .settings
            .rows()
            .iter()
            .position(|row| row.label == "max tool iterations per turn")
            .unwrap();
        press(&mut state, KeyCode::Enter);
        assert_eq!(state.settings.editing.as_deref(), Some("20"));
        state.settings.editing = Some("nope".into());
        press(&mut state, KeyCode::Enter);
        assert!(state.settings.editing.is_some());
        assert!(state.settings.status.is_some());
        state.settings.editing = Some("7".into());
        press(&mut state, KeyCode::Enter);
        assert!(state.settings.editing.is_none());
        assert_eq!(state.settings.values.max_tool_iterations, 7);
    }

    #[test]
    fn settings_save_shortcuts_return_the_edited_snapshot() {
        let mut state = state();
        state.settings.open = true;
        state.settings.values.max_turn_secs = 99;
        let ctrl_s = state.handle_key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL));
        assert!(matches!(
            ctrl_s,
            Action::SaveSettings(values) if values.max_turn_secs == 99
        ));
        let plain_s = state.handle_key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::NONE));
        assert!(matches!(
            plain_s,
            Action::SaveSettings(values) if values.max_turn_secs == 99
        ));
    }

    #[test]
    fn escape_discards_unsaved_settings_edits() {
        let mut state = state();
        let original = state.settings.values.max_turn_secs;
        state.settings.open = true;
        state.settings.values.max_turn_secs = 999;
        press(&mut state, KeyCode::Esc);
        assert!(!state.settings.open);
        assert_eq!(state.settings.values.max_turn_secs, original);
    }

    #[test]
    fn help_command_opens_the_reference_overlay_and_escape_closes_it() {
        let mut state = state();
        state.input = "/help".into();
        assert!(matches!(press(&mut state, KeyCode::Enter), Action::None));
        assert!(state.help_open);
        press(&mut state, KeyCode::Down);
        assert_eq!(state.help_scroll, 1);
        press(&mut state, KeyCode::Esc);
        assert!(!state.help_open);
    }

    #[test]
    fn rename_command_opens_an_editable_dialog() {
        let mut state = state();
        state.session_title = Some("old".into());
        state.input = "/rename".into();
        assert!(matches!(press(&mut state, KeyCode::Enter), Action::None));
        let dialog = state.rename.as_ref().expect("rename dialog opens");
        assert_eq!(dialog.input, "old");
        assert_eq!(dialog.cursor, 3);

        press(&mut state, KeyCode::Backspace);
        press(&mut state, KeyCode::Backspace);
        press(&mut state, KeyCode::Backspace);
        for character in "new title".chars() {
            press(&mut state, KeyCode::Char(character));
        }
        assert!(matches!(
            press(&mut state, KeyCode::Enter),
            Action::RenameSession(title) if title == "new title"
        ));
        assert!(state.rename.is_none());
    }

    #[test]
    fn rename_dialog_can_be_cancelled_or_given_a_title_directly() {
        let mut state = state();
        state.session_title = Some("keep me".into());
        state.input = "/rename".into();
        press(&mut state, KeyCode::Enter);
        press(&mut state, KeyCode::Char('x'));
        press(&mut state, KeyCode::Esc);
        assert!(state.rename.is_none());
        assert_eq!(state.session_title.as_deref(), Some("keep me"));

        state.input = "/rename direct title".into();
        assert!(matches!(
            press(&mut state, KeyCode::Enter),
            Action::RenameSession(title) if title == "direct title"
        ));
        assert!(state.rename.is_none());
    }

    #[test]
    fn auto_compaction_shows_status_and_a_divider_with_token_usage() {
        let mut state = state();
        state.running = true;
        state.apply_event(UiEvent::CompactionStarted);
        assert_eq!(state.status, "compacting…");

        state.apply_event(UiEvent::AutoCompactionFinished(CompactionOutcome {
            summary: "handoff".into(),
            entries_summarized: 7,
            usage: TokenUsage {
                input_tokens: Some(100_000),
                output_tokens: Some(1_000),
            },
        }));
        assert!(state.running, "the turn keeps running after compaction");
        assert_eq!(state.status, "working…");
        assert_eq!(state.context_tokens, None);
        let divider = state
            .entries
            .iter()
            .find(|entry| entry.speaker == Speaker::Divider)
            .expect("compaction divider");
        assert_eq!(divider.text, "Compaction - 100K in - 1K out");

        state.apply_event(UiEvent::AutoCompactionFailed("timeout".into()));
        assert_eq!(state.status, "auto-compact failed: timeout");
    }

    #[test]
    fn compact_command_runs_and_renders_the_summary() {
        let mut state = state();
        state.input = "/compact keep auth notes".into();
        assert!(matches!(
            press(&mut state, KeyCode::Enter),
            Action::Compact(Some(instructions)) if instructions == "keep auth notes"
        ));
        assert!(
            !state.running,
            "the async app loop starts the compaction task"
        );
        state.start_compaction();
        assert!(state.running);
        state.finish_compaction(Ok(CompactionOutcome {
            summary: "auth refactor is staged".into(),
            entries_summarized: 4,
            usage: TokenUsage {
                input_tokens: Some(100_000),
                output_tokens: Some(1_000),
            },
        }));
        assert!(!state.running);
        assert_eq!(state.status, "context compacted");
        assert!(state.entries.iter().any(|entry| {
            entry.text.contains("4 entries summarized")
                && entry.text.contains("auth refactor is staged")
        }));
    }

    #[test]
    fn compaction_failure_is_reported_without_a_summary() {
        let mut state = state();
        state.start_compaction();
        state.finish_compaction(Err(HiloError::Session("nothing new".into())));
        assert!(!state.running);
        assert!(state.status.contains("failed"));
        assert!(
            state
                .entries
                .iter()
                .any(|entry| entry.text.contains("nothing new"))
        );
    }

    #[test]
    fn copy_command_copies_latest_reply_or_numbered_entry() {
        let mut state = state();
        state
            .entries
            .push(TranscriptEntry::new(Speaker::User, "question"));
        state
            .entries
            .push(TranscriptEntry::new(Speaker::Assistant, "answer"));
        state
            .entries
            .push(TranscriptEntry::new(Speaker::Reasoning, "private"));

        state.input = "/copy".into();
        assert!(matches!(
            press(&mut state, KeyCode::Enter),
            Action::Copy(text) if text == "answer"
        ));

        state.input = "/copy 1".into();
        assert!(matches!(
            press(&mut state, KeyCode::Enter),
            Action::Copy(text) if text == "question"
        ));

        state.input = "/copy 99".into();
        assert!(matches!(press(&mut state, KeyCode::Enter), Action::None));
        assert!(state.status.contains("out of range"));

        state.input.clear();
        let ctrl_y = state.handle_key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::CONTROL));
        assert!(matches!(ctrl_y, Action::Copy(text) if text == "answer"));
    }

    #[test]
    fn copy_code_block_uses_shortcut_and_code_argument() {
        let mut state = state();
        state.entries.push(TranscriptEntry::new(
            Speaker::Assistant,
            "first\n```rust\nlet a = 1;\n```\nsecond\n```sh\necho hi\n```",
        ));

        let copied = state.handle_key(KeyEvent::new(KeyCode::Char('g'), KeyModifiers::CONTROL));
        assert!(matches!(copied, Action::Copy(text) if text == "echo hi"));

        state.input = "/copy code 2".into();
        assert!(matches!(
            press(&mut state, KeyCode::Enter),
            Action::Copy(text) if text == "let a = 1;"
        ));

        state.input = "/copy code 9".into();
        assert!(matches!(press(&mut state, KeyCode::Enter), Action::None));
        assert!(state.status.contains("out of range"));

        // An in-progress streaming block counts as the newest block.
        state.streaming = "```json\n{\"a\": 1}\n```".into();
        let copied = state.handle_key(KeyEvent::new(KeyCode::Char('g'), KeyModifiers::CONTROL));
        assert!(matches!(copied, Action::Copy(text) if text == "{\"a\": 1}"));
    }

    #[test]
    fn rendered_keybindings_drive_dispatch_and_settings_rejects_duplicates() {
        let mut state = state();
        state.entries.push(TranscriptEntry::new(
            Speaker::Assistant,
            "```txt\ncode\n```",
        ));
        state.settings.values.keybindings.copy_code_block = KeyChord::parse("alt+g").unwrap();
        let old = state.handle_key(KeyEvent::new(KeyCode::Char('g'), KeyModifiers::CONTROL));
        assert!(!matches!(old, Action::Copy(_)));
        let rebound = state.handle_key(KeyEvent::new(KeyCode::Char('g'), KeyModifiers::ALT));
        assert!(matches!(rebound, Action::Copy(text) if text == "code"));

        state.settings.open = true;
        state.settings.selected = state
            .settings
            .rows()
            .iter()
            .position(|row| row.label == "key: copy latest reply")
            .unwrap();
        press(&mut state, KeyCode::Enter);
        assert_eq!(state.settings.editing.as_deref(), Some("ctrl+y"));
        // Duplicate of the interrupt binding is rejected without changing it.
        state.settings.editing = Some("ctrl+c".into());
        press(&mut state, KeyCode::Enter);
        assert!(state.settings.editing.is_some());
        assert_eq!(
            state.settings.values.keybindings.copy_latest.to_string(),
            "ctrl+y"
        );
        assert!(
            state
                .settings
                .status
                .as_deref()
                .unwrap_or("")
                .contains("both use")
        );
        state.settings.editing = Some("alt+y".into());
        press(&mut state, KeyCode::Enter);
        assert!(state.settings.editing.is_none());
        assert_eq!(
            state.settings.values.keybindings.copy_latest.to_string(),
            "alt+y"
        );
    }

    #[test]
    fn sessions_command_with_argument_requests_full_text_search() {
        let mut state = state();
        state.input = "/sessions login bug".into();
        assert!(
            matches!(press(&mut state, KeyCode::Enter), Action::SearchSessions(query) if query == "login bug")
        );
        state.input = "/sessions".into();
        assert!(matches!(
            press(&mut state, KeyCode::Enter),
            Action::OpenSessions
        ));
    }

    #[test]
    fn copy_in_transcript_focus_copies_the_focused_entry() {
        let mut state = state();
        state
            .entries
            .push(TranscriptEntry::new(Speaker::Tool, "bash\necho hi"));
        state.transcript_focus = true;
        state.focused_entry = 0;
        let key = state.handle_key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::CONTROL));
        assert!(matches!(key, Action::Copy(text) if text == "bash\necho hi"));
    }

    #[test]
    fn context_window_event_only_applies_to_the_active_model() {
        let mut state = state();
        state.apply_event(UiEvent::ContextWindow {
            endpoint: "local".into(),
            model: "qwen".into(),
            window: Some(131_072),
        });
        assert_eq!(state.context_window, Some(131_072));
        state.apply_event(UiEvent::ContextWindow {
            endpoint: "other".into(),
            model: "qwen".into(),
            window: Some(8_192),
        });
        assert_eq!(state.context_window, Some(131_072));
    }

    #[test]
    fn context_window_follows_the_active_endpoint() {
        let mut state = state();
        state.configure(
            vec![EndpointSummary {
                name: "cloud".into(),
                provider: "openai".into(),
                model: "gpt-4o-mini".into(),
                thinking: false,
                context_window: Some(128_000),
                pricing: None,
            }],
            state.settings.values.clone(),
        );
        assert_eq!(state.context_window, None);
        state.endpoint = "cloud".into();
        state.sync_context_window();
        assert_eq!(state.context_window, Some(128_000));
    }

    #[test]
    fn tool_results_with_diffs_auto_expand_their_card() {
        let mut state = state();
        state.start_tool("call_1", "edit", r#"{"path":"a.rs"}"#);
        state.start_tool("call_2", "bash", r#"{"command":"echo hi"}"#);

        state.finish_tool(
            "call_1",
            "edit",
            false,
            "Replaced 1 occurrence(s) in a.rs",
            Some("--- a/a.rs\n+++ b/a.rs\n-old\n+new".into()),
        );
        state.finish_tool("call_2", "bash", false, "$ echo hi\n[exit 0]\nhi", None);

        let edit = state
            .entries
            .iter()
            .find(|entry| entry.tool_call_id.as_deref() == Some("call_1"))
            .unwrap();
        assert!(edit.expanded, "an edit with a diff opens automatically");
        assert!(edit.ui_detail.as_deref().unwrap().contains("+new"));

        let bash = state
            .entries
            .iter()
            .find(|entry| entry.tool_call_id.as_deref() == Some("call_2"))
            .unwrap();
        assert!(!bash.expanded, "tools without a diff stay collapsed");
    }

    fn two_question_request() -> QuestionRequest {
        use hilo_core::interaction::{QuestionOption, UserQuestion};
        QuestionRequest::new(vec![
            UserQuestion {
                header: "Database".into(),
                question: "Which database?".into(),
                options: vec![
                    QuestionOption {
                        label: "SQLite".into(),
                        description: None,
                    },
                    QuestionOption {
                        label: "PostgreSQL".into(),
                        description: None,
                    },
                ],
                multi_select: false,
                allow_custom: true,
            },
            UserQuestion {
                header: "Features".into(),
                question: "Which features?".into(),
                options: vec![
                    QuestionOption {
                        label: "Auth".into(),
                        description: None,
                    },
                    QuestionOption {
                        label: "Billing".into(),
                        description: None,
                    },
                ],
                multi_select: true,
                allow_custom: true,
            },
        ])
    }

    #[tokio::test]
    async fn question_modal_answers_single_multi_and_custom_follow_up() {
        let mut state = state();
        let request = two_question_request();
        let request_id = request.id.clone();
        let (respond, rx) = oneshot::channel();
        state.open_question(request, respond);
        assert!(state.question.is_some());
        assert!(
            state.suggestions().is_empty(),
            "other UI suggestions stay hidden behind the question modal"
        );

        // Question 1: choose SQLite with Enter, advancing to question 2.
        press(&mut state, KeyCode::Enter);
        assert_eq!(state.question.as_ref().unwrap().index, 1);

        // Question 2: toggle Billing with space, add a custom follow-up,
        // then confirm with Right.
        press(&mut state, KeyCode::Down);
        press(&mut state, KeyCode::Char(' '));
        press(&mut state, KeyCode::Down);
        press(&mut state, KeyCode::Enter);
        assert!(state.question.as_ref().unwrap().editing);
        for ch in "keep it simple".chars() {
            press(&mut state, KeyCode::Char(ch));
        }
        press(&mut state, KeyCode::Backspace);
        for ch in "e".chars() {
            press(&mut state, KeyCode::Char(ch));
        }
        press(&mut state, KeyCode::Enter);
        assert!(!state.question.as_ref().unwrap().editing);
        press(&mut state, KeyCode::Right);
        assert!(state.question.is_none());

        let response = rx.await.unwrap().expect("submitted response");
        assert_eq!(response.answers[0].selected, vec!["SQLite"]);
        assert_eq!(response.answers[0].custom, None);
        assert_eq!(response.answers[1].selected, vec!["Billing"]);
        assert_eq!(
            response.answers[1].custom.as_deref(),
            Some("keep it simple")
        );
        assert_ne!(request_id, "");
    }

    #[tokio::test]
    async fn question_modal_supports_a_custom_only_answer() {
        let mut state = state();
        let request = QuestionRequest::new(vec![hilo_core::interaction::UserQuestion {
            header: "Database".into(),
            question: "Which database?".into(),
            options: vec![
                hilo_core::interaction::QuestionOption {
                    label: "SQLite".into(),
                    description: None,
                },
                hilo_core::interaction::QuestionOption {
                    label: "PostgreSQL".into(),
                    description: None,
                },
            ],
            multi_select: false,
            allow_custom: true,
        }]);
        let (respond, rx) = oneshot::channel();
        state.open_question(request, respond);
        press(&mut state, KeyCode::Down);
        press(&mut state, KeyCode::Down);
        press(&mut state, KeyCode::Enter);
        for ch in "MySQL".chars() {
            press(&mut state, KeyCode::Char(ch));
        }
        press(&mut state, KeyCode::Enter);
        assert!(state.question.is_none());
        let response = rx.await.unwrap().expect("submitted response");
        assert!(response.answers[0].selected.is_empty());
        assert_eq!(response.answers[0].custom.as_deref(), Some("MySQL"));
    }

    #[tokio::test]
    async fn question_modal_escape_dismisses_and_question_closed_clears_it() {
        let mut state = state();
        let request = two_question_request();
        let (respond, rx) = oneshot::channel();
        state.open_question(request, respond);
        press(&mut state, KeyCode::Esc);
        assert!(state.question.is_none());
        assert!(rx.await.unwrap().is_none());

        let request = two_question_request();
        let request_id = request.id.clone();
        let (respond, _rx) = oneshot::channel();
        state.open_question(request, respond);
        state.apply_event(UiEvent::QuestionClosed { request_id });
        assert!(state.question.is_none());
    }

    #[tokio::test]
    async fn question_modal_ctrl_c_interrupts_the_turn() {
        let mut state = state();
        state.running = true;
        let (respond, _rx) = oneshot::channel();
        state.open_question(two_question_request(), respond);
        let action = state.handle_key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL));
        assert!(matches!(action, Action::Interrupt));
    }

    #[test]
    fn esc_twice_cancels_a_running_tool() {
        let mut state = state();
        state.running = true;
        state.start_tool("call_1", "bash", r#"{"command":"sleep 10"}"#);
        assert!(state.tool_running());

        assert!(matches!(press(&mut state, KeyCode::Esc), Action::None));
        assert!(state.cancel_armed, "first Esc only arms the cancel prompt");
        assert!(state.tool_running(), "tool keeps running after first Esc");

        assert!(matches!(
            press(&mut state, KeyCode::Esc),
            Action::CancelTool
        ));
        assert!(
            !state.cancel_armed,
            "cancel prompt disarms after confirming"
        );
    }

    #[test]
    fn another_key_disarms_the_cancel_prompt() {
        let mut state = state();
        state.running = true;
        state.start_tool("call_1", "bash", r#"{"command":"sleep 10"}"#);
        press(&mut state, KeyCode::Esc);
        assert!(state.cancel_armed);

        press(&mut state, KeyCode::Char('x'));
        assert!(!state.cancel_armed);

        assert!(matches!(press(&mut state, KeyCode::Esc), Action::None));
        assert!(state.cancel_armed, "Esc starts the confirmation again");
    }

    #[test]
    fn esc_twice_interrupts_a_streaming_turn() {
        let mut state = state();
        state.running = true;
        state.input = "next prompt".into();
        assert!(matches!(press(&mut state, KeyCode::Esc), Action::None));
        assert!(state.cancel_armed);
        assert!(!state.cancel_tool_armed);
        assert_eq!(state.input, "next prompt", "arming keeps the draft");

        assert!(matches!(press(&mut state, KeyCode::Esc), Action::Interrupt));
        assert!(!state.cancel_armed);
    }

    #[test]
    fn esc_clears_input_when_idle() {
        let mut state = state();
        state.input = "draft".into();
        assert!(matches!(press(&mut state, KeyCode::Esc), Action::None));
        assert!(!state.cancel_armed);
        assert!(state.input.is_empty(), "idle Esc still clears input");
    }

    #[test]
    fn armed_tool_cancel_keeps_its_target_if_a_tool_starts_mid_confirmation() {
        let mut state = state();
        state.running = true;
        press(&mut state, KeyCode::Esc);
        assert!(state.cancel_armed);
        assert!(!state.cancel_tool_armed);

        state.start_tool("call_1", "bash", r#"{"command":"sleep 10"}"#);
        assert!(matches!(press(&mut state, KeyCode::Esc), Action::Interrupt));
    }

    #[test]
    fn tool_completion_disarms_the_cancel_prompt() {
        let mut state = state();
        state.running = true;
        state.start_tool("call_1", "bash", r#"{"command":"sleep 10"}"#);
        press(&mut state, KeyCode::Esc);
        assert!(state.cancel_armed);
        state.finish_tool("call_1", "bash", false, "done", None);
        assert!(!state.cancel_armed);
    }
}

#[cfg(test)]
mod queue_tests {
    use super::*;
    use hilo_core::session::{Session, SessionMeta};
    use std::path::PathBuf;

    fn press(state: &mut TuiState, code: KeyCode) -> Action {
        state.handle_key(KeyEvent::new(code, KeyModifiers::NONE))
    }

    fn state() -> TuiState {
        TuiState::from_session(&Session::new(SessionMeta::new(
            PathBuf::from("/repo"),
            "local",
            "qwen",
        )))
    }

    #[test]
    fn enter_queues_messages_while_a_turn_is_running() {
        let mut s = state();
        s.running = true;
        s.input = "first follow-up".into();
        assert!(matches!(press(&mut s, KeyCode::Enter), Action::None));
        assert!(s.input.is_empty());
        assert_eq!(s.prompt_queue, vec!["first follow-up".to_string()]);

        s.input = "second follow-up".into();
        press(&mut s, KeyCode::Enter);
        assert_eq!(s.prompt_queue.len(), 2);
        assert!(s.status.contains("2 waiting"));
    }

    #[test]
    fn slash_commands_are_not_queued_while_running() {
        let mut s = state();
        s.running = true;
        s.input = "/compact".into();
        press(&mut s, KeyCode::Enter);
        assert!(s.prompt_queue.is_empty());
        assert_eq!(s.input, "/compact");
        assert!(s.status.contains("wait for the current turn"));
    }

    #[test]
    fn popping_a_queued_prompt_starts_the_next_turn() {
        let mut s = state();
        s.running = true;
        s.input = "next".into();
        press(&mut s, KeyCode::Enter);
        s.running = false;

        let prompt = s.pop_queued_prompt();
        assert_eq!(prompt.as_deref(), Some("next"));
        assert!(s.running);
        assert!(s.turn_started.is_some());
        assert!(
            s.entries
                .iter()
                .any(|e| e.speaker == Speaker::User && e.text == "next")
        );
        assert!(s.prompt_queue.is_empty());
        assert!(s.pop_queued_prompt().is_none());
    }

    #[test]
    fn empty_input_while_running_does_not_queue() {
        let mut s = state();
        s.running = true;
        press(&mut s, KeyCode::Enter);
        assert!(s.prompt_queue.is_empty());
    }
}

#[cfg(test)]
mod retry_tests {
    use super::*;
    use hilo_core::session::{Session, SessionMeta};
    use std::path::PathBuf;

    fn press(state: &mut TuiState, code: KeyCode) -> Action {
        state.handle_key(KeyEvent::new(code, KeyModifiers::NONE))
    }

    fn state() -> TuiState {
        TuiState::from_session(&Session::new(SessionMeta::new(
            PathBuf::from("/repo"),
            "local",
            "qwen",
        )))
    }

    #[test]
    fn cancelled_bash_result_is_marked_cancelled_not_failed() {
        let mut s = state();
        s.start_tool("call_1", "bash", r#"{"command":"sleep 10"}"#);
        s.finish_tool(
            "call_1",
            "bash",
            true,
            "tool call cancelled by user; the tool was interrupted and did not complete",
            None,
        );
        let entry = &s.entries[0];
        assert!(entry.tool_cancelled);
        assert!(!entry.tool_error);
        assert_eq!(entry.tool_command.as_deref(), Some("sleep 10"));
    }

    #[test]
    fn r_loads_a_cancelled_bash_command_into_the_composer() {
        let mut s = state();
        s.start_tool("call_1", "bash", r#"{"command":"sleep 10"}"#);
        s.finish_tool("call_1", "bash", true, "tool call cancelled by user", None);
        s.transcript_focus = true;
        s.focused_entry = 0;

        assert!(matches!(press(&mut s, KeyCode::Char('r')), Action::None));
        assert_eq!(s.input, "sleep 10");
        assert_eq!(s.cursor, 8);
        assert!(!s.transcript_focus);
        assert!(s.status.contains("press Enter to retry"));
    }

    #[test]
    fn r_only_retries_failed_or_cancelled_bash_cards() {
        let mut s = state();
        s.start_tool("call_1", "bash", r#"{"command":"echo ok"}"#);
        s.finish_tool("call_1", "bash", false, "done", None);
        s.transcript_focus = true;
        s.focused_entry = 0;
        press(&mut s, KeyCode::Char('r'));
        assert!(s.input.is_empty());
        assert!(s.status.contains("only failed or cancelled"));

        s.finish_tool("call_1", "bash", true, "boom", None);
        press(&mut s, KeyCode::Char('r'));
        assert_eq!(s.input, "echo ok");
    }

    #[test]
    fn resumed_session_restores_bash_commands_for_retry() {
        let mut session = Session::new(SessionMeta::new(PathBuf::from("/repo"), "local", "qwen"));
        session.entries.push(hilo_core::session::SessionEntry::new(
            None,
            EntryKind::Assistant {
                content: String::new(),
                tool_calls: vec![hilo_core::provider::ToolCall {
                    id: "call_1".into(),
                    name: "bash".into(),
                    arguments: serde_json::json!({ "command": "make test" }),
                }],
            },
        ));
        session.entries.push(hilo_core::session::SessionEntry::new(
            None,
            EntryKind::ToolResult {
                tool_call_id: "call_1".into(),
                tool_name: "bash".into(),
                content:
                    "tool call cancelled by user; the tool was interrupted and did not complete"
                        .into(),
                is_error: true,
            },
        ));
        let mut s = TuiState::from_session(&session);
        let entry = s
            .entries
            .iter()
            .find(|entry| entry.speaker == Speaker::Tool)
            .unwrap();
        assert_eq!(entry.tool_command.as_deref(), Some("make test"));
        assert!(entry.tool_cancelled);
        s.transcript_focus = true;
        s.focused_entry = s
            .entries
            .iter()
            .position(|entry| entry.speaker == Speaker::Tool)
            .unwrap();
        press(&mut s, KeyCode::Char('r'));
        assert_eq!(s.input, "make test");
    }
}

#[cfg(test)]
mod search_tests {
    use super::*;
    use hilo_core::session::{Session, SessionMeta};
    use std::path::PathBuf;

    fn press(state: &mut TuiState, code: KeyCode) -> Action {
        state.handle_key(KeyEvent::new(code, KeyModifiers::NONE))
    }

    fn state() -> TuiState {
        let mut s = TuiState::from_session(&Session::new(SessionMeta::new(
            PathBuf::from("/repo"),
            "local",
            "qwen",
        )));
        s.entries
            .push(TranscriptEntry::new(Speaker::User, "first question"));
        s.entries.push(TranscriptEntry::new(
            Speaker::Assistant,
            "answer with needle",
        ));
        s.entries
            .push(TranscriptEntry::new(Speaker::Tool, "bash\nneedle output"));
        s.entries
            .push(TranscriptEntry::new(Speaker::Assistant, "another needle"));
        s
    }

    #[test]
    fn find_command_sets_query_matches_and_scroll_target() {
        let mut s = state();
        s.input = "/find NEEDLE".into();
        assert!(matches!(press(&mut s, KeyCode::Enter), Action::None));
        assert_eq!(s.search_query, "NEEDLE");
        assert_eq!(s.search_matches, vec![1, 2, 3]);
        assert_eq!(s.search_match_index, 0);
        assert_eq!(s.scroll_to_entry, Some(1));
        assert!(s.status.contains("match 1/3"));
    }

    #[test]
    fn find_without_argument_opens_the_search_prompt() {
        let mut s = state();
        s.input = "/find".into();
        press(&mut s, KeyCode::Enter);
        assert!(s.search_open);
        assert!(s.search_query.is_empty());
    }

    #[test]
    fn ctrl_f_types_live_matches_and_enter_keeps_them() {
        let mut s = state();
        let ctrl_f = s.handle_key(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::CONTROL));
        assert!(matches!(ctrl_f, Action::None));
        assert!(s.search_open);
        for ch in "needle".chars() {
            press(&mut s, KeyCode::Char(ch));
        }
        assert_eq!(s.search_matches, vec![1, 2, 3]);
        assert_eq!(s.scroll_to_entry, Some(1));
        press(&mut s, KeyCode::Enter);
        assert!(!s.search_open);
        assert_eq!(s.search_query, "needle");
        assert_eq!(s.search_matches, vec![1, 2, 3]);
        assert!(s.status.contains("match 1/3"));
    }

    #[test]
    fn n_and_shift_n_cycle_matches_with_wrap() {
        let mut s = state();
        s.input = "/find needle".into();
        press(&mut s, KeyCode::Enter);
        s.cursor = 0;

        press(&mut s, KeyCode::Char('n'));
        assert_eq!(s.search_match_index, 1);
        assert_eq!(s.scroll_to_entry, Some(2));
        press(&mut s, KeyCode::Char('n'));
        assert_eq!(s.search_match_index, 2);
        assert_eq!(s.scroll_to_entry, Some(3));
        press(&mut s, KeyCode::Char('n'));
        assert_eq!(s.search_match_index, 0);
        assert_eq!(s.scroll_to_entry, Some(1));

        press(&mut s, KeyCode::Char('N'));
        assert_eq!(s.search_match_index, 2);
        assert_eq!(s.scroll_to_entry, Some(3));
    }

    #[test]
    fn esc_clears_search_and_esc_in_prompt_cancels_it() {
        let mut s = state();
        s.input = "/find needle".into();
        press(&mut s, KeyCode::Enter);
        press(&mut s, KeyCode::Esc);
        assert!(!s.search_active());
        assert!(s.search_matches.is_empty());
        assert_eq!(s.status, "search cleared");

        s.handle_key(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::CONTROL));
        press(&mut s, KeyCode::Char('x'));
        press(&mut s, KeyCode::Esc);
        assert!(!s.search_open);
        assert!(!s.search_active());
    }

    #[test]
    fn search_handles_missing_matches_and_empty_query() {
        let mut s = state();
        s.input = "/find missing".into();
        press(&mut s, KeyCode::Enter);
        assert!(s.search_matches.is_empty());
        assert!(s.status.contains("no matches"));
        press(&mut s, KeyCode::Char('n'));
        assert!(s.status.contains("no matches"));

        s.input.clear();
        s.input = "/find".into();
        press(&mut s, KeyCode::Enter);
        assert!(s.search_open);
        press(&mut s, KeyCode::Enter);
        assert!(!s.search_open);
        assert!(!s.search_active());
        assert_eq!(s.status, "search cleared");
    }

    #[test]
    fn find_ignores_case_and_search_prompt_backspace_removes_chars() {
        let mut s = state();
        s.handle_key(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::CONTROL));
        for ch in "NEEDLE".chars() {
            press(&mut s, KeyCode::Char(ch));
        }
        assert_eq!(s.search_matches.len(), 3);
        press(&mut s, KeyCode::Backspace);
        assert_eq!(s.search_query, "NEEDL");
        assert_eq!(s.search_matches.len(), 3);
    }
}

#[cfg(test)]
mod history_tests {
    use super::*;
    use hilo_core::session::{Session, SessionEntry, SessionMeta};
    use std::path::PathBuf;

    fn press(state: &mut TuiState, code: KeyCode) -> Action {
        state.handle_key(KeyEvent::new(code, KeyModifiers::NONE))
    }

    fn alt(state: &mut TuiState, code: KeyCode) -> Action {
        state.handle_key(KeyEvent::new(code, KeyModifiers::ALT))
    }

    fn state() -> TuiState {
        TuiState::from_session(&Session::new(SessionMeta::new(
            PathBuf::from("/repo"),
            "local",
            "qwen",
        )))
    }

    fn submit(state: &mut TuiState, prompt: &str) {
        state.running = false;
        state.input = prompt.into();
        assert!(matches!(
            press(state, KeyCode::Enter),
            Action::Submit(submitted) if submitted == prompt
        ));
    }

    #[test]
    fn submitted_prompts_are_recalled_newest_first_and_restore_the_draft() {
        let mut s = state();
        submit(&mut s, "first");
        submit(&mut s, "second");
        s.input.clear();
        s.cursor = 0;

        press(&mut s, KeyCode::Up);
        assert_eq!(s.input, "second");
        assert_eq!(s.history_index, Some(1));
        press(&mut s, KeyCode::Up);
        assert_eq!(s.input, "first");
        assert_eq!(s.history_index, Some(0));
        press(&mut s, KeyCode::Up);
        assert_eq!(s.input, "first", "oldest entry stays selected");

        press(&mut s, KeyCode::Down);
        assert_eq!(s.input, "second");
        press(&mut s, KeyCode::Down);
        assert!(s.input.is_empty());
        assert_eq!(s.history_index, None);
    }

    #[test]
    fn browsing_history_preserves_an_existing_draft() {
        let mut s = state();
        submit(&mut s, "earlier prompt");
        s.input = "unfinished draft".into();
        s.cursor = s.input.chars().count();

        press(&mut s, KeyCode::Up);
        assert_eq!(s.input, "earlier prompt");
        press(&mut s, KeyCode::Down);
        assert_eq!(s.input, "unfinished draft");
        assert_eq!(s.cursor, s.input.chars().count());
    }

    #[test]
    fn editing_a_recalled_prompt_leaves_history_mode() {
        let mut s = state();
        submit(&mut s, "old prompt");
        s.input.clear();
        s.cursor = 0;
        press(&mut s, KeyCode::Up);
        assert_eq!(s.input, "old prompt");
        press(&mut s, KeyCode::Char('!'));
        assert_eq!(s.history_index, None);
        assert_eq!(s.input, "old prompt!");
    }

    #[test]
    fn commands_are_not_added_to_prompt_history() {
        let mut s = state();
        s.input = "/find nothing".into();
        press(&mut s, KeyCode::Enter);
        assert!(s.prompt_history.is_empty());

        s.input = "/help".into();
        press(&mut s, KeyCode::Enter);
        assert!(s.prompt_history.is_empty());
    }

    #[test]
    fn consecutive_duplicates_are_not_recorded_twice() {
        let mut s = state();
        submit(&mut s, "again");
        submit(&mut s, "again");
        assert_eq!(s.prompt_history, vec!["again".to_string()]);
    }

    #[test]
    fn multiline_input_does_not_trigger_history_navigation() {
        let mut s = state();
        submit(&mut s, "previous");
        s.input = "line one\nline two".into();
        let cursor = s.cursor;
        press(&mut s, KeyCode::Up);
        assert_eq!(s.input, "line one\nline two");
        assert_eq!(s.cursor, cursor);
        assert_eq!(s.history_index, None);
    }

    #[test]
    fn session_user_entries_restore_prompt_history() {
        let mut session = Session::new(SessionMeta::new(PathBuf::from("/repo"), "local", "qwen"));
        session.entries.push(SessionEntry::new(
            None,
            EntryKind::User {
                content: "restored question".into(),
            },
        ));
        session.entries.push(SessionEntry::new(
            None,
            EntryKind::Assistant {
                content: "answer".into(),
                tool_calls: Vec::new(),
            },
        ));
        session.entries.push(SessionEntry::new(
            None,
            EntryKind::User {
                content: "follow-up".into(),
            },
        ));
        let mut s = TuiState::from_session(&session);
        assert_eq!(
            s.prompt_history,
            vec!["restored question".to_string(), "follow-up".to_string()]
        );
        press(&mut s, KeyCode::Up);
        assert_eq!(s.input, "follow-up");
        press(&mut s, KeyCode::Up);
        assert_eq!(s.input, "restored question");
    }

    #[test]
    fn persisted_metadata_history_takes_precedence_over_entries() {
        let mut meta = SessionMeta::new(PathBuf::from("/repo"), "local", "qwen");
        meta.prompt_history = vec!["saved prompt".into(), "latest saved".into()];
        let mut session = Session::new(meta);
        session.entries.push(SessionEntry::new(
            None,
            EntryKind::User {
                content: "expanded skill body that should not replace metadata history".into(),
            },
        ));
        let mut s = TuiState::from_session(&session);
        assert_eq!(
            s.prompt_history,
            vec!["saved prompt".to_string(), "latest saved".to_string()]
        );
        press(&mut s, KeyCode::Up);
        assert_eq!(s.input, "latest saved");
    }

    #[test]
    fn queued_prompts_enter_history_when_they_are_sent() {
        let mut s = state();
        s.running = true;
        s.input = "queued prompt".into();
        press(&mut s, KeyCode::Enter);
        assert!(s.prompt_history.is_empty());

        s.running = false;
        assert_eq!(s.pop_queued_prompt().as_deref(), Some("queued prompt"));
        assert_eq!(s.prompt_history, vec!["queued prompt".to_string()]);
    }

    #[test]
    fn palette_navigation_keeps_priority_over_history() {
        let mut s = state();
        submit(&mut s, "previous");
        s.input = "/model".into();
        press(&mut s, KeyCode::Down);
        assert_ne!(s.input, "previous");
        assert_eq!(s.history_index, None);
    }

    #[test]
    fn alt_up_focuses_tool_cards_even_when_history_exists() {
        let mut s = state();
        submit(&mut s, "previous");
        s.entries
            .push(TranscriptEntry::new(Speaker::Tool, "bash\necho hi"));
        s.input.clear();
        s.cursor = 0;

        alt(&mut s, KeyCode::Up);
        assert!(s.transcript_focus);
        assert_eq!(s.focused_entry, 1);
        assert!(s.input.is_empty());

        s.transcript_focus = false;
        press(&mut s, KeyCode::Up);
        assert_eq!(s.input, "previous");
    }
}

#[cfg(test)]
mod mention_tests {
    use super::*;
    use hilo_core::session::{Session, SessionMeta};
    use std::path::PathBuf;

    fn press(state: &mut TuiState, code: KeyCode) -> Action {
        state.handle_key(KeyEvent::new(code, KeyModifiers::NONE))
    }

    fn state() -> TuiState {
        let mut state = TuiState::from_session(&Session::new(SessionMeta::new(
            PathBuf::from("/repo"),
            "local",
            "qwen",
        )));
        state.project_files = vec![
            "README.md".into(),
            "docs/guide.md".into(),
            "docs/with space.md".into(),
            "src/lib.rs".into(),
            "src/main.rs".into(),
            "tests/mentions.rs".into(),
        ];
        state
    }

    #[test]
    fn at_mentions_filter_project_files_and_rank_prefix_matches() {
        let mut s = state();
        s.input = "please inspect @src/m".into();
        s.cursor = s.input.chars().count();
        let suggestions = s.suggestions();
        assert_eq!(suggestions.len(), 1);
        assert_eq!(suggestions[0].label, "src/main.rs");
        assert_eq!(suggestions[0].detail, "file");
        assert_eq!(suggestions[0].kind, SuggestionKind::File);
        assert_eq!(suggestions[0].completion, "please inspect @src/main.rs ");
        assert_eq!(s.palette_title(), " Files ");

        s.input = "see @guide".into();
        s.cursor = s.input.chars().count();
        let labels: Vec<String> = s.suggestions().into_iter().map(|s| s.label).collect();
        assert_eq!(labels, vec!["docs/guide.md".to_string()]);
    }

    #[test]
    fn bare_at_lists_files_and_ignores_email_like_tokens() {
        let mut s = state();
        s.input = "@".into();
        s.cursor = 1;
        assert_eq!(s.suggestions().len(), 6);

        s.input = "mail me at user@example.com".into();
        s.cursor = s.input.chars().count();
        assert!(s.suggestions().is_empty());
    }

    #[test]
    fn tab_completes_a_mention_and_preserves_the_rest_of_the_prompt() {
        let mut s = state();
        s.input = "compare @src/ma later".into();
        s.cursor = "compare @src/ma".chars().count();
        assert_eq!(s.suggestions().len(), 1);

        assert!(matches!(press(&mut s, KeyCode::Tab), Action::None));
        assert_eq!(s.input, "compare @src/main.rs later");
        assert_eq!(s.cursor, "compare @src/main.rs ".chars().count());
        assert!(s.suggestions().is_empty());
    }

    #[test]
    fn enter_accepts_a_mention_without_sending() {
        let mut s = state();
        s.input = "check @docs/gu".into();
        s.cursor = s.input.chars().count();
        assert!(matches!(press(&mut s, KeyCode::Enter), Action::None));
        assert_eq!(s.input, "check @docs/guide.md ");
        assert!(s.entries.is_empty(), "accepting a mention does not submit");

        let action = press(&mut s, KeyCode::Enter);
        assert!(matches!(action, Action::Submit(prompt) if prompt == "check @docs/guide.md"));
    }

    #[test]
    fn paths_with_spaces_are_quoted_on_completion() {
        let mut s = state();
        s.input = "open @with".into();
        s.cursor = s.input.chars().count();
        let suggestions = s.suggestions();
        assert_eq!(suggestions.len(), 1);
        assert_eq!(suggestions[0].completion, "open @\"docs/with space.md\" ");
        press(&mut s, KeyCode::Tab);
        assert_eq!(s.input, "open @\"docs/with space.md\" ");
    }

    #[test]
    fn escape_dismisses_mentions_until_typing_resumes() {
        let mut s = state();
        s.input = "@sr".into();
        s.cursor = 3;
        assert!(s.palette_visible());
        assert!(matches!(press(&mut s, KeyCode::Esc), Action::None));
        assert!(s.palette_dismissed);
        assert!(!s.palette_visible());
        assert_eq!(s.input, "@sr");

        press(&mut s, KeyCode::Char('c'));
        assert!(!s.palette_dismissed);
        assert_eq!(s.input, "@src");
    }

    #[test]
    fn up_down_select_mentions_and_escape_after_dismissal_clears() {
        let mut s = state();
        s.input = "@s".into();
        s.cursor = 2;
        let labels: Vec<String> = s.suggestions().into_iter().map(|s| s.label).collect();
        assert!(labels.len() >= 2);
        press(&mut s, KeyCode::Down);
        assert_eq!(s.palette_selected, 1);
        let selected = s.suggestions()[1].label.clone();
        assert!(matches!(press(&mut s, KeyCode::Tab), Action::None));
        assert_eq!(s.input, format!("@{selected} "));

        s.input = "@sr".into();
        s.cursor = 3;
        s.palette_dismissed = true;
        press(&mut s, KeyCode::Esc);
        assert!(s.input.is_empty());
    }

    #[test]
    fn slash_completion_still_works_with_tab_and_enter() {
        let mut s = state();
        s.input = "/sk".into();
        s.cursor = 3;
        assert_eq!(s.palette_title(), " Commands ");
        assert!(matches!(press(&mut s, KeyCode::Tab), Action::None));
        assert_eq!(s.input, "/skills ");

        s.input = "/hel".into();
        s.cursor = 4;
        assert!(matches!(press(&mut s, KeyCode::Enter), Action::None));
        assert!(s.help_open);
        assert!(s.input.is_empty(), "submitted slash command clears input");
    }
}

#[cfg(test)]
mod permissions_modal_tests {
    use super::*;
    use hilo_core::session::{Session, SessionMeta};
    use std::path::PathBuf;

    fn state() -> TuiState {
        TuiState::from_session(&Session::new(SessionMeta::new(
            PathBuf::from("/repo"),
            "local",
            "qwen",
        )))
    }

    fn open_state() -> TuiState {
        let mut state = state();
        state.open_permissions_modal(vec![
            ("bash".into(), Risk::Shell),
            ("write".into(), Risk::RepositoryWrite),
        ]);
        state
    }

    fn press(state: &mut TuiState, code: KeyCode) -> Action {
        state.handle_key(KeyEvent::new(code, KeyModifiers::NONE))
    }

    #[test]
    fn slash_command_opens_permissions_only_without_arguments() {
        let mut state = state();
        state.input = "/permissions".into();
        assert!(matches!(
            press(&mut state, KeyCode::Enter),
            Action::OpenPermissions
        ));

        state.input = "/permissions clear".into();
        assert!(matches!(press(&mut state, KeyCode::Enter), Action::None));
        assert_eq!(state.status, "usage: /permissions");
    }

    #[test]
    fn enter_toggles_policy_rows_and_returns_settings_to_save() {
        let mut state = open_state();
        assert!(matches!(
            press(&mut state, KeyCode::Enter),
            Action::SaveSettings(settings) if !settings.allow_repo_reads
        ));
        assert!(!state.settings.values.allow_repo_reads);
        assert!(
            state
                .permissions_modal
                .as_ref()
                .unwrap()
                .status
                .as_deref()
                .unwrap()
                .contains("saving")
        );

        press(&mut state, KeyCode::Down);
        press(&mut state, KeyCode::Down);
        assert!(matches!(
            press(&mut state, KeyCode::Char(' ')),
            Action::SaveSettings(settings) if settings.auto_approve_shell
        ));
        assert!(state.settings.values.auto_approve_shell);
    }

    #[test]
    fn grants_are_navigable_revocable_and_clearable() {
        let mut state = open_state();
        for _ in 0..PermissionsModal::POLICY_ROWS {
            press(&mut state, KeyCode::Down);
        }
        assert_eq!(state.permissions_modal.as_ref().unwrap().selected, 4);
        assert!(matches!(
            press(&mut state, KeyCode::Delete),
            Action::RevokePermissionGrant { tool, risk }
                if tool == "bash" && risk == Risk::Shell
        ));
        assert!(matches!(
            press(&mut state, KeyCode::Enter),
            Action::RevokePermissionGrant { tool, risk }
                if tool == "bash" && risk == Risk::Shell
        ));
        press(&mut state, KeyCode::Down);
        assert!(matches!(
            press(&mut state, KeyCode::Char('x')),
            Action::RevokePermissionGrant { tool, risk }
                if tool == "write" && risk == Risk::RepositoryWrite
        ));
        assert!(matches!(
            press(&mut state, KeyCode::Char('c')),
            Action::ClearPermissionGrants
        ));
    }

    #[test]
    fn empty_grants_report_clear_noop_and_escape_closes() {
        let mut state = state();
        state.open_permissions_modal(Vec::new());
        assert!(matches!(
            press(&mut state, KeyCode::Char('c')),
            Action::None
        ));
        assert_eq!(
            state.permissions_modal.as_ref().unwrap().status.as_deref(),
            Some("no session grants to clear")
        );

        assert!(!state.transcript_mouse_active());
        press(&mut state, KeyCode::Esc);
        assert!(state.permissions_modal.is_none());
        assert!(state.transcript_mouse_active());
    }

    #[test]
    fn persistent_rules_are_navigable_revocable_and_clearable() {
        let mut state = state();
        state.open_permissions_modal_with_rules(
            vec![("bash".into(), Risk::Shell)],
            vec![("write".into(), Risk::RepositoryWrite)],
        );
        for _ in 0..5 {
            press(&mut state, KeyCode::Down);
        }
        assert_eq!(state.permissions_modal.as_ref().unwrap().selected, 5);
        assert!(matches!(
            press(&mut state, KeyCode::Delete),
            Action::RevokePersistentRule { tool, risk }
                if tool == "write" && risk == Risk::RepositoryWrite
        ));
        assert!(matches!(
            press(&mut state, KeyCode::Enter),
            Action::RevokePersistentRule { tool, risk }
                if tool == "write" && risk == Risk::RepositoryWrite
        ));
        assert!(matches!(
            press(&mut state, KeyCode::Char('C')),
            Action::ClearPersistentRules
        ));
        assert!(matches!(
            press(&mut state, KeyCode::Char('c')),
            Action::ClearPermissionGrants
        ));
    }

    #[test]
    fn empty_persistent_rules_report_clear_noop() {
        let mut state = state();
        state.open_permissions_modal_with_rules(Vec::new(), Vec::new());
        assert!(matches!(
            press(&mut state, KeyCode::Char('C')),
            Action::None
        ));
        assert_eq!(
            state.permissions_modal.as_ref().unwrap().status.as_deref(),
            Some("no persistent rules to clear")
        );
    }

    #[test]
    fn approval_p_key_persists_always_allow() {
        let mut state = state();
        state.apply_event(UiEvent::Approval {
            info: ApprovalInfo {
                request_id: "a1".into(),
                tool_name: "bash".into(),
                risk: "Shell".into(),
                summary: "run".into(),
                arguments: "{}".into(),
                ui_detail: None,
                working_dir: "/repo".into(),
            },
            respond: {
                let (tx, _rx) = tokio::sync::oneshot::channel();
                tx
            },
        });
        assert!(matches!(
            state.handle_key(KeyEvent::new(KeyCode::Char('p'), KeyModifiers::NONE)),
            Action::Approval { request_id, decision: ApprovalDecision::AlwaysAllowPersistent }
                if request_id == "a1"
        ));
    }

    #[test]
    fn sync_grants_clamps_selection_to_remaining_rows() {
        let mut state = open_state();
        for _ in 0..6 {
            press(&mut state, KeyCode::Down);
        }
        assert_eq!(state.permissions_modal.as_ref().unwrap().selected, 5);
        state.refresh_permission_grants(vec![("write".into(), Risk::RepositoryWrite)]);
        let modal = state.permissions_modal.as_ref().unwrap();
        assert_eq!(modal.grants.len(), 1);
        assert_eq!(modal.selected, 4);
        state.refresh_permission_grants(Vec::new());
        assert_eq!(state.permissions_modal.as_ref().unwrap().selected, 3);
    }
}

#[cfg(test)]
mod call_tree_tests {
    use super::*;
    use hilo_core::session::{Session, SessionMeta};
    use std::path::PathBuf;

    fn state() -> TuiState {
        TuiState::from_session(&Session::new(SessionMeta::new(
            PathBuf::from("/repo"),
            "local",
            "qwen",
        )))
    }

    #[test]
    fn nested_code_mode_events_keep_parent_and_depth_on_the_child_card() {
        let mut state = state();
        let child_scope = ToolScope {
            parent_id: Some("exec_1".into()),
            depth: 1,
        };
        state.apply_event(UiEvent::ToolStart {
            id: "exec_1".into(),
            name: "execute".into(),
            args: r#"{"code":"read(\"a.txt\")"}"#.into(),
            scope: ToolScope::root(),
        });
        state.apply_event(UiEvent::ToolPending {
            id: "read_1".into(),
            name: "read".into(),
            args: r#"{"path":"a.txt"}"#.into(),
            scope: child_scope.clone(),
        });
        state.apply_event(UiEvent::ToolStart {
            id: "read_1".into(),
            name: "read".into(),
            args: r#"{"path":"a.txt"}"#.into(),
            scope: child_scope.clone(),
        });
        state.apply_event(UiEvent::ToolResult {
            id: "read_1".into(),
            name: "read".into(),
            is_error: false,
            preview: "hello".into(),
            ui_detail: None,
            scope: child_scope.clone(),
        });
        state.apply_event(UiEvent::ToolResult {
            id: "exec_1".into(),
            name: "execute".into(),
            is_error: false,
            preview: "hello".into(),
            ui_detail: None,
            scope: ToolScope::root(),
        });

        let tools: Vec<&TranscriptEntry> = state
            .entries
            .iter()
            .filter(|entry| entry.speaker == Speaker::Tool)
            .collect();
        assert_eq!(tools.len(), 2);
        assert_eq!(tools[0].tool_call_id.as_deref(), Some("exec_1"));
        assert_eq!(tools[0].tool_depth, 0);
        assert_eq!(tools[0].tool_parent_id, None);
        assert!(!tools[0].tool_running);
        assert_eq!(tools[1].tool_call_id.as_deref(), Some("read_1"));
        assert_eq!(tools[1].tool_depth, 1);
        assert_eq!(tools[1].tool_parent_id.as_deref(), Some("exec_1"));
        assert!(!tools[1].tool_running);
        assert!(!tools[1].tool_pending_approval);
    }

    #[test]
    fn pending_nested_card_is_reused_when_execution_starts() {
        let mut state = state();
        let child_scope = ToolScope {
            parent_id: Some("exec_1".into()),
            depth: 1,
        };
        state.pending_tool_in(
            "bash_1",
            "bash",
            r#"{"command":"echo hi"}"#,
            child_scope.clone(),
        );
        state.start_tool_in(
            "bash_1",
            "bash",
            r#"{"command":"echo hi"}"#,
            child_scope.clone(),
        );
        let tools: Vec<&TranscriptEntry> = state
            .entries
            .iter()
            .filter(|entry| entry.speaker == Speaker::Tool)
            .collect();
        assert_eq!(tools.len(), 1);
        assert!(tools[0].tool_running);
        assert!(!tools[0].tool_pending_approval);
        assert_eq!(tools[0].tool_depth, 1);
        assert_eq!(tools[0].tool_parent_id.as_deref(), Some("exec_1"));
    }
}

#[cfg(test)]
mod status_modal_tests {
    use super::*;
    use hilo_core::session::{Session, SessionMeta, SessionMetrics};
    use std::path::PathBuf;

    fn press(state: &mut TuiState, code: KeyCode) -> Action {
        state.handle_key(KeyEvent::new(code, KeyModifiers::NONE))
    }

    fn state() -> TuiState {
        TuiState::from_session(&Session::new(SessionMeta::new(
            PathBuf::from("/repo"),
            "local",
            "qwen",
        )))
    }

    #[test]
    fn slash_status_and_alias_open_modal_only_without_arguments() {
        let mut state = state();
        state.input = "/status".into();
        assert!(matches!(press(&mut state, KeyCode::Enter), Action::None));
        assert!(state.status_open);
        assert!(!state.transcript_mouse_active());

        press(&mut state, KeyCode::Down);
        press(&mut state, KeyCode::Down);
        press(&mut state, KeyCode::PageDown);
        assert_eq!(state.status_scroll, 10);
        press(&mut state, KeyCode::Up);
        assert_eq!(state.status_scroll, 9);
        press(&mut state, KeyCode::Esc);
        assert!(!state.status_open);
        assert!(state.transcript_mouse_active());

        state.input = "/metrics".into();
        press(&mut state, KeyCode::Enter);
        assert!(state.status_open);
        press(&mut state, KeyCode::Char('q'));
        assert!(!state.status_open);

        state.input = "/status extra".into();
        assert!(matches!(press(&mut state, KeyCode::Enter), Action::None));
        assert!(!state.status_open);
        assert_eq!(state.status, "usage: /status");
    }

    #[test]
    fn status_palette_completion_lists_the_command() {
        let mut state = state();
        state.input = "/sta".into();
        let suggestions = state.suggestions();
        assert!(
            suggestions
                .iter()
                .any(|suggestion| suggestion.label == "/status")
        );
    }

    #[test]
    fn finish_accumulates_session_metrics_and_restores_them() {
        let mut state = state();
        state.running = true;
        state.turn_started = Some(Instant::now());
        state.finish(Ok(TurnOutcome {
            text: "done".into(),
            tool_calls: 2,
            usage: TokenUsage {
                input_tokens: Some(500),
                output_tokens: Some(40),
            },
            total_usage: TokenUsage {
                input_tokens: Some(900),
                output_tokens: Some(60),
            },
            context_tokens: Some(500),
            elapsed: Duration::from_millis(2_400),
        }));
        assert!(state.status.contains("2 tool call(s)"));
        assert!(state.status.contains("↑900 ↓60"));
        assert_eq!(state.session_metrics.turns, 1);
        assert_eq!(state.session_metrics.tool_calls, 2);
        assert_eq!(state.session_metrics.input_tokens, 900);
        assert_eq!(state.session_metrics.output_tokens, 60);
        assert_eq!(state.session_metrics.elapsed_ms, 2_400);
        assert_eq!(state.turn_tool_calls, 2);

        state.running = true;
        state.turn_started = Some(Instant::now());
        state.finish(Ok(TurnOutcome {
            text: "again".into(),
            tool_calls: 1,
            usage: TokenUsage::default(),
            total_usage: TokenUsage {
                input_tokens: Some(600),
                output_tokens: Some(50),
            },
            context_tokens: Some(700),
            elapsed: Duration::from_millis(1_100),
        }));
        assert_eq!(state.session_metrics.turns, 2);
        assert_eq!(state.session_metrics.tool_calls, 3);
        assert_eq!(state.session_metrics.input_tokens, 1_500);
        assert_eq!(state.session_metrics.output_tokens, 110);
        assert_eq!(state.session_metrics.elapsed_ms, 3_500);

        let mut session = Session::new(SessionMeta::new(PathBuf::from("/repo"), "local", "qwen"));
        session.meta.metrics = state.session_metrics.clone();
        let restored = TuiState::from_session(&session);
        assert_eq!(restored.session_metrics, state.session_metrics);
    }

    #[test]
    fn default_subagent_outcome_does_not_create_a_fake_turn() {
        let mut state = state();
        state.running = true;
        state.finish(Ok(TurnOutcome::default()));
        assert_eq!(state.session_metrics, SessionMetrics::default());
    }

    #[test]
    fn live_turn_tool_count_tracks_pending_and_started_cards_once() {
        let mut state = state();
        state.pending_tool("call_1", "bash", r#"{"command":"echo hi"}"#);
        assert_eq!(state.turn_tool_calls, 1);
        state.start_tool("call_1", "bash", r#"{"command":"echo hi"}"#);
        assert_eq!(state.turn_tool_calls, 1);
        state.finish_tool("call_1", "bash", false, "ok", None);
        assert_eq!(state.turn_tool_calls, 1);
        state.start_tool("call_2", "read", r#"{"path":"a"}"#);
        assert_eq!(state.turn_tool_calls, 2);
    }

    #[test]
    fn token_summary_handles_partial_usage() {
        assert_eq!(token_summary(&TokenUsage::default()), None);
        assert_eq!(
            token_summary(&TokenUsage {
                input_tokens: None,
                output_tokens: Some(80),
            })
            .as_deref(),
            Some("↓80")
        );
        assert_eq!(
            token_summary(&TokenUsage {
                input_tokens: Some(1_200),
                output_tokens: None,
            })
            .as_deref(),
            Some("↑1.2k")
        );
    }
}

#[cfg(test)]
mod session_picker_upgrade_tests {
    use super::*;
    use hilo_core::session::{Session, SessionMeta};
    use std::path::PathBuf;

    fn press(state: &mut TuiState, code: KeyCode) -> Action {
        state.handle_key(KeyEvent::new(code, KeyModifiers::NONE))
    }

    fn meta(id: &str, title: Option<&str>, endpoint: &str, model: &str) -> SessionMeta {
        let mut meta = SessionMeta::new(PathBuf::from("/repo"), endpoint, model);
        meta.id = id.into();
        meta.title = title.map(str::to_string);
        meta
    }

    fn state_with(sessions: Vec<SessionMeta>) -> TuiState {
        let mut state = TuiState::from_session(&Session::new(SessionMeta::new(
            PathBuf::from("/repo"),
            "local",
            "qwen",
        )));
        state.open_session_picker(sessions);
        state
    }

    #[test]
    fn filter_narrows_sessions_and_maps_selection_to_filtered_rows() {
        let mut state = state_with(vec![
            meta("aaaa1111", Some("Fix login bug"), "local", "qwen"),
            meta("bbbb2222", Some("Refactor parser"), "cloud", "gpt-test"),
            meta("cccc3333", None, "cloud", "other-model"),
        ]);
        press(&mut state, KeyCode::Char('/'));
        assert!(state.session_picker_filtering);
        for character in "parser".chars() {
            press(&mut state, KeyCode::Char(character));
        }
        assert_eq!(state.session_filter, "parser");
        let matches: Vec<&str> = state
            .session_picker_matches()
            .into_iter()
            .map(|meta| meta.id.as_str())
            .collect();
        assert_eq!(matches, vec!["bbbb2222"]);
        assert!(
            matches!(press(&mut state, KeyCode::Enter), Action::None),
            "Enter while typing filter exits filter mode without resuming"
        );
        assert!(!state.session_picker_filtering);
        assert!(state.session_picker_open);
        assert!(matches!(
            press(&mut state, KeyCode::Enter),
            Action::ResumeSession(id) if id == "bbbb2222"
        ));

        // Matching endpoint/model and clearing with Ctrl+U.
        let mut state = state_with(vec![
            meta("aaaa1111", Some("Alpha"), "local", "qwen"),
            meta("bbbb2222", Some("Beta"), "cloud", "gpt-test"),
        ]);
        press(&mut state, KeyCode::Char('/'));
        for character in "gpt".chars() {
            press(&mut state, KeyCode::Char(character));
        }
        assert_eq!(state.session_picker_len(), 1);
        for _ in 0..3 {
            press(&mut state, KeyCode::Backspace);
        }
        assert_eq!(state.session_filter, "");
        assert_eq!(state.session_picker_len(), 2);
        press(&mut state, KeyCode::Char('x'));
        state.handle_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
        assert!(state.session_filter.is_empty());
        assert!(state.session_picker_filtering);
        press(&mut state, KeyCode::Esc);
        assert!(!state.session_picker_filtering);
        assert!(state.session_picker_open);
        press(&mut state, KeyCode::Esc);
        assert!(!state.session_picker_open);
    }

    #[test]
    fn picker_navigation_supports_home_end_and_paging_with_filter() {
        let sessions = (0..12)
            .map(|index| {
                meta(
                    &format!("{:08}", index),
                    Some(&format!("session {index}")),
                    "local",
                    "qwen",
                )
            })
            .collect();
        let mut state = state_with(sessions);
        state.session_filter = "session 1".into();
        assert_eq!(state.session_picker_len(), 3);
        press(&mut state, KeyCode::End);
        assert_eq!(state.session_picker_selected, 2);
        press(&mut state, KeyCode::Home);
        assert_eq!(state.session_picker_selected, 0);
        press(&mut state, KeyCode::PageDown);
        assert_eq!(state.session_picker_selected, 2);
        press(&mut state, KeyCode::PageUp);
        assert_eq!(state.session_picker_selected, 0);
        press(&mut state, KeyCode::Down);
        assert!(matches!(
            press(&mut state, KeyCode::Enter),
            Action::ResumeSession(id) if id == "00000010"
        ));
    }

    #[test]
    fn delete_in_filtered_picker_targets_visible_session_and_clamps_after_reload() {
        let mut state = state_with(vec![
            meta("aaaa1111", Some("Alpha"), "local", "qwen"),
            meta("bbbb2222", Some("Beta"), "local", "qwen"),
        ]);
        state.session_filter = "beta".into();
        assert!(matches!(
            press(&mut state, KeyCode::Char('d')),
            Action::None
        ));
        assert_eq!(state.session_delete_confirm.as_deref(), Some("bbbb2222"));
        press(&mut state, KeyCode::Char('y'));
        state.reload_session_picker(vec![meta("aaaa1111", Some("Alpha"), "local", "qwen")]);
        assert_eq!(state.session_picker_len(), 0);
        assert_eq!(state.session_picker_selected, 0);
        assert!(state.session_picker_open);
        press(&mut state, KeyCode::Enter);
        assert!(matches!(press(&mut state, KeyCode::Enter), Action::None));
    }

    #[test]
    fn rename_in_picker_targets_the_selected_saved_session() {
        let mut state = state_with(vec![
            meta("aaaa1111", Some("Alpha"), "local", "qwen"),
            meta("bbbb2222", Some("Beta"), "local", "qwen"),
        ]);
        state.session_filter = "beta".into();
        assert!(matches!(
            press(&mut state, KeyCode::Char('r')),
            Action::None
        ));
        assert_eq!(state.rename_target.as_deref(), Some("bbbb2222"));
        let dialog = state.rename.as_ref().expect("rename dialog opens");
        assert_eq!(dialog.input, "Beta");
        for _ in 0..4 {
            press(&mut state, KeyCode::Backspace);
        }
        for character in "Gamma".chars() {
            press(&mut state, KeyCode::Char(character));
        }
        assert!(matches!(
            press(&mut state, KeyCode::Enter),
            Action::RenameSavedSession { id, title } if id == "bbbb2222" && title == "Gamma"
        ));
        assert!(state.rename.is_none());
        assert!(state.rename_target.is_none());
        assert!(state.session_picker_open);

        // Cancel keeps the picker open and clears the target.
        press(&mut state, KeyCode::Char('r'));
        assert!(state.rename.is_some());
        press(&mut state, KeyCode::Esc);
        assert!(state.rename.is_none());
        assert!(state.rename_target.is_none());
        assert!(state.session_picker_open);
    }
}

#[cfg(test)]
mod paste_tests {
    use super::*;
    use hilo_core::session::{Session, SessionMeta};
    use std::path::PathBuf;

    fn state() -> TuiState {
        TuiState::from_session(&Session::new(SessionMeta::new(
            PathBuf::from("/repo"),
            "local",
            "qwen",
        )))
    }

    fn press(state: &mut TuiState, code: KeyCode) -> Action {
        state.handle_key(KeyEvent::new(code, KeyModifiers::NONE))
    }

    #[test]
    fn normalizes_line_endings_tabs_controls_and_trailing_newlines() {
        assert_eq!(
            normalize_pasted_text("a\r\nb\rc\td\u{7}e\n\n"),
            "a\nb\nc    de"
        );
        assert_eq!(normalize_pasted_text(""), "");
        assert_eq!(normalize_pasted_text("\r\n"), "");
    }

    #[test]
    fn small_paste_inserts_at_cursor_and_preserves_newlines() {
        let mut state = state();
        state.input = "hello world".into();
        state.cursor = 5;
        state.paste_text(" big\r\nline");
        assert_eq!(state.input, "hello big\nline world");
        assert_eq!(state.cursor, 14);
        assert!(state.paste_chunks.is_empty());
    }

    #[test]
    fn large_paste_becomes_a_placeholder_and_expands_on_submit() {
        let mut state = state();
        let body = (1..=12)
            .map(|index| format!("line {index:02}"))
            .collect::<Vec<_>>()
            .join("\n");
        state.paste_text(&format!("{body}\n"));
        assert_eq!(state.paste_chunks.len(), 1);
        assert!(state.input.starts_with("[Pasted text #1 · 12 lines"));
        assert!(state.input.chars().count() < 80);
        assert!(state.status.contains("expands on send"));

        let action = press(&mut state, KeyCode::Enter);
        assert!(matches!(action, Action::Submit(prompt) if prompt == body));
        assert!(state.input.is_empty());
        assert!(state.paste_chunks.is_empty());
    }

    #[test]
    fn large_paste_queued_while_running_expands_before_queueing() {
        let mut state = state();
        state.running = true;
        let body = "x".repeat(LARGE_PASTE_CHARS + 50);
        state.paste_text(&body);
        assert_eq!(state.paste_chunks.len(), 1);
        assert!(
            matches!(press(&mut state, KeyCode::Enter), Action::None),
            "running Enter queues rather than submits"
        );
        assert_eq!(state.prompt_queue, vec![body]);
        assert!(state.input.is_empty());
        assert!(state.paste_chunks.is_empty());
    }

    #[test]
    fn backspace_removes_a_placeholder_atomically_and_escape_clears_it() {
        let mut state = state();
        let body = "z".repeat(LARGE_PASTE_CHARS + 1);
        state.paste_text(&body);
        assert!(state.input.starts_with("[Pasted text #1"));
        press(&mut state, KeyCode::Char('!'));
        assert!(state.input.ends_with('!'));
        press(&mut state, KeyCode::Backspace);
        assert!(state.input.starts_with("[Pasted text #1"));
        press(&mut state, KeyCode::Backspace);
        assert!(state.input.is_empty());
        assert!(state.paste_chunks.is_empty());

        state.paste_text(&body);
        assert_eq!(state.paste_chunks.len(), 1);
        press(&mut state, KeyCode::Esc);
        assert!(state.input.is_empty());
        assert!(state.paste_chunks.is_empty());
    }

    #[test]
    fn oversized_paste_is_ignored_with_a_status_message() {
        let mut state = state();
        let huge = "a".repeat(MAX_PASTE_CHARS + 1);
        state.paste_text(&huge);
        assert!(state.input.is_empty());
        assert!(state.paste_chunks.is_empty());
        assert!(state.status.contains("exceeds"));
    }

    #[test]
    fn paste_routes_to_active_single_line_text_fields() {
        // Rename dialog preserves cursor position and flattens newlines.
        let mut rename_state = state();
        rename_state.input = "/rename".into();
        press(&mut rename_state, KeyCode::Enter);
        press(&mut rename_state, KeyCode::Left);
        rename_state.paste_text("big\r\nname");
        let rename = rename_state.rename.as_ref().expect("rename dialog open");
        assert_eq!(rename.input, "big name");
        assert_eq!(rename.cursor, 8);

        // Session picker filter accepts pasted text only while filtering.
        let mut picker_state = state();
        let mut meta = SessionMeta::new(PathBuf::from("/repo"), "local", "qwen");
        meta.id = "aaaa1111".into();
        meta.title = Some("Needle session".into());
        picker_state.open_session_picker(vec![meta]);
        picker_state.paste_text("Needle");
        assert!(picker_state.session_filter.is_empty());
        press(&mut picker_state, KeyCode::Char('/'));
        picker_state.paste_text("Needle\r\n");
        assert_eq!(picker_state.session_filter, "Needle");
        assert_eq!(picker_state.session_picker_len(), 1);

        // Search prompt receives flattened text and updates live matches.
        let mut search_state = state();
        search_state.entries.push(TranscriptEntry::new(
            Speaker::Assistant,
            "find the needle here",
        ));
        search_state.input = "/find".into();
        press(&mut search_state, KeyCode::Enter);
        assert!(search_state.search_open);
        search_state.paste_text("need\r\nle");
        assert_eq!(search_state.search_query, "need le");
        assert!(search_state.search_matches.is_empty());

        // Settings text editing accepts text, number editing keeps digits only.
        let mut settings_state = state();
        settings_state.input = "/settings".into();
        press(&mut settings_state, KeyCode::Enter);
        assert!(settings_state.settings.open);
        press(&mut settings_state, KeyCode::Enter);
        settings_state.paste_text("gpt\r\n4");
        assert_eq!(settings_state.settings.editing.as_deref(), Some("gpt 4"));
        press(&mut settings_state, KeyCode::Esc);
        let numeric_row = settings_state
            .settings
            .rows()
            .iter()
            .position(|row| row.label == "max tool iterations per turn")
            .unwrap();
        for _ in 0..numeric_row {
            press(&mut settings_state, KeyCode::Down);
        }
        press(&mut settings_state, KeyCode::Enter);
        settings_state.paste_text("x42\r\n7");
        assert_eq!(settings_state.settings.editing.as_deref(), Some("20427"));
    }

    #[test]
    fn paste_is_ignored_while_non_text_modals_are_open() {
        let mut state = state();
        state.status_open = true;
        state.paste_text("ignored");
        assert!(state.input.is_empty());
        assert!(state.paste_chunks.is_empty());
    }
}

#[cfg(test)]
mod composer_edit_tests {
    use super::*;
    use hilo_core::session::{Session, SessionMeta};
    use std::path::PathBuf;

    fn state() -> TuiState {
        TuiState::from_session(&Session::new(SessionMeta::new(
            PathBuf::from("/repo"),
            "local",
            "qwen",
        )))
    }

    fn press(state: &mut TuiState, code: KeyCode) -> Action {
        state.handle_key(KeyEvent::new(code, KeyModifiers::NONE))
    }

    fn press_mod(state: &mut TuiState, code: KeyCode, modifiers: KeyModifiers) -> Action {
        state.handle_key(KeyEvent::new(code, modifiers))
    }

    fn type_text(state: &mut TuiState, text: &str) {
        for character in text.chars() {
            press(state, KeyCode::Char(character));
        }
    }

    fn ctrl(state: &mut TuiState, character: char) {
        press_mod(state, KeyCode::Char(character), KeyModifiers::CONTROL);
    }

    #[test]
    fn typing_run_undoes_and_redoes_as_one_step() {
        let mut state = state();
        type_text(&mut state, "hello");
        assert_eq!(state.input, "hello");
        assert_eq!(state.cursor, 5);

        ctrl(&mut state, 'z');
        assert_eq!(state.input, "");
        assert_eq!(state.cursor, 0);
        assert_eq!(state.status, "undo");

        press_mod(
            &mut state,
            KeyCode::Char('z'),
            KeyModifiers::CONTROL | KeyModifiers::SHIFT,
        );
        assert_eq!(state.input, "hello");
        assert_eq!(state.cursor, 5);
        assert_eq!(state.status, "redo");

        ctrl(&mut state, 'z');
        assert_eq!(state.input, "");
        ctrl(&mut state, 'r');
        assert_eq!(state.input, "hello");

        ctrl(&mut state, 'z');
        type_text(&mut state, "x");
        assert_eq!(state.input, "x");
        ctrl(&mut state, 'r');
        assert_eq!(state.input, "x", "a fresh edit clears the redo stack");
        assert_eq!(state.status, "nothing to redo");
    }

    #[test]
    fn consecutive_deletions_group_but_new_typing_does_not() {
        let mut state = state();
        type_text(&mut state, "abc");
        press(&mut state, KeyCode::Backspace);
        press(&mut state, KeyCode::Backspace);
        assert_eq!(state.input, "a");

        ctrl(&mut state, 'z');
        assert_eq!(state.input, "abc");
        assert_eq!(state.cursor, 3);
        ctrl(&mut state, 'z');
        assert_eq!(state.input, "");
        ctrl(&mut state, 'r');
        assert_eq!(state.input, "abc");
        ctrl(&mut state, 'r');
        assert_eq!(state.input, "a");
    }

    #[test]
    fn cursor_movement_breaks_the_typing_undo_group() {
        let mut state = state();
        type_text(&mut state, "hello");
        press(&mut state, KeyCode::Left);
        press(&mut state, KeyCode::Left);
        assert_eq!(state.cursor, 3);
        type_text(&mut state, "X");
        assert_eq!(state.input, "helXlo");
        assert_eq!(state.cursor, 4);

        ctrl(&mut state, 'z');
        assert_eq!(state.input, "hello");
        assert_eq!(state.cursor, 3);
        ctrl(&mut state, 'z');
        assert_eq!(state.input, "");
    }

    #[test]
    fn word_motion_steps_over_words_punctuation_and_unicode() {
        let mut state = state();
        state.input = "foo bar.baz  qux".into();
        state.cursor = state.input.chars().count();

        press_mod(&mut state, KeyCode::Left, KeyModifiers::CONTROL);
        assert_eq!(state.cursor, 13, "start of qux");
        press_mod(&mut state, KeyCode::Left, KeyModifiers::ALT);
        assert_eq!(state.cursor, 8, "start of baz");
        press_mod(&mut state, KeyCode::Left, KeyModifiers::CONTROL);
        assert_eq!(state.cursor, 7, "the dot is its own punctuation run");
        press_mod(&mut state, KeyCode::Left, KeyModifiers::CONTROL);
        assert_eq!(state.cursor, 4, "start of bar");
        press_mod(&mut state, KeyCode::Left, KeyModifiers::CONTROL);
        assert_eq!(state.cursor, 0, "start of foo");

        press_mod(&mut state, KeyCode::Right, KeyModifiers::CONTROL);
        assert_eq!(state.cursor, 3, "end of foo");
        press_mod(&mut state, KeyCode::Right, KeyModifiers::ALT);
        assert_eq!(state.cursor, 7, "end of bar");
        press_mod(&mut state, KeyCode::Right, KeyModifiers::CONTROL);
        assert_eq!(state.cursor, 8, "end of the dot");
        press_mod(&mut state, KeyCode::Right, KeyModifiers::CONTROL);
        assert_eq!(state.cursor, 11, "end of baz");
        press_mod(&mut state, KeyCode::Right, KeyModifiers::CONTROL);
        assert_eq!(state.cursor, 16, "end of qux");

        state.input = "héllo 世界".into();
        state.cursor = state.input.chars().count();
        press_mod(&mut state, KeyCode::Left, KeyModifiers::CONTROL);
        assert_eq!(state.cursor, 6);
        press_mod(&mut state, KeyCode::Left, KeyModifiers::CONTROL);
        assert_eq!(state.cursor, 0);
        press_mod(&mut state, KeyCode::Right, KeyModifiers::CONTROL);
        assert_eq!(state.cursor, 5);
    }

    #[test]
    fn word_deletion_handles_backward_forward_and_ctrl_w() {
        let mut state = state();
        state.input = "foo bar.baz  qux".into();
        state.cursor = state.input.chars().count();

        press_mod(&mut state, KeyCode::Backspace, KeyModifiers::CONTROL);
        assert_eq!(state.input, "foo bar.baz  ");
        assert_eq!(state.cursor, 13);
        press_mod(&mut state, KeyCode::Backspace, KeyModifiers::ALT);
        assert_eq!(state.input, "foo bar.");
        assert_eq!(state.cursor, 8);
        ctrl(&mut state, 'w');
        assert_eq!(state.input, "foo bar");
        assert_eq!(state.cursor, 7);
        ctrl(&mut state, 'w');
        assert_eq!(state.input, "foo ");
        assert_eq!(state.cursor, 4);

        ctrl(&mut state, 'z');
        assert_eq!(state.input, "foo bar");
        assert_eq!(state.cursor, 7);

        state.input = "foo bar".into();
        state.cursor = 0;
        press_mod(&mut state, KeyCode::Delete, KeyModifiers::CONTROL);
        assert_eq!(state.input, " bar");
        assert_eq!(state.cursor, 0);
        press_mod(&mut state, KeyCode::Delete, KeyModifiers::ALT);
        assert_eq!(state.input, "");
        ctrl(&mut state, 'z');
        assert_eq!(state.input, " bar");
        ctrl(&mut state, 'z');
        assert_eq!(state.input, "foo bar");
    }

    #[test]
    fn plain_delete_removes_forward_and_is_undoable() {
        let mut state = state();
        state.input = "abc".into();
        state.cursor = 1;
        press(&mut state, KeyCode::Delete);
        assert_eq!(state.input, "ac");
        assert_eq!(state.cursor, 1);
        ctrl(&mut state, 'z');
        assert_eq!(state.input, "abc");
        assert_eq!(state.cursor, 1);

        // Delete at the end is a no-op and does not add an undo step.
        state.cursor = 3;
        press(&mut state, KeyCode::Delete);
        assert_eq!(state.input, "abc");
        assert!(state.undo_stack.is_empty());
        assert_eq!(state.redo_stack.len(), 1, "no-op delete kept redo intact");
    }

    #[test]
    fn paste_placeholders_are_atomic_for_delete_and_restored_by_undo() {
        let mut state = state();
        let body = (1..=12)
            .map(|index| format!("line {index:02}"))
            .collect::<Vec<_>>()
            .join("\n");
        state.paste_text(&format!("{body}\n"));
        assert_eq!(state.paste_chunks.len(), 1);
        let token = state.input.clone();

        ctrl(&mut state, 'z');
        assert_eq!(state.input, "");
        assert!(state.paste_chunks.is_empty());
        ctrl(&mut state, 'r');
        assert_eq!(state.input, token);
        assert_eq!(state.paste_chunks.len(), 1);

        press(&mut state, KeyCode::Home);
        press(&mut state, KeyCode::Delete);
        assert_eq!(state.input, "");
        assert!(state.paste_chunks.is_empty());
        ctrl(&mut state, 'z');
        assert_eq!(state.input, token);
        assert_eq!(state.paste_chunks.len(), 1);
        assert!(
            matches!(press(&mut state, KeyCode::Enter), Action::Submit(prompt) if prompt == body)
        );
        assert!(state.undo_stack.is_empty());
    }

    #[test]
    fn escape_clear_and_history_recall_are_undoable() {
        let mut edit_state = state();
        type_text(&mut edit_state, "hello");
        press(&mut edit_state, KeyCode::Esc);
        assert_eq!(edit_state.input, "");
        ctrl(&mut edit_state, 'z');
        assert_eq!(edit_state.input, "hello");
        assert_eq!(edit_state.cursor, 5);

        let mut history_state = state();
        history_state.prompt_history = vec!["first".into(), "second".into()];
        type_text(&mut history_state, "draft");
        press(&mut history_state, KeyCode::Up);
        assert_eq!(history_state.input, "second");
        ctrl(&mut history_state, 'z');
        assert_eq!(history_state.input, "draft");
        assert_eq!(history_state.cursor, 5);
    }

    #[test]
    fn undo_history_is_bounded_and_starts_fresh_after_submit() {
        let mut state = state();
        for index in 0..(MAX_COMPOSER_UNDO + 20) {
            press(&mut state, KeyCode::Left);
            type_text(&mut state, "x");
            press(&mut state, KeyCode::End);
            let _ = index;
        }
        assert_eq!(state.undo_stack.len(), MAX_COMPOSER_UNDO);

        state.input.clear();
        state.cursor = 0;
        state.clear_composer_undo();
        type_text(&mut state, "hello");
        assert!(
            matches!(press(&mut state, KeyCode::Enter), Action::Submit(prompt) if prompt == "hello")
        );
        ctrl(&mut state, 'z');
        assert_eq!(state.input, "");
        assert_eq!(state.status, "nothing to undo");
    }
}

#[cfg(test)]
mod theme_settings_tests {
    use super::*;
    use hilo_core::config::{Theme, ThemeColorKey};
    use hilo_core::session::{Session, SessionMeta};
    use std::path::PathBuf;

    fn state() -> TuiState {
        TuiState::from_session(&Session::new(SessionMeta::new(
            PathBuf::from("/repo"),
            "local",
            "qwen",
        )))
    }

    fn press(state: &mut TuiState, code: KeyCode) -> Action {
        state.handle_key(KeyEvent::new(code, KeyModifiers::NONE))
    }

    fn index_of(predicate: impl Fn(&SettingRow) -> bool) -> usize {
        let state = state();
        state
            .settings
            .rows()
            .iter()
            .position(predicate)
            .expect("setting row")
    }

    #[test]
    fn theme_cycles_through_custom_and_custom_base_cycles_presets() {
        assert_eq!(Theme::Dark.next(), Theme::Light);
        assert_eq!(Theme::Light.next(), Theme::HighContrast);
        assert_eq!(Theme::HighContrast.next(), Theme::Custom);
        assert_eq!(Theme::Custom.next(), Theme::Dark);
        assert_eq!(Theme::Custom.previous(), Theme::HighContrast);

        let mut state = state();
        state.input = "/settings".into();
        press(&mut state, KeyCode::Enter);
        let theme = index_of(|row| row.label == "theme");
        state.settings.selected = theme;
        for _ in 0..3 {
            press(&mut state, KeyCode::Enter);
        }
        assert_eq!(state.settings.values.theme, Theme::Custom);

        let base = index_of(|row| row.label == "base preset");
        state.settings.selected = base;
        press(&mut state, KeyCode::Enter);
        assert_eq!(state.settings.values.custom_theme.base, Theme::Light);
        press(&mut state, KeyCode::Enter);
        assert_eq!(state.settings.values.custom_theme.base, Theme::HighContrast);
        press(&mut state, KeyCode::Left);
        assert_eq!(state.settings.values.custom_theme.base, Theme::Light);
    }

    #[test]
    fn custom_theme_color_rows_validate_commit_and_clear() {
        let mut state = state();
        state.input = "/settings".into();
        press(&mut state, KeyCode::Enter);
        let accent = index_of(|row| row.label == "accent");
        state.settings.selected = accent;
        assert_eq!(state.settings.rows()[accent].value, "(base)");
        assert_eq!(state.settings.rows()[accent].kind, SettingKind::Text);

        press(&mut state, KeyCode::Enter);
        assert_eq!(state.settings.editing.as_deref(), Some(""));
        for character in "#ff8700".chars() {
            press(&mut state, KeyCode::Char(character));
        }
        press(&mut state, KeyCode::Enter);
        assert_eq!(
            state
                .settings
                .values
                .custom_theme
                .get(ThemeColorKey::Accent),
            Some("#ff8700")
        );
        assert_eq!(state.settings.rows()[accent].value, "#ff8700");

        // Invalid colors keep editing active and report an error.
        press(&mut state, KeyCode::Enter);
        assert_eq!(state.settings.editing.as_deref(), Some("#ff8700"));
        state.settings.editing = Some("not-a-color".into());
        press(&mut state, KeyCode::Enter);
        assert!(state.settings.editing.is_some());
        assert!(
            state
                .settings
                .status
                .as_deref()
                .is_some_and(|status| status.contains("invalid color"))
        );

        state.settings.editing = Some("cyan".into());
        press(&mut state, KeyCode::Enter);
        assert_eq!(
            state
                .settings
                .values
                .custom_theme
                .get(ThemeColorKey::Accent),
            Some("cyan")
        );

        // Clearing the field removes the override and restores inheritance.
        press(&mut state, KeyCode::Enter);
        state.settings.editing = Some(String::new());
        press(&mut state, KeyCode::Enter);
        assert_eq!(
            state
                .settings
                .values
                .custom_theme
                .get(ThemeColorKey::Accent),
            None
        );
        assert_eq!(state.settings.rows()[accent].value, "(base)");
        assert!(state.settings.status.is_none());
    }

    #[test]
    fn escape_discards_custom_theme_edits_with_the_rest_of_settings() {
        let mut state = state();
        state.settings.open = true;
        let accent = index_of(|row| row.label == "accent");
        state.settings.selected = accent;
        press(&mut state, KeyCode::Enter);
        for character in "magenta".chars() {
            press(&mut state, KeyCode::Char(character));
        }
        press(&mut state, KeyCode::Enter);
        assert_eq!(
            state
                .settings
                .values
                .custom_theme
                .get(ThemeColorKey::Accent),
            Some("magenta")
        );
        press(&mut state, KeyCode::Esc);
        assert!(!state.settings.open);
        assert_eq!(
            state
                .settings
                .values
                .custom_theme
                .get(ThemeColorKey::Accent),
            None
        );
    }
}

#[cfg(test)]
mod settings_key_routing_tests {
    use super::*;
    use hilo_core::session::{Session, SessionMeta};
    use std::path::PathBuf;

    fn state() -> TuiState {
        TuiState::from_session(&Session::new(SessionMeta::new(
            PathBuf::from("/repo"),
            "local",
            "qwen",
        )))
    }

    fn press(state: &mut TuiState, code: KeyCode) -> Action {
        state.handle_key(KeyEvent::new(code, KeyModifiers::NONE))
    }

    #[test]
    fn settings_navigation_wins_over_composer_history_and_transcript_focus() {
        let mut state = state();
        state.prompt_history = vec!["old prompt".into()];
        state.settings.open = true;
        state.settings.selected = 3;

        press(&mut state, KeyCode::Up);
        assert_eq!(state.settings.selected, 2);
        assert!(state.input.is_empty(), "settings must not recall history");
        assert_eq!(state.history_index, None);

        press(&mut state, KeyCode::Down);
        assert_eq!(state.settings.selected, 3);
        assert!(state.input.is_empty());
        assert_eq!(state.history_index, None);

        // A focusable transcript entry must not steal navigation either.
        state.prompt_history.clear();
        state
            .entries
            .push(TranscriptEntry::new(Speaker::Tool, "read file"));
        state.settings.selected = 4;
        press(&mut state, KeyCode::Up);
        assert_eq!(state.settings.selected, 3);
        assert!(!state.transcript_focus);
    }

    #[test]
    fn settings_still_handles_escape_save_and_edit_clear() {
        let mut state = state();
        state.settings.open = true;
        state.settings.selected = 0;
        state.settings.editing = Some("example".into());
        let _ = state.handle_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
        assert_eq!(state.settings.editing.as_deref(), Some(""));

        state.settings.editing = None;
        state.settings.values.base_url = "http://localhost:11434".into();
        let action = state.handle_key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL));
        assert!(matches!(action, Action::SaveSettings(_)));

        press(&mut state, KeyCode::Esc);
        assert!(!state.settings.open);
    }
}

#[cfg(test)]
mod update_command_tests {
    use super::*;
    use hilo_core::session::{Session, SessionMeta};
    use hilo_core::update::UpdateOutcome;
    use std::path::PathBuf;

    fn state() -> TuiState {
        TuiState::from_session(&Session::new(SessionMeta::new(
            PathBuf::from("/repo"),
            "local",
            "qwen",
        )))
    }

    fn press(state: &mut TuiState, code: KeyCode) -> Action {
        state.handle_key(KeyEvent::new(code, KeyModifiers::NONE))
    }

    #[test]
    fn update_command_requests_a_self_update_only_without_arguments() {
        let mut state = state();
        state.input = "/update".into();
        assert!(matches!(press(&mut state, KeyCode::Enter), Action::Update));
        assert!(state.input.is_empty());

        state.input = "/update extra".into();
        assert!(matches!(press(&mut state, KeyCode::Enter), Action::None));
        assert_eq!(state.status, "usage: /update");
    }

    #[test]
    fn update_palette_completion_lists_the_command() {
        let mut state = state();
        state.input = "/upd".into();
        assert!(
            state
                .suggestions()
                .iter()
                .any(|suggestion| suggestion.label == "/update")
        );
    }

    #[test]
    fn update_progress_and_success_update_status_and_transcript() {
        let mut state = state();
        state.update_busy = true;
        state.apply_event(UiEvent::UpdateProgress("Compiling hilo v0.2.0".into()));
        assert_eq!(state.status, "Compiling hilo v0.2.0");

        state.apply_event(UiEvent::UpdateFinished(Ok(UpdateOutcome {
            repo_root: PathBuf::from("/repo"),
            binary: PathBuf::from("/usr/local/bin/hilo"),
            previous_commit: Some("aaaaaaaaaaaaaaaa".into()),
            commit: Some("0123456789abcdef".into()),
            changed: true,
            release_tag: None,
        })));
        assert!(!state.update_busy);
        assert!(state.status.contains("0123456"));
        assert!(state.status.contains("/usr/local/bin/hilo"));
        assert!(
            state
                .entries
                .iter()
                .any(|entry| entry.speaker == Speaker::System
                    && entry.text.contains("updated Hilo to 0123456"))
        );
    }

    #[test]
    fn undo_command_requests_a_checkpoint_restore_only_without_arguments() {
        let mut state = state();
        state.input = "/undo".into();
        assert!(matches!(press(&mut state, KeyCode::Enter), Action::Undo));
        assert!(state.input.is_empty());

        state.input = "/undo extra".into();
        assert!(matches!(press(&mut state, KeyCode::Enter), Action::None));
        assert_eq!(state.status, "usage: /undo");
    }

    #[test]
    fn undo_palette_completion_lists_the_command() {
        let mut state = state();
        state.input = "/und".into();
        assert!(
            state
                .suggestions()
                .iter()
                .any(|suggestion| suggestion.label == "/undo")
        );
    }

    #[test]
    fn init_pin_and_unpin_commands_validate_arguments() {
        let mut state = state();
        state.input = "/init".into();
        assert!(matches!(
            press(&mut state, KeyCode::Enter),
            Action::InitInstructions
        ));
        state.input = "/init now".into();
        assert!(matches!(press(&mut state, KeyCode::Enter), Action::None));
        assert_eq!(state.status, "usage: /init");

        state.input = "/pin".into();
        assert!(matches!(press(&mut state, KeyCode::Enter), Action::None));
        assert_eq!(state.status, "usage: /pin <path>");
        state.input = "/pin src/lib.rs".into();
        assert!(matches!(
            press(&mut state, KeyCode::Enter),
            Action::PinFile(path) if path == "src/lib.rs"
        ));

        state.input = "/unpin".into();
        assert!(matches!(press(&mut state, KeyCode::Enter), Action::None));
        assert_eq!(state.status, "usage: /unpin <path>");
        state.input = "/unpin src/lib.rs".into();
        assert!(matches!(
            press(&mut state, KeyCode::Enter),
            Action::UnpinFile(path) if path == "src/lib.rs"
        ));
    }

    #[test]
    fn context_command_palette_suggestions_include_init_pin_and_unpin() {
        for command in ["/init", "/pin", "/unpin"] {
            let mut state = state();
            state.input = command[..2].into();
            assert!(
                state
                    .suggestions()
                    .iter()
                    .any(|suggestion| suggestion.label == command),
                "missing suggestion for {command}"
            );
        }
    }

    #[test]
    fn update_failure_is_shown_as_an_error_entry() {
        let mut state = state();
        state.update_busy = true;
        state.apply_event(UiEvent::UpdateFinished(Err(HiloError::Update(
            "source checkout has uncommitted changes".into(),
        ))));
        assert!(!state.update_busy);
        assert!(state.status.contains("update error"));
        assert!(
            state
                .entries
                .iter()
                .any(|entry| entry.speaker == Speaker::Error
                    && entry.text.contains("uncommitted changes"))
        );
    }
    fn sample_task(
        id: &str,
        status: hilo_core::subagent::SubagentTaskStatus,
        output: Option<&str>,
    ) -> SubagentTaskSummary {
        SubagentTaskSummary {
            id: id.into(),
            prompt: format!("prompt for {id}"),
            endpoint: Some("local".into()),
            model: Some("qwen".into()),
            status,
            elapsed: Duration::from_millis(1200),
            output: output.map(str::to_string),
            error: None,
        }
    }

    #[test]
    fn subagent_command_parses_background_endpoint_and_model() {
        let mut state = state();
        state.input = "/subagent --bg @local/qwen summarize the repo".into();
        match press(&mut state, KeyCode::Enter) {
            Action::RunSubagent {
                prompt,
                endpoint,
                model,
                background,
            } => {
                assert_eq!(prompt, "summarize the repo");
                assert_eq!(endpoint.as_deref(), Some("local"));
                assert_eq!(model.as_deref(), Some("qwen"));
                assert!(background);
            }
            _ => panic!("unexpected action"),
        }
        assert!(!state.running, "background runs do not block the composer");

        state.input = "/subagent @remote inspect".into();
        match press(&mut state, KeyCode::Enter) {
            Action::RunSubagent {
                endpoint,
                model,
                background,
                ..
            } => {
                assert_eq!(endpoint.as_deref(), Some("remote"));
                assert_eq!(model, None);
                assert!(!background);
            }
            _ => panic!("unexpected action"),
        }
        assert!(state.running);
    }

    #[test]
    fn tasks_command_opens_modal_and_keys_cancel_or_clear() {
        let mut state = state();
        state.input = "/tasks".into();
        assert!(matches!(
            press(&mut state, KeyCode::Enter),
            Action::OpenTasks
        ));
        assert!(state.tasks_open);

        state.sync_tasks(vec![
            sample_task(
                "task-1",
                hilo_core::subagent::SubagentTaskStatus::Running,
                None,
            ),
            sample_task(
                "task-2",
                hilo_core::subagent::SubagentTaskStatus::Completed,
                Some("finished"),
            ),
        ]);
        assert!(matches!(
            press(&mut state, KeyCode::Enter),
            Action::CancelSubagentTask(id) if id == "task-1"
        ));
        assert!(matches!(
            press(&mut state, KeyCode::Char('c')),
            Action::ClearFinishedTasks
        ));
        press(&mut state, KeyCode::Esc);
        assert!(!state.tasks_open);
    }

    #[test]
    fn sync_tasks_reports_only_newly_finished_tasks() {
        let mut state = state();
        let running = sample_task(
            "task-1",
            hilo_core::subagent::SubagentTaskStatus::Running,
            None,
        );
        let completed = sample_task(
            "task-1",
            hilo_core::subagent::SubagentTaskStatus::Completed,
            Some("done"),
        );
        assert!(state.sync_tasks(vec![running.clone()]).is_empty());
        let finished = state.sync_tasks(vec![completed.clone()]);
        assert_eq!(finished.len(), 1);
        assert_eq!(finished[0].id, "task-1");
        assert!(state.sync_tasks(vec![completed]).is_empty());
    }
}
