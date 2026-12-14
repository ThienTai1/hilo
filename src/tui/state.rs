use super::channel::{ApprovalInfo, UiEvent};
use crate::{
    agent::TurnOutcome,
    config::EditableSettings,
    error::HiloError,
    permission::ApprovalDecision,
    session::{EntryKind, Session},
};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use tokio::sync::oneshot;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Speaker {
    User,
    Assistant,
    Reasoning,
    Tool,
    System,
    Error,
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
}
impl TranscriptEntry {
    fn new(s: Speaker, t: impl Into<String>) -> Self {
        Self {
            speaker: s,
            text: t.into(),
            tool_running: false,
            tool_error: false,
            expanded: false,
            ui_detail: None,
            tool_call_id: None,
        }
    }
}
pub struct PendingApproval {
    pub info: ApprovalInfo,
    pub respond: oneshot::Sender<ApprovalDecision>,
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
    SwitchModel(String),
    SaveSettings(EditableSettings),
    LoadOllamaModels(String),
    SelectOllamaModel(String),
}

#[derive(Debug, Clone)]
pub struct Suggestion {
    pub label: String,
    pub completion: String,
    pub detail: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsField {
    Thinking,
    MaxTurnSecs,
    ToolTimeoutSecs,
    ApprovalTimeoutSecs,
    AutoApproveShell,
}

#[derive(Debug, Clone)]
pub struct SettingsState {
    pub open: bool,
    pub values: EditableSettings,
    pub selected: usize,
    pub editing: Option<String>,
    pub status: Option<String>,
}

impl SettingsState {
    fn new(values: EditableSettings) -> Self {
        Self {
            open: false,
            values,
            selected: 0,
            editing: None,
            status: None,
        }
    }
    pub fn rows(&self) -> [(&'static str, String); 5] {
        [
            (
                "thinking",
                if self.values.thinking { "on" } else { "off" }.into(),
            ),
            ("max turn seconds", self.values.max_turn_secs.to_string()),
            (
                "tool timeout seconds",
                self.values.tool_timeout_secs.to_string(),
            ),
            (
                "approval timeout seconds",
                self.values.approval_timeout_secs.to_string(),
            ),
            (
                "auto approve shell",
                if self.values.auto_approve_shell {
                    "on"
                } else {
                    "off"
                }
                .into(),
            ),
        ]
    }
    fn toggle(&mut self) {
        match self.selected {
            0 => self.values.thinking = !self.values.thinking,
            4 => self.values.auto_approve_shell = !self.values.auto_approve_shell,
            _ => self.editing = Some(self.rows()[self.selected].1.clone()),
        }
    }
    fn commit(&mut self) {
        if let Some(value) = self.editing.take() {
            if let Ok(value) = value.parse() {
                match self.selected {
                    1 => self.values.max_turn_secs = value,
                    2 => self.values.tool_timeout_secs = value,
                    3 => self.values.approval_timeout_secs = value,
                    _ => {}
                }
            } else {
                self.status = Some("enter a number".into());
            }
        }
    }
}

pub struct TuiState {
    pub entries: Vec<TranscriptEntry>,
    pub streaming: String,
    pub reasoning: String,
    pub input: String,
    pub cursor: usize,
    pub running: bool,
    pub pending: Option<PendingApproval>,
    pub scroll_from_bottom: usize,
    pub tick: usize,
    pub status: String,
    pub project: String,
    pub endpoint: String,
    pub model: String,
    pub session_id: String,
    pub settings: SettingsState,
    pub endpoints: Vec<crate::app::EndpointSummary>,
    pub palette_selected: usize,
    pub palette_dismissed: bool,
    pub show_reasoning: bool,
    pub model_picker_open: bool,
    pub model_picker_selected: usize,
    pub project_branch: Option<String>,
    pub context_files: Vec<String>,
    pub installed_models: Vec<String>,
    pub models_loading: bool,
    pub models_error: Option<String>,
    pub focused_entry: usize,
    pub transcript_focus: bool,
}
impl TuiState {
    pub fn from_session(s: &Session) -> Self {
        let mut x = Self {
            entries: vec![],
            streaming: String::new(),
            reasoning: String::new(),
            input: String::new(),
            cursor: 0,
            running: false,
            pending: None,
            scroll_from_bottom: 0,
            tick: 0,
            status: "ready".into(),
            project: s.meta.project_dir.display().to_string(),
            endpoint: s.meta.endpoint.clone(),
            model: s.meta.model.clone(),
            session_id: s.meta.id.chars().take(8).collect(),
            settings: SettingsState::new(EditableSettings {
                thinking: false,
                max_tool_iterations: 20,
                max_turn_secs: 300,
                tool_timeout_secs: 60,
                max_tool_output_bytes: 100_000,
                read_limit_lines: 400,
                approval_timeout_secs: 300,
                allow_repo_reads: true,
                allow_repo_writes: true,
                allow_outside_repo: false,
                auto_approve_shell: false,
                auto_approve_destructive: false,
            }),
            endpoints: Vec::new(),
            palette_selected: 0,
            palette_dismissed: false,
            show_reasoning: false,
            model_picker_open: false,
            model_picker_selected: 0,
            project_branch: None,
            context_files: Vec::new(),
            installed_models: Vec::new(),
            models_loading: false,
            models_error: None,
            focused_entry: 0,
            transcript_focus: false,
        };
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
                    t.tool_error = *is_error;
                    t.tool_call_id = Some(tool_call_id.clone());
                    x.entries.push(t)
                }
                EntryKind::Note { content } => x
                    .entries
                    .push(TranscriptEntry::new(Speaker::System, content)),
                _ => {}
            }
        }
        x
    }
    pub fn configure(
        &mut self,
        endpoints: Vec<crate::app::EndpointSummary>,
        settings: EditableSettings,
    ) {
        self.endpoints = endpoints;
        self.settings = SettingsState::new(settings);
    }
    pub fn configure_context(&mut self, branch: Option<String>, files: Vec<String>) {
        self.project_branch = branch;
        self.context_files = files;
    }
    pub fn ollama_models_loaded(&mut self, result: crate::Result<Vec<String>>) {
        self.models_loading = false;
        match result {
            Ok(models) => {
                self.installed_models = models;
                self.models_error = None;
            }
            Err(error) => self.models_error = Some(error.to_string()),
        }
        self.model_picker_selected = self
            .installed_models
            .iter()
            .position(|model| model == &self.model)
            .unwrap_or(0);
    }
    pub fn palette_visible(&self) -> bool {
        !self.palette_dismissed && !self.suggestions().is_empty()
    }
    pub fn suggestions(&self) -> Vec<Suggestion> {
        if self.settings.open || self.pending.is_some() {
            return Vec::new();
        }
        let text = self.input.trim_start();
        let Some(rest) = text.strip_prefix('/') else {
            return Vec::new();
        };
        if let Some(prefix) = rest.strip_prefix("model ") {
            return self
                .endpoints
                .iter()
                .filter(|e| e.name.starts_with(prefix.trim()))
                .map(|e| Suggestion {
                    label: e.name.clone(),
                    completion: format!("/model {} ", e.name),
                    detail: format!("{}/{}", e.provider, e.model),
                })
                .collect();
        }
        if rest.contains(char::is_whitespace) {
            return Vec::new();
        }
        [
            ("/help", "show commands"),
            ("/model", "switch endpoint"),
            ("/settings", "edit settings"),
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
        })
        .collect()
    }
    fn submit_or_command(&mut self) -> Action {
        let prompt = self.input.trim().to_string();
        if prompt.is_empty() {
            return Action::None;
        }
        self.input.clear();
        self.cursor = 0;
        if let Some(rest) = prompt.strip_prefix('/') {
            let mut p = rest.split_whitespace();
            match p.next().unwrap_or_default() {
                "help" | "h" | "?" => {
                    self.entries.push(TranscriptEntry::new(
                        Speaker::System,
                        "/help  /model [name]  /settings  /clear  /reasoning  /quit",
                    ));
                    return Action::None;
                }
                "settings" | "config" => {
                    self.settings.open = true;
                    return Action::None;
                }
                "clear" => {
                    self.entries.clear();
                    return Action::None;
                }
                "reasoning" | "think" => {
                    self.show_reasoning = !self.show_reasoning;
                    self.status = format!(
                        "reasoning {}",
                        if self.show_reasoning { "on" } else { "off" }
                    );
                    return Action::None;
                }
                "quit" => return Action::Quit,
                "model" | "m" => {
                    if let Some(name) = p.next() {
                        return Action::SwitchModel(name.into());
                    }
                    self.model_picker_selected = self
                        .endpoints
                        .iter()
                        .position(|endpoint| endpoint.name == self.endpoint)
                        .unwrap_or(0);
                    self.model_picker_open = true;
                    self.models_loading = true;
                    self.models_error = None;
                    return Action::LoadOllamaModels(self.endpoint.clone());
                }
                _ => {}
            }
        }
        self.push_user(prompt.clone());
        self.running = true;
        self.status = "working…".into();
        Action::Submit(prompt)
    }
    pub fn apply_event(&mut self, e: UiEvent) {
        match e {
            UiEvent::Reasoning(t) => self.push_reasoning(&t),
            UiEvent::Text(t) => self.push_stream(&t),
            UiEvent::ToolPending { id, name, args } => self.start_tool(&id, &name, &args),
            UiEvent::ToolStart { id, name, args } => self.start_tool(&id, &name, &args),
            UiEvent::ToolResult {
                id,
                name,
                is_error,
                preview,
                ui_detail,
                ..
            } => self.finish_tool(&id, &name, is_error, &preview, ui_detail),
            UiEvent::ToolCancelled { id, name } => {
                self.finish_tool(&id, &name, true, "cancelled", None)
            }
            UiEvent::Approval { info, respond } => {
                self.pending = Some(PendingApproval { info, respond })
            }
            UiEvent::OllamaModels(result) => self.ollama_models_loaded(result),
            UiEvent::ApprovalClosed { .. } | UiEvent::Finished { .. } => {}
        }
    }
    pub fn push_user(&mut self, t: impl Into<String>) {
        self.entries.push(TranscriptEntry::new(Speaker::User, t));
    }
    pub fn push_reasoning(&mut self, t: &str) {
        self.reasoning.push_str(t);
        self.scroll_from_bottom = 0;
    }
    pub fn push_stream(&mut self, t: &str) {
        self.flush_reasoning();
        self.streaming.push_str(t);
        self.scroll_from_bottom = 0;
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
        self.flush_stream();
        if let Some(entry) = self
            .entries
            .iter_mut()
            .rev()
            .find(|entry| entry.tool_call_id.as_deref() == Some(id))
        {
            entry.tool_running = true;
            return;
        }
        let mut e = TranscriptEntry::new(Speaker::Tool, format!("{n}  {a}"));
        e.tool_running = true;
        e.tool_call_id = Some(id.to_string());
        self.entries.push(e);
    }
    pub fn finish_tool(
        &mut self,
        id: &str,
        n: &str,
        err: bool,
        p: &str,
        ui_detail: Option<String>,
    ) {
        if let Some(e) = self
            .entries
            .iter_mut()
            .rev()
            .find(|e| e.tool_call_id.as_deref() == Some(id))
        {
            e.tool_running = false;
            e.tool_error = err;
            e.ui_detail = ui_detail;
            if !p.is_empty() {
                e.text.push('\n');
                e.text.push_str(p);
            }
        } else {
            let mut e = TranscriptEntry::new(Speaker::Tool, format!("{n}\n{p}"));
            e.tool_error = err;
            e.ui_detail = ui_detail;
            e.tool_call_id = Some(id.to_string());
            self.entries.push(e);
        }
    }
    pub fn finish(&mut self, r: crate::Result<TurnOutcome>) {
        self.flush_stream();
        self.running = false;
        self.pending = None;
        self.status = match r {
            Ok(o) => format!("done · {} tool call(s)", o.tool_calls),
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
        if let Some(p) = &self.pending {
            let id = p.info.request_id.clone();
            let d = match k.code {
                KeyCode::Char('y') | KeyCode::Char('Y') | KeyCode::Enter => ApprovalDecision::Allow,
                KeyCode::Char('a') | KeyCode::Char('A') => ApprovalDecision::AlwaysAllow,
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
                    self.model_picker_selected = (self.model_picker_selected + 1)
                        .min(self.installed_models.len().saturating_sub(1));
                    Action::None
                }
                KeyCode::Enter => {
                    self.model_picker_open = false;
                    self.installed_models
                        .get(self.model_picker_selected)
                        .map(|model| Action::SelectOllamaModel(model.clone()))
                        .unwrap_or(Action::None)
                }
                _ => Action::None,
            };
        }
        if self.transcript_focus {
            let rows: Vec<usize> = self
                .entries
                .iter()
                .enumerate()
                .filter_map(|(i, e)| {
                    matches!(e.speaker, Speaker::Reasoning | Speaker::Tool).then_some(i)
                })
                .collect();
            if !rows.is_empty() {
                let current = rows
                    .iter()
                    .position(|i| *i == self.focused_entry)
                    .unwrap_or(0);
                match k.code {
                    KeyCode::Up => self.focused_entry = rows[current.saturating_sub(1)],
                    KeyCode::Down => self.focused_entry = rows[(current + 1).min(rows.len() - 1)],
                    KeyCode::Enter | KeyCode::Char(' ') => {
                        self.entries[self.focused_entry].expanded =
                            !self.entries[self.focused_entry].expanded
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
            && matches!(k.code, KeyCode::Up | KeyCode::Down)
            && self
                .entries
                .iter()
                .any(|entry| matches!(entry.speaker, Speaker::Reasoning | Speaker::Tool))
        {
            self.transcript_focus = true;
            self.focused_entry = self
                .entries
                .iter()
                .position(|entry| matches!(entry.speaker, Speaker::Reasoning | Speaker::Tool))
                .unwrap_or(0);
            return Action::None;
        }
        if k.modifiers.contains(KeyModifiers::CONTROL) {
            return match k.code {
                KeyCode::Char('c') => {
                    if self.running {
                        Action::Interrupt
                    } else {
                        Action::Quit
                    }
                }
                KeyCode::Char('l') => Action::Refresh,
                KeyCode::Char('j') => {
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
                    if let Some(s) = suggestions.get(self.palette_selected) {
                        self.input = s.completion.clone();
                        self.cursor = self.input.chars().count();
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
                        self.input = suggestion.completion.trim_end().to_string();
                        self.cursor = self.input.chars().count();
                    }
                    self.palette_dismissed = true;
                    return self.submit_or_command();
                }
                _ => {}
            }
        }
        match k.code {
            KeyCode::Enter
                if k.modifiers
                    .intersects(KeyModifiers::SHIFT | KeyModifiers::ALT) =>
            {
                self.input.insert(self.byte_index(), '\n');
                self.cursor += 1;
                Action::None
            }
            KeyCode::Enter if !self.running => self.submit_or_command(),
            KeyCode::Char('s') if k.modifiers.contains(KeyModifiers::CONTROL) => {
                Action::SaveSettings(self.settings.values)
            }
            KeyCode::Char(c) => {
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
            KeyCode::Backspace => {
                if self.cursor > 0 {
                    let i = self
                        .input
                        .char_indices()
                        .nth(self.cursor - 1)
                        .map(|(i, _)| i)
                        .unwrap_or(0);
                    let n = self.input[i..].chars().next().unwrap().len_utf8();
                    self.input.replace_range(i..i + n, "");
                    self.cursor -= 1
                }
                Action::None
            }
            KeyCode::Left => {
                self.cursor = self.cursor.saturating_sub(1);
                Action::None
            }
            KeyCode::Right => {
                self.cursor = (self.cursor + 1).min(self.input.chars().count());
                Action::None
            }
            KeyCode::Home => {
                self.cursor = 0;
                Action::None
            }
            KeyCode::End => {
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
            KeyCode::Esc => {
                self.input.clear();
                self.cursor = 0;
                Action::None
            }
            _ => Action::None,
        }
    }
    fn byte_index(&self) -> usize {
        self.input
            .char_indices()
            .nth(self.cursor)
            .map(|(i, _)| i)
            .unwrap_or(self.input.len())
    }
    fn settings_key(&mut self, k: KeyEvent) -> Action {
        match k.code {
            KeyCode::Esc => {
                self.settings.open = false;
            }
            KeyCode::Up => self.settings.selected = self.settings.selected.saturating_sub(1),
            KeyCode::Down | KeyCode::Tab => {
                self.settings.selected = (self.settings.selected + 1).min(4)
            }
            KeyCode::Enter | KeyCode::Char(' ') => {
                if self.settings.editing.is_some() {
                    self.settings.commit()
                } else {
                    self.settings.toggle()
                }
            }
            KeyCode::Backspace => {
                if let Some(v) = &mut self.settings.editing {
                    v.pop();
                }
            }
            KeyCode::Char(c) => {
                if let Some(v) = &mut self.settings.editing {
                    v.push(c);
                }
            }
            _ => {}
        }
        Action::None
    }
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

#[cfg(test)]
mod model_picker_tests {
    use super::*;
    use crate::{app::EndpointSummary, session::SessionMeta};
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
                },
                EndpointSummary {
                    name: "cloud".into(),
                    provider: "openai".into(),
                    model: "gpt-4o-mini".into(),
                    thinking: false,
                    context_window: None,
                },
            ],
            state.settings.values,
        );
        state.installed_models = vec!["qwen2.5".into(), "llama3".into()];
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
            matches!(press(&mut state, KeyCode::Enter), Action::LoadOllamaModels(name) if name == "local")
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
            matches!(press(&mut state, KeyCode::Enter), Action::SelectOllamaModel(name) if name == "llama3")
        );
        assert!(!state.model_picker_open);
    }

    #[test]
    fn picker_navigation_uses_installed_model_count() {
        let mut state = state();
        state.installed_models = vec!["one".into(), "two".into(), "three".into(), "four".into()];
        state.model_picker_open = true;
        for _ in 0..5 {
            press(&mut state, KeyCode::Down);
        }
        assert_eq!(state.model_picker_selected, 3);
        press(&mut state, KeyCode::Up);
        assert_eq!(state.model_picker_selected, 2);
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
}
