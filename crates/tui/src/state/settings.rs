//! Editable settings modal fields, bindings, and state.

use super::*;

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
pub(super) enum BindingId {
    Search,
    CopyLatest,
    CopyCodeBlock,
    ToggleReasoning,
    Refresh,
    Interrupt,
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
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Field {
    BaseUrl,
    Thinking,
    ThinkingEffort,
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
    pub(super) const ALL: [Field; 49] = [
        Field::BaseUrl,
        Field::Thinking,
        Field::ThinkingEffort,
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
            Field::BaseUrl | Field::Thinking | Field::ThinkingEffort => "Active endpoint",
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

    pub(super) fn kind(self) -> SettingKind {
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
            Field::Theme | Field::ThemeBase | Field::ToolMode | Field::ThinkingEffort => {
                SettingKind::Choice
            }
            _ => SettingKind::Number,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Field::BaseUrl => "server URL / IP (endpoint)",
            Field::Thinking => "thinking mode (endpoint)",
            Field::ThinkingEffort => "thinking effort (endpoint)",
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
            Field::MaxToolIterations => "max tool iterations per turn (0 = unlimited)",
            Field::MaxTurnSecs => "max turn time (seconds, 0 = unlimited)",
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
            Field::ThinkingEffort => values
                .thinking_effort
                .clone()
                .unwrap_or_else(|| "default".to_string()),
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
            Field::ThinkingEffort => {
                let levels = ["default", "low", "high", "max"];
                let current = values
                    .thinking_effort
                    .clone()
                    .unwrap_or_else(|| "default".to_string());
                let index = levels
                    .iter()
                    .position(|level| *level == current)
                    .unwrap_or(0);
                let next = if backward {
                    index.checked_sub(1).unwrap_or(levels.len() - 1)
                } else {
                    (index + 1) % levels.len()
                };
                values.thinking_effort = match levels[next] {
                    "default" => None,
                    level => Some(level.to_string()),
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
    pub(super) fn new(values: EditableSettings) -> Self {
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

    pub(super) fn field(&self) -> Field {
        Field::ALL[self.selected.min(Field::ALL.len() - 1)]
    }

    pub(super) fn move_selection(&mut self, delta: isize) {
        let max = Field::ALL.len() - 1;
        let next = (self.selected as isize + delta).clamp(0, max as isize) as usize;
        self.selected = next;
        self.status = None;
    }

    pub(super) fn activate(&mut self) {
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

    pub(super) fn cycle_selected(&mut self, backward: bool) {
        let field = self.field();
        if field.kind() == SettingKind::Choice {
            field.cycle_choice(&mut self.values, backward);
            self.status = None;
        }
    }

    /// Commit the in-progress edit. Returns false and keeps editing active
    /// when a numeric field is not a whole number or text is empty.
    pub(super) fn commit(&mut self) -> bool {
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
