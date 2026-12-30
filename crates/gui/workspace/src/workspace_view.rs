//! GPUI desktop window: sidebar, transcript, composer, panels, and modals.

use std::collections::{HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use gpui::{
    App, ClickEvent, ClipboardItem, Context, CursorStyle, Div, EventEmitter, FocusHandle,
    Focusable, IntoElement, KeyDownEvent, Render, ScrollHandle, Task, Window, div, prelude::*, px,
    rgb, rgba,
};

use hilo_core::agent::{Cancellation, Steering};
use hilo_core::app::App as CoreApp;
use hilo_core::config::ToolMode;
use hilo_core::interaction::{QuestionAnswer, QuestionRequest, QuestionResponse};
use hilo_core::permission::ApprovalDecision;
use hilo_core::session::Session;
use hilo_core::subagent::SubagentTaskStatus;
use hilo_core::tools::Risk;
use hilo_desktop::PermissionKind;
use tokio::runtime::Handle;

use crate::channel::{ApprovalInfo, GuiChannelUi, GuiEvent};
use crate::commands::{self, GuiCommand, ResourceTab};
use crate::model::{Action, ChatState, Panel};
use crate::rename_dialog::ForkEntry;
use crate::transcript::{Entry, ToolStatus, Transcript};
use hilo_search::model::{FindMatch, SearchEntry};
use hilo_search::search_view::{FindPanelData, render_find_panel};
use hilo_search::suggestions::{self, CommandSuggestionSpec, Suggestion, SuggestionKind};
use hilo_settings::model::{
    self as desktop, SETTING_FIELDS, SettingKind, policy_setting_label, risk_label,
};
use hilo_settings::settings_view::{
    DesktopPanelData, ModelsPanelData, PermissionsPanelData, SettingsAction, SettingsHost,
    SettingsPanelData, render_desktop_panel, render_models_panel, render_permissions_panel,
    render_settings_panel,
};
use hilo_shared::composer::{Composer, SpecialKey};
use hilo_shared::markdown;
use hilo_shared::theme::*;
use hilo_shared::widgets::{
    apply_text_key, button, chip_button, empty_hint, ghost_button, icon_button, kbd, nav_button,
    primary_button, printable_char, project_basename, section_title, truncate,
};

/// Commands that mutate the active session or model configuration. Running
/// them mid-turn would race the agent task, so the view cancels the turn and
/// runs the command as soon as cancellation unwinds instead of rejecting it.
fn requires_idle(command: &GuiCommand) -> bool {
    matches!(
        command,
        GuiCommand::New
            | GuiCommand::Resume(..)
            | GuiCommand::Rename(..)
            | GuiCommand::Fork(..)
            | GuiCommand::ForkAt { .. }
            | GuiCommand::Import(..)
            | GuiCommand::Compact(..)
            | GuiCommand::Models(Some(..))
            | GuiCommand::ChangeDirectory(..)
            | GuiCommand::Undo
    )
}

/// Requests a workspace tab sends to the app shell. The shell owns tabs and
/// turns these into new tabs or routes them to the active workspace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorkspaceRequest {
    /// Open a new tab with a fresh session.
    NewTab,
    /// Open the given saved session in a new tab.
    OpenSessionInNewTab { session_id: String },
}

impl EventEmitter<WorkspaceRequest> for WorkspaceView {}

/// Root view: owns the chat state, composer, and the agent bridge.
pub struct WorkspaceView {
    core: Arc<CoreApp>,
    state: Arc<Mutex<ChatState>>,
    tokio: Handle,
    composer: Composer,
    focus_handle: FocusHandle,
    scroll_handle: ScrollHandle,
    panel_scroll: ScrollHandle,
    expanded_tools: HashSet<String>,
    /// Receives GuiEvents from agent and background tasks. Cloned into tasks.
    event_tx: tokio::sync::mpsc::UnboundedSender<GuiEvent>,
    cancellation: Option<Cancellation>,
    steering: Option<Steering>,
    pending_commands: VecDeque<GuiCommand>,
    question_id: Option<String>,
    question_selected: Vec<Vec<String>>,
    question_custom: Vec<String>,
    question_editing: Option<usize>,
    /// Highlighted item in the composer command/@file suggestion popup.
    suggestion_selected: usize,
    suggestion_dismissed: bool,
    /// While true (e.g. a shell confirm dialog is open), ignore keys.
    input_blocked: bool,
    _drain: Option<Task<()>>,
}

impl Focusable for WorkspaceView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl WorkspaceView {
    pub fn new(
        core: Arc<CoreApp>,
        session: Session,
        tokio: Handle,
        cx: &mut Context<Self>,
    ) -> Self {
        let state = Arc::new(Mutex::new(ChatState::new()));
        let (event_tx, mut event_rx) = tokio::sync::mpsc::unbounded_channel::<GuiEvent>();
        let focus_handle = cx.focus_handle();
        {
            let mut chat = state.lock().expect("chat state poisoned");
            if chat.session.is_none() {
                if chat.transcript.is_empty() {
                    chat.transcript = Transcript::from_session(&session);
                }
                chat.session = Some(session);
            }
            hydrate_chat(&core, &mut chat);
        }
        let state_for_drain = Arc::clone(&state);
        let mut view = Self {
            core,
            state,
            tokio,
            composer: Composer::default(),
            focus_handle: focus_handle.clone(),
            scroll_handle: ScrollHandle::new(),
            panel_scroll: ScrollHandle::new(),
            expanded_tools: HashSet::new(),
            event_tx: event_tx.clone(),
            cancellation: None,
            steering: None,
            pending_commands: VecDeque::new(),
            question_id: None,
            question_selected: Vec::new(),
            question_custom: Vec::new(),
            question_editing: None,
            suggestion_selected: 0,
            suggestion_dismissed: false,
            input_blocked: false,
            _drain: None,
        };
        view.refresh_context_window();
        // Drain agent and background events onto the foreground executor.
        view._drain = Some(cx.spawn(async move |view, cx| {
            while let Some(event) = event_rx.recv().await {
                let action = {
                    let mut chat = state_for_drain.lock().expect("chat state poisoned");
                    chat.apply(event)
                };
                let _ = view.update(cx, |view, cx| {
                    if action == Action::ScrollToEnd {
                        view.scroll_handle.scroll_to_bottom();
                    }
                    if matches!(action, Action::TurnFinished | Action::RestoreSteering) {
                        view.cancellation = None;
                        view.steering = None;
                    }
                    if action == Action::RestoreSteering {
                        let pending = view.chat().take_pending_steering();
                        view.restore_steering(pending, cx);
                    }
                    if matches!(action, Action::TurnFinished | Action::RestoreSteering) {
                        view.refresh_after_turn();
                        let command = view.pending_commands.pop_front();
                        if let Some(command) = command {
                            view.execute_command(command, cx);
                        } else {
                            let prompt = view.chat().pop_followup();
                            if let Some(prompt) = prompt {
                                view.start_prompt(prompt, cx);
                            }
                        }
                    }
                    if action == Action::FocusComposer && view.chat().question.is_none() {
                        view.clear_question_state();
                    }
                    cx.notify();
                });
            }
        }));
        view
    }

    fn chat(&self) -> std::sync::MutexGuard<'_, ChatState> {
        self.state.lock().expect("chat state poisoned")
    }

    /// Tab title derived from the active session.
    pub fn tab_title(&self) -> String {
        let chat = self.chat();
        if let Some(title) = chat
            .session_title
            .clone()
            .filter(|title| !title.trim().is_empty())
        {
            return title;
        }
        chat.session
            .as_ref()
            .map(|session| session.meta.display_name())
            .unwrap_or_else(|| "New session".to_string())
    }

    pub fn is_running(&self) -> bool {
        self.chat().running
    }

    /// True while a modal decision blocks this tab.
    pub fn needs_attention(&self) -> bool {
        let chat = self.chat();
        chat.approval.is_some() || chat.question.is_some()
    }

    pub fn focus_handle_clone(&self) -> FocusHandle {
        self.focus_handle.clone()
    }

    /// Block or unblock keyboard handling while the shell shows a confirm.
    pub fn set_input_blocked(&mut self, blocked: bool, cx: &mut Context<Self>) {
        self.input_blocked = blocked;
        cx.notify();
    }

    /// Cancel any running turn (used when the tab is closing).
    pub fn cancel_for_close(&mut self, cx: &mut Context<Self>) {
        if self.is_running()
            && let Some(cancellation) = &self.cancellation
        {
            cancellation.cancel();
        }
        cx.notify();
    }

    fn set_status(&mut self, message: impl Into<String>, cx: &mut Context<Self>) {
        self.chat().status = Some(message.into());
        cx.notify();
    }

    /// Open a file at an optional 1-based line in the user's external editor
    /// and report the result in the status bar.
    fn open_in_editor_path(&mut self, path: &str, line: Option<u32>, cx: &mut Context<Self>) {
        let candidate = std::path::Path::new(path);
        let resolved = if candidate.is_absolute() {
            candidate.to_path_buf()
        } else {
            self.core.project_dir.join(candidate)
        };
        match hilo_shared::external_editor::open_in_editor_at(&resolved, line) {
            Ok(()) => self.set_status(format!("opened {path} in external editor"), cx),
            Err(error) => self.set_status(format!("open in editor failed for {path}: {error}"), cx),
        }
    }

    // --- submission and commands ------------------------------------------

    fn submit(&mut self, cx: &mut Context<Self>) {
        let prompt = self.composer.text().trim().to_string();
        if prompt.is_empty() {
            return;
        }
        let running = self.chat().running;
        if let Some(command) = commands::parse(&prompt) {
            self.composer.clear();
            self.chat().history_index = None;
            self.execute_command(command, cx);
            return;
        }
        if running {
            self.queue_steering(prompt, cx);
            return;
        }
        self.composer.clear();
        self.start_prompt(prompt, cx);
    }

    fn execute_command(&mut self, command: GuiCommand, cx: &mut Context<Self>) {
        if self.chat().running && requires_idle(&command) {
            if let Some(cancellation) = &self.cancellation {
                cancellation.cancel();
            }
            self.pending_commands.push_back(command);
            self.set_status("cancelling current turn to run command…", cx);
            return;
        }
        match command {
            GuiCommand::Help => {
                self.chat().open_panel(Panel::Help);
                cx.notify();
            }
            GuiCommand::New => self.new_session(cx),
            GuiCommand::Clear => {
                self.chat().transcript = Transcript::default();
                self.chat().status = Some("cleared visible transcript".into());
                cx.notify();
            }
            GuiCommand::Sidebar => {
                let mut chat = self.chat();
                chat.sidebar_open = !chat.sidebar_open;
                drop(chat);
                cx.notify();
            }
            GuiCommand::Quit => cx.quit(),
            GuiCommand::Sessions(query) => self.open_sessions(query, cx),
            GuiCommand::Resume(id) => self.open_session(&id, cx),
            GuiCommand::Rename(title) => match title {
                Some(title) => self.rename_session(Some(title), cx),
                None => self.open_rename_dialog(None, None, cx),
            },
            GuiCommand::Export(path) => self.export_session(path, cx),
            GuiCommand::Fork(title) => match title {
                Some(title) => self.fork_session(Some(title), cx),
                None => self.open_fork_picker(cx),
            },
            GuiCommand::ForkAt { entry, title } => self.fork_session_at(entry, title, cx),
            GuiCommand::Import(path) => self.import_session(path, cx),
            GuiCommand::Compact(instructions) => self.compact_session(instructions, cx),
            GuiCommand::Models(argument) => self.open_models(argument, cx),
            GuiCommand::Status => {
                self.refresh_permissions();
                self.chat().open_panel(Panel::Status);
                cx.notify();
            }
            GuiCommand::Git => self.open_git(cx),
            GuiCommand::Permissions => {
                self.refresh_permissions();
                let mut chat = self.chat();
                chat.permission_status = None;
                chat.open_panel(Panel::Permissions);
                drop(chat);
                cx.notify();
            }
            GuiCommand::Desktop => self.open_desktop(cx),
            GuiCommand::Undo => self.undo_last_turn(cx),
            GuiCommand::Reload => {
                let resources = self.core.reload_resources();
                self.apply_resources(resources);
                let (sources, skills) = {
                    let chat = self.chat();
                    (chat.resource_sources, chat.skill_names.len())
                };
                self.set_status(
                    format!("reloaded {sources} instruction file(s) and {skills} skill(s)"),
                    cx,
                );
            }
            GuiCommand::Init => {
                match self.core.init_project_instructions() {
                    Ok(path) => {
                        let resources = self.core.resources();
                        self.apply_resources(resources);
                        let sources = self.chat().resource_sources;
                        let message = format!(
                            "created {} ({} instruction file(s) loaded)",
                            path.display(),
                            sources
                        );
                        let mut chat = self.chat();
                        chat.transcript.push_notice(message.clone());
                        chat.status = Some(message);
                    }
                    Err(error) => {
                        self.chat().status = Some(error.to_string());
                    }
                }
                cx.notify();
            }
            GuiCommand::Pin(path) => match self.core.pin_project_file(&path) {
                Ok(message) => {
                    let resources = self.core.resources();
                    self.apply_resources(resources);
                    self.set_status(message, cx);
                }
                Err(error) => self.set_status(error.to_string(), cx),
            },
            GuiCommand::Unpin(path) => match self.core.unpin_project_file(&path) {
                Ok(message) => {
                    let resources = self.core.resources();
                    self.apply_resources(resources);
                    self.set_status(message, cx);
                }
                Err(error) => self.set_status(error.to_string(), cx),
            },
            GuiCommand::ChangeDirectory(path) => self.change_directory(path, cx),
            GuiCommand::Copy(kind) => self.copy_to_clipboard(kind.as_deref(), cx),
            GuiCommand::Update => self.start_update(cx),
            GuiCommand::Tasks => self.open_tasks(cx),
            GuiCommand::Resources(tab) => self.open_resources(tab, cx),
            GuiCommand::Settings => self.open_settings(cx),
            GuiCommand::Find(query) => {
                let mut chat = self.chat();
                chat.find_input.set_text(query.unwrap_or_default());
                chat.open_panel(Panel::Find);
                drop(chat);
                cx.notify();
            }
            GuiCommand::Unknown(input) => {
                self.set_status(format!("unknown command: {input}"), cx);
            }
        }
    }

    fn apply_resources(&mut self, resources: hilo_core::resources::ProjectResources) {
        let skills = resources
            .skills
            .iter()
            .map(|skill| (skill.name.clone(), skill.description.clone()))
            .collect::<Vec<_>>();
        let mut chat = self.chat();
        chat.resource_sources = resources.sources.len();
        chat.skill_names = skills.iter().map(|(name, _)| name.clone()).collect();
        chat.skills = skills;
    }

    fn open_rename_dialog(
        &mut self,
        target: Option<String>,
        initial: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if self.chat().running {
            self.set_status("wait for the current turn to finish", cx);
            return;
        }
        let initial = initial
            .or_else(|| {
                self.chat()
                    .session
                    .as_ref()
                    .and_then(|session| session.meta.title.clone())
            })
            .unwrap_or_default();
        let mut chat = self.chat();
        chat.rename_target = target;
        chat.rename_input.set_text(initial);
        chat.open_panel(Panel::Rename);
        drop(chat);
        cx.notify();
    }

    fn submit_rename_dialog(&mut self, cx: &mut Context<Self>) {
        let (target, title) = {
            let chat = self.chat();
            (
                chat.rename_target.clone(),
                chat.rename_input.text().trim().to_string(),
            )
        };
        if let Some(id) = target {
            if self.chat().running {
                self.set_status("wait for the current turn to finish", cx);
                return;
            }
            match self.core.rename_session_by_id(&id, Some(&title)) {
                Ok(meta) => {
                    let active = self
                        .chat()
                        .session
                        .as_ref()
                        .is_some_and(|session| session.meta.id == meta.id);
                    if active {
                        let mut chat = self.chat();
                        if let Some(session) = chat.session.as_mut() {
                            session.meta.title = meta.title.clone();
                        }
                        chat.sync_session_meta();
                    }
                    {
                        let mut chat = self.chat();
                        chat.rename_target = None;
                        chat.open_panel(Panel::Sessions);
                        chat.status = Some(format!("renamed session to {}", meta.display_name()));
                    }
                    self.refresh_sessions();
                    cx.notify();
                }
                Err(error) => self.set_status(format!("rename failed: {error}"), cx),
            }
        } else {
            self.chat().rename_target = None;
            self.chat().close_panel();
            self.rename_session(Some(title), cx);
        }
    }

    fn request_delete_session(&mut self, id: &str, cx: &mut Context<Self>) {
        let active = self
            .chat()
            .session
            .as_ref()
            .is_some_and(|session| session.meta.id == id);
        if active {
            self.set_status(
                "cannot delete the active session; switch sessions first",
                cx,
            );
            return;
        }
        self.chat().session_delete_confirm = Some(id.to_string());
        cx.notify();
    }

    fn confirm_delete_session(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.chat().session_delete_confirm.take() else {
            return;
        };
        self.delete_session(&id, cx);
        self.chat().panel = Panel::Sessions;
        cx.notify();
    }

    fn open_fork_picker(&mut self, cx: &mut Context<Self>) {
        if self.chat().running {
            self.set_status("wait for the current turn to finish", cx);
            return;
        }
        let Some(session) = self.chat().session.clone() else {
            return;
        };
        let entries = ForkEntry::from_session(&session);
        if entries.is_empty() {
            self.set_status("no session messages to fork from", cx);
            return;
        }
        let mut chat = self.chat();
        chat.fork_selected = entries.len().saturating_sub(1);
        chat.fork_entries = entries;
        chat.open_panel(Panel::Fork);
        drop(chat);
        cx.notify();
    }

    fn fork_session_at(
        &mut self,
        entry_index: usize,
        title: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if self.chat().running {
            self.set_status("wait for the current turn to finish", cx);
            return;
        }
        let Some(session) = self.chat().session.clone() else {
            return;
        };
        match self
            .core
            .fork_session_at(&session, entry_index, title.as_deref())
        {
            Ok(forked) => {
                let id = forked.meta.id.chars().take(8).collect::<String>();
                self.switch_session(
                    forked,
                    cx,
                    format!("forked session {id} at message {}", entry_index + 1),
                );
            }
            Err(error) => self.set_status(format!("fork failed: {error}"), cx),
        }
    }

    fn import_session(&mut self, path: String, cx: &mut Context<Self>) {
        if self.chat().running {
            self.set_status("wait for the current turn to finish", cx);
            return;
        }
        match self.core.import_session(std::path::Path::new(&path)) {
            Ok(session) => {
                let id = session.meta.id.chars().take(8).collect::<String>();
                self.switch_session(session, cx, format!("imported session {id}"));
            }
            Err(error) => self.set_status(format!("import failed: {error}"), cx),
        }
    }

    fn open_tasks(&mut self, cx: &mut Context<Self>) {
        let tasks = self.core.subagent_tasks();
        let mut chat = self.chat();
        chat.tasks_selected = chat.tasks_selected.min(tasks.len().saturating_sub(1));
        chat.tasks = tasks;
        chat.open_panel(Panel::Tasks);
        drop(chat);
        cx.notify();
    }

    fn refresh_tasks(&mut self, cx: &mut Context<Self>) {
        let tasks = self.core.subagent_tasks();
        let mut chat = self.chat();
        chat.tasks = tasks;
        chat.tasks_selected = chat.tasks_selected.min(chat.tasks.len().saturating_sub(1));
        drop(chat);
        cx.notify();
    }

    fn cancel_selected_task(&mut self, cx: &mut Context<Self>) {
        let id = {
            let chat = self.chat();
            chat.tasks
                .get(chat.tasks_selected)
                .map(|task| (task.id.clone(), task.status))
        };
        let Some((id, status)) = id else {
            return;
        };
        if status.is_running() {
            self.core.cancel_subagent_task(&id);
            self.set_status(format!("cancelled task {id}"), cx);
            self.refresh_tasks(cx);
        } else {
            self.set_status(format!("task {id} is {}", status.label()), cx);
        }
    }

    fn clear_finished_tasks(&mut self, cx: &mut Context<Self>) {
        let cleared = self.core.clear_finished_subagent_tasks();
        if cleared == 0 {
            self.set_status("no finished tasks to clear", cx);
        } else {
            self.set_status(format!("cleared {cleared} finished task(s)"), cx);
        }
        self.refresh_tasks(cx);
    }

    fn open_resources(&mut self, tab: ResourceTab, cx: &mut Context<Self>) {
        {
            let mut chat = self.chat();
            chat.resource_tab = tab;
            chat.resource_filter.clear();
            chat.resource_filtering = false;
            chat.mcp_selected = 0;
            chat.open_panel(Panel::Resources);
        }
        if tab == ResourceTab::Mcp {
            self.load_mcp_catalog(cx);
        } else {
            cx.notify();
        }
    }

    fn load_mcp_catalog(&mut self, cx: &mut Context<Self>) {
        {
            let mut chat = self.chat();
            chat.mcp_loading = true;
            chat.mcp_error = None;
        }
        let core = Arc::clone(&self.core);
        let tx = self.event_tx.clone();
        self.tokio.spawn(async move {
            let result = core.mcp_catalog().await.map_err(|error| error.to_string());
            let _ = tx.send(GuiEvent::McpLoaded(result));
        });
        cx.notify();
    }

    fn toggle_mcp_tool(&mut self, name: String, enabled: bool, cx: &mut Context<Self>) {
        {
            let mut chat = self.chat();
            chat.mcp_loading = true;
            chat.mcp_error = None;
        }
        let core = Arc::clone(&self.core);
        let tx = self.event_tx.clone();
        self.tokio.spawn(async move {
            let result = async {
                core.set_mcp_tool_enabled(&name, enabled)
                    .await
                    .map_err(|error| error.to_string())?;
                core.mcp_catalog().await.map_err(|error| error.to_string())
            }
            .await;
            let _ = tx.send(GuiEvent::McpLoaded(result));
        });
        cx.notify();
    }

    fn open_settings(&mut self, cx: &mut Context<Self>) {
        let endpoint = self.chat().endpoint.clone();
        let draft = self.core.settings(&endpoint);
        let mut chat = self.chat();
        chat.settings_draft = Some(draft);
        chat.settings_selected = 0;
        chat.settings_editing = None;
        chat.settings_status = None;
        chat.open_panel(Panel::Settings);
        drop(chat);
        cx.notify();
    }

    fn commit_setting_edit(&mut self, cx: &mut Context<Self>) -> bool {
        let edit = {
            let mut chat = self.chat();
            chat.settings_editing
                .take()
                .map(|input| input.text().to_string())
        };
        let Some(raw) = edit else {
            return true;
        };
        let field = SETTING_FIELDS[self
            .chat()
            .settings_selected
            .min(SETTING_FIELDS.len().saturating_sub(1))];
        let result = {
            let mut chat = self.chat();
            match chat.settings_draft.as_mut() {
                Some(draft) => field.set_value(draft, &raw),
                None => return false,
            }
        };
        match result {
            Ok(()) => {
                self.chat().settings_status = Some("unsaved changes · press s to save".into());
                cx.notify();
                true
            }
            Err(error) => {
                // Keep the editor open so the user can fix the value.
                self.chat().settings_editing = Some(Composer::default());
                self.chat().settings_editing.as_mut().unwrap().set_text(raw);
                self.chat().settings_status = Some(error);
                cx.notify();
                false
            }
        }
    }

    fn save_settings_draft(&mut self, cx: &mut Context<Self>) {
        if !self.commit_setting_edit(cx) {
            return;
        }
        let endpoint = self.chat().endpoint.clone();
        let draft = self.chat().settings_draft.clone();
        let Some(draft) = draft else {
            return;
        };
        match self.core.save_settings(&endpoint, &draft) {
            Ok(_) => {
                {
                    let mut chat = self.chat();
                    chat.show_reasoning = draft.show_reasoning;
                    chat.permission_settings = Some(draft.clone());
                    chat.settings_draft = Some(draft);
                    chat.settings_status = Some("settings saved".into());
                    chat.status = Some("settings saved".into());
                }
                self.refresh_permissions();
                cx.notify();
            }
            Err(error) => {
                self.chat().settings_status = Some(format!("save failed: {error}"));
                cx.notify();
            }
        }
    }

    fn apply_setting_value(&mut self, backward: bool, cx: &mut Context<Self>) {
        let field = SETTING_FIELDS[self
            .chat()
            .settings_selected
            .min(SETTING_FIELDS.len().saturating_sub(1))];
        let mut chat = self.chat();
        let Some(draft) = chat.settings_draft.as_mut() else {
            return;
        };
        match field.kind() {
            SettingKind::Bool => {
                field.toggle_or_cycle(draft);
                chat.settings_status = Some("unsaved changes · press s to save".into());
            }
            SettingKind::Choice => {
                if backward {
                    let next = if draft.tool_mode == ToolMode::Direct {
                        ToolMode::Code
                    } else {
                        ToolMode::Direct
                    };
                    draft.tool_mode = next;
                } else {
                    field.toggle_or_cycle(draft);
                }
                chat.settings_status = Some("unsaved changes · press s to save".into());
            }
            SettingKind::Text | SettingKind::Number => {
                let current = field.value(draft);
                let mut input = Composer::default();
                input.set_text(current);
                chat.settings_editing = Some(input);
                chat.settings_status = Some("editing · Enter applies · Esc cancels".into());
            }
        }
        drop(chat);
        cx.notify();
    }

    fn copy_to_clipboard(&mut self, kind: Option<&str>, cx: &mut Context<Self>) {
        let text = {
            let chat = self.chat();
            match kind {
                Some("code") => {
                    let latest =
                        chat.transcript
                            .entries()
                            .iter()
                            .rev()
                            .find_map(|entry| match entry {
                                Entry::Assistant { text, .. } => markdown::parse(text)
                                    .into_iter()
                                    .rev()
                                    .find_map(|block| match block {
                                        markdown::Block::Code { lines, .. } => {
                                            Some(lines.join("\n"))
                                        }
                                        _ => None,
                                    }),
                                _ => None,
                            });
                    match latest {
                        Some(code) => Ok(code),
                        None => Err("no code block in the latest replies".to_string()),
                    }
                }
                _ => chat
                    .transcript
                    .entries()
                    .iter()
                    .rev()
                    .find_map(|entry| match entry {
                        Entry::Assistant { text, .. } if !text.trim().is_empty() => {
                            Some(text.clone())
                        }
                        _ => None,
                    })
                    .ok_or_else(|| "no assistant reply to copy".to_string()),
            }
        };
        match text {
            Ok(text) => {
                let count = text.chars().count();
                cx.write_to_clipboard(ClipboardItem::new_string(text));
                self.set_status(
                    format!(
                        "copied {count} char{} to clipboard",
                        if count == 1 { "" } else { "s" }
                    ),
                    cx,
                );
            }
            Err(message) => self.set_status(message, cx),
        }
    }

    fn start_update(&mut self, cx: &mut Context<Self>) {
        if self.chat().update_busy {
            self.set_status("an update is already running", cx);
            return;
        }
        {
            let mut chat = self.chat();
            chat.update_busy = true;
            chat.status = Some("updating Hilo from source…".into());
        }
        let tx = self.event_tx.clone();
        let progress = tx.clone();
        self.tokio.spawn(async move {
            let result = hilo_core::update::self_update(move |line| {
                let _ = progress.send(GuiEvent::UpdateProgress(line));
            })
            .await
            .map(|outcome| {
                let commit = outcome.short_commit().unwrap_or_else(|| "current".into());
                if outcome.changed {
                    format!("updated Hilo to {commit}")
                } else {
                    format!("Hilo is already up to date ({commit})")
                }
            })
            .map_err(|error| error.to_string());
            let _ = tx.send(GuiEvent::UpdateFinished(result));
        });
        cx.notify();
    }

    fn change_directory(&mut self, raw: Option<String>, cx: &mut Context<Self>) {
        if self.chat().running {
            self.set_status("wait for the current turn to finish", cx);
            return;
        }
        let Some(raw) = raw else {
            let dir = self.core.project_dir.display().to_string();
            self.set_status(format!("project directory: {dir}"), cx);
            return;
        };
        let raw = raw.trim().trim_matches(['"', '\'']);
        if raw.is_empty() {
            self.set_status("usage: /cd [path]", cx);
            return;
        }
        let expanded = if raw == "~" || raw.starts_with("~/") {
            std::env::var_os("HOME")
                .map(std::path::PathBuf::from)
                .map(|home| {
                    if raw == "~" {
                        home
                    } else {
                        home.join(&raw[2..])
                    }
                })
                .unwrap_or_else(|| std::path::PathBuf::from(raw))
        } else {
            std::path::PathBuf::from(raw)
        };
        let candidate = if expanded.is_absolute() {
            expanded
        } else {
            self.core.project_dir.join(expanded)
        };
        let project_dir = match candidate.canonicalize() {
            Ok(path) if path.is_dir() => path,
            Ok(path) => {
                self.set_status(format!("not a directory: {}", path.display()), cx);
                return;
            }
            Err(error) => {
                self.set_status(
                    format!("cannot open directory '{}': {error}", candidate.display()),
                    cx,
                );
                return;
            }
        };
        let endpoint = self.chat().endpoint.clone();
        let model = self.chat().model.clone();
        let tool_mode = self.core.settings(&endpoint).tool_mode;
        let next_app = match CoreApp::bootstrap(
            Some(project_dir.clone()),
            Some(self.core.config_path().to_path_buf()),
            Some(endpoint.clone()),
        ) {
            Ok(app) => app,
            Err(error) => {
                self.set_status(format!("cannot switch project: {error}"), cx);
                return;
            }
        };
        next_app.set_tool_mode(tool_mode);
        let next_session = match next_app.latest_session() {
            Ok(Some(session)) if next_app.endpoint(&session.meta.endpoint).is_some() => Ok(session),
            Ok(_) => next_app.new_session().and_then(|mut session| {
                next_app.select_model(&mut session, &model)?;
                Ok(session)
            }),
            Err(error) => Err(error),
        };
        match next_session {
            Ok(session) => {
                self.core = Arc::new(next_app);
                let path = project_dir.display().to_string();
                self.switch_session(session, cx, format!("project: {path}"));
            }
            Err(error) => self.set_status(format!("cannot switch project: {error}"), cx),
        }
    }

    fn queue_steering(&mut self, prompt: String, cx: &mut Context<Self>) {
        if let Some(steering) = &self.steering {
            steering.push(prompt.clone());
            self.composer.clear();
            self.chat().queue_steering(prompt);
            cx.notify();
        } else {
            self.composer.clear();
            self.chat().queue_followup(prompt);
            cx.notify();
        }
    }

    fn restore_steering(&mut self, pending: Vec<String>, cx: &mut Context<Self>) {
        if pending.is_empty() {
            return;
        }
        let restored = pending.join("\n");
        let next = if self.composer.text().trim().is_empty() {
            restored
        } else {
            format!("{}\n{restored}", self.composer.text())
        };
        self.composer.set_text(next);
        let mut chat = self.chat();
        chat.status = Some(if pending.len() == 1 {
            "steering message returned to editor".into()
        } else {
            format!("{} steering messages returned to editor", pending.len())
        });
        drop(chat);
        cx.notify();
    }

    fn start_prompt(&mut self, prompt: String, cx: &mut Context<Self>) {
        let session = {
            let mut chat = self.chat();
            chat.transcript.push(Entry::User {
                text: prompt.clone(),
            });
            chat.running = true;
            chat.status = None;
            chat.record_prompt(&prompt);
            let mut session = chat.session.clone().expect("chat session initialized");
            if session.meta.prompt_history.last().map(String::as_str) != Some(prompt.as_str()) {
                session.meta.prompt_history.push(prompt.clone());
            }
            let _ = self.core.store.save_meta(&mut session.meta);
            chat.session = Some(session.clone());
            session
        };

        let core = Arc::clone(&self.core);
        let tx = self.event_tx.clone();
        let timeout = self.core.approval_timeout();
        let cancellation = Cancellation::new();
        let steering = Steering::new();
        self.cancellation = Some(cancellation.clone());
        self.steering = Some(steering.clone());

        let finished_tx = tx.clone();
        self.tokio.spawn(async move {
            let mut session = session;
            let mut ui = GuiChannelUi::new(tx, timeout);
            let result = core
                .run_turn_with_steering(&mut session, &prompt, &mut ui, &cancellation, &steering)
                .await;
            let _ = finished_tx.send(GuiEvent::Finished {
                session: Box::new(session),
                result,
            });
        });
        cx.notify();
    }

    fn cancel_turn(&mut self, cx: &mut Context<Self>) {
        if let Some(cancellation) = &self.cancellation {
            cancellation.cancel();
            self.chat().transcript.push_notice("cancelling…");
            cx.notify();
        }
    }

    // --- session/model/git/desktop actions --------------------------------

    fn hydrate(&self) {
        let mut chat = self.chat();
        hydrate_chat(&self.core, &mut chat);
    }

    fn switch_session(&mut self, session: Session, cx: &mut Context<Self>, status: String) {
        {
            let mut chat = self.chat();
            chat.transcript = Transcript::from_session(&session);
            chat.session = Some(session);
            chat.running = false;
            chat.compacting = false;
            chat.usage = None;
            chat.pending_steering.clear();
            chat.queued_followups.clear();
            chat.approval = None;
            chat.approval_responder = None;
            chat.question = None;
            chat.question_responder = None;
            chat.panel = Panel::None;
            chat.models.clear();
            chat.models_endpoint = None;
            chat.models_loading = false;
            chat.models_error = None;
            chat.status = Some(status);
        }
        self.hydrate();
        self.refresh_sessions();
        self.refresh_context_window();
        cx.notify();
    }

    /// `/new`, the sidebar button, and the Sessions panel open a new tab; the
    /// app shell creates the tab's session and workspace.
    fn new_session(&mut self, cx: &mut Context<Self>) {
        cx.emit(WorkspaceRequest::NewTab);
    }

    fn request_open_session_in_new_tab(&mut self, id: &str, cx: &mut Context<Self>) {
        cx.emit(WorkspaceRequest::OpenSessionInNewTab {
            session_id: id.to_string(),
        });
    }

    fn open_sessions(&mut self, query: Option<String>, cx: &mut Context<Self>) {
        let (sessions, message) = match query {
            Some(query) => match self.core.search_sessions(&query) {
                Ok(hits) if hits.is_empty() => (
                    Vec::new(),
                    format!("no saved sessions match \"{}\"", query.trim()),
                ),
                Ok(hits) => {
                    let count = hits.len();
                    (
                        hits.into_iter().map(|hit| hit.meta).collect(),
                        format!("{count} saved session match(es) · open one to resume"),
                    )
                }
                Err(error) => (Vec::new(), format!("could not search sessions: {error}")),
            },
            None => match self.core.sessions() {
                Ok(sessions) => {
                    let count = sessions.len();
                    (sessions, format!("{count} saved session(s)"))
                }
                Err(error) => (Vec::new(), format!("could not list sessions: {error}")),
            },
        };
        let mut chat = self.chat();
        chat.sessions = sessions;
        chat.status = Some(message);
        chat.session_filter.clear();
        chat.session_filtering = false;
        chat.session_selected = 0;
        chat.session_delete_confirm = None;
        chat.open_panel(Panel::Sessions);
        drop(chat);
        cx.notify();
    }

    fn refresh_sessions(&mut self) {
        let sessions = self.core.sessions().unwrap_or_default();
        self.chat().sessions = sessions;
    }

    fn open_session(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.chat().running {
            self.set_status("wait for the current turn to finish", cx);
            return;
        }
        match self.core.resume_session(id) {
            Ok(session) => {
                let name = session.meta.display_name();
                self.switch_session(session, cx, format!("resumed session {name}"));
            }
            Err(error) => {
                // `/resume <text>` falls back to full-text session search when
                // the argument is not a session id, preserving the old
                // `/sessions <query>` behaviour.
                match self.core.search_sessions(id) {
                    Ok(hits) if !hits.is_empty() => self.open_sessions(Some(id.to_string()), cx),
                    _ => self.set_status(format!("resume failed: {error}"), cx),
                }
            }
        }
    }

    fn delete_session(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.chat().running {
            self.set_status("wait for the current turn to finish", cx);
            return;
        }
        let active = self
            .chat()
            .session
            .as_ref()
            .is_some_and(|session| session.meta.id == id);
        if active {
            self.set_status("cannot delete the active session", cx);
            return;
        }
        match self.core.delete_session(id) {
            Ok(meta) => {
                self.refresh_sessions();
                self.chat().clamp_selections();
                self.set_status(format!("deleted session {}", meta.display_name()), cx);
            }
            Err(error) => self.set_status(format!("delete failed: {error}"), cx),
        }
    }

    fn rename_session(&mut self, title: Option<String>, cx: &mut Context<Self>) {
        if self.chat().running {
            self.set_status("wait for the current turn to finish", cx);
            return;
        }
        let Some(title) = title else {
            self.set_status("usage: /rename <title>", cx);
            return;
        };
        let Some(mut session) = self.chat().session.clone() else {
            return;
        };
        match self.core.rename_session(&mut session, Some(&title)) {
            Ok(()) => {
                let name = session.meta.display_name();
                {
                    let mut chat = self.chat();
                    chat.session = Some(session);
                    chat.sync_session_meta();
                    chat.status = Some(format!("renamed session to {name}"));
                }
                self.refresh_sessions();
                cx.notify();
            }
            Err(error) => self.set_status(format!("rename failed: {error}"), cx),
        }
    }

    fn export_session(&mut self, path: Option<String>, cx: &mut Context<Self>) {
        let Some(session) = self.chat().session.clone() else {
            return;
        };
        let path = match path {
            Some(raw) if !raw.trim().is_empty() => PathBuf::from(raw.trim()),
            _ => self.core.default_export_path(&session),
        };
        match self.core.export_session(&session, &path) {
            Ok(path) => self.set_status(format!("exported session to {}", path.display()), cx),
            Err(error) => self.set_status(format!("export failed: {error}"), cx),
        }
    }

    fn cancel_rename_dialog(&mut self, cx: &mut Context<Self>) {
        let target = self.chat().rename_target.take();
        if target.is_some() {
            self.chat().open_panel(Panel::Sessions);
        } else {
            self.chat().close_panel();
        }
        cx.notify();
    }

    fn fork_saved_session(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.chat().running {
            self.set_status("wait for the current turn to finish", cx);
            return;
        }
        let session = match self.core.resume_session(id) {
            Ok(session) => session,
            Err(error) => {
                self.set_status(format!("fork failed: {error}"), cx);
                return;
            }
        };
        match self.core.fork_session(&session, None) {
            Ok(forked) => {
                let short = forked.meta.id.chars().take(8).collect::<String>();
                self.switch_session(forked, cx, format!("forked session {short}"));
            }
            Err(error) => self.set_status(format!("fork failed: {error}"), cx),
        }
    }

    fn export_saved_session(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.chat().running {
            self.set_status("wait for the current turn to finish", cx);
            return;
        }
        let session = match self.core.resume_session(id) {
            Ok(session) => session,
            Err(error) => {
                self.set_status(format!("export failed: {error}"), cx);
                return;
            }
        };
        let path = self.core.default_export_path(&session);
        match self.core.export_session(&session, &path) {
            Ok(path) => self.set_status(format!("exported session to {}", path.display()), cx),
            Err(error) => self.set_status(format!("export failed: {error}"), cx),
        }
    }

    fn fork_session(&mut self, title: Option<String>, cx: &mut Context<Self>) {
        if self.chat().running {
            self.set_status("wait for the current turn to finish", cx);
            return;
        }
        let Some(session) = self.chat().session.clone() else {
            return;
        };
        match self.core.fork_session(&session, title.as_deref()) {
            Ok(forked) => {
                let id = forked.meta.id.chars().take(8).collect::<String>();
                self.switch_session(forked, cx, format!("forked session {id}"));
            }
            Err(error) => self.set_status(format!("fork failed: {error}"), cx),
        }
    }

    fn compact_session(&mut self, instructions: Option<String>, cx: &mut Context<Self>) {
        if self.chat().running {
            self.set_status("wait for the current turn to finish", cx);
            return;
        }
        let Some(session) = self.chat().session.clone() else {
            return;
        };
        let cancel = Cancellation::new();
        self.cancellation = Some(cancel.clone());
        {
            let mut chat = self.chat();
            chat.running = true;
            chat.compacting = true;
            chat.transcript.push_notice("compacting context…");
        }
        let core = Arc::clone(&self.core);
        let tx = self.event_tx.clone();
        self.tokio.spawn(async move {
            let mut session = session;
            let result = core
                .compact_session_with_cancel(&mut session, instructions.as_deref(), &cancel)
                .await;
            let _ = tx.send(GuiEvent::CompactionFinished {
                session: Box::new(session),
                result,
            });
        });
        cx.notify();
    }

    fn open_models(&mut self, argument: Option<String>, cx: &mut Context<Self>) {
        if let Some(name) = argument {
            self.switch_endpoint(name, cx);
            return;
        }
        let endpoint = self.chat().endpoint.clone();
        {
            let mut chat = self.chat();
            chat.endpoints = self.core.endpoints();
            chat.models_filter.clear();
            chat.models_filtering = false;
            chat.model_selected = 0;
            chat.open_panel(Panel::Models);
        }
        self.load_models(endpoint);
        cx.notify();
    }

    fn switch_endpoint(&mut self, name: String, cx: &mut Context<Self>) {
        if self.chat().running {
            self.set_status("wait for the current turn to finish", cx);
            return;
        }
        let Some(mut session) = self.chat().session.clone() else {
            return;
        };
        let keep_models_panel = self.chat().panel == Panel::Models;
        match self.core.switch_endpoint(&mut session, &name) {
            Ok(endpoint) => {
                {
                    let mut chat = self.chat();
                    chat.session = Some(session);
                    chat.endpoints = self.core.endpoints();
                    chat.context_window = endpoint.context_window;
                    chat.panel = if keep_models_panel {
                        Panel::Models
                    } else {
                        Panel::None
                    };
                    chat.sync_session_meta();
                    chat.status = Some(format!("switched endpoint to {}", endpoint.name));
                }
                self.refresh_sessions();
                self.load_models(endpoint.name);
                self.refresh_context_window();
                cx.notify();
            }
            Err(error) => self.set_status(error.to_string(), cx),
        }
    }

    fn select_model(&mut self, model: String, cx: &mut Context<Self>) {
        if self.chat().running {
            self.set_status("wait for the current turn to finish", cx);
            return;
        }
        let Some(mut session) = self.chat().session.clone() else {
            return;
        };
        match self.core.select_model(&mut session, &model) {
            Ok(()) => {
                {
                    let mut chat = self.chat();
                    chat.session = Some(session);
                    chat.context_window = None;
                    chat.panel = Panel::None;
                    chat.sync_session_meta();
                    chat.status = Some(format!("model selected: {model}"));
                }
                self.refresh_context_window();
                cx.notify();
            }
            Err(error) => self.set_status(error.to_string(), cx),
        }
    }

    fn load_models(&mut self, endpoint: String) {
        {
            let mut chat = self.chat();
            chat.models_endpoint = Some(endpoint.clone());
            chat.models_loading = true;
            chat.models_error = None;
            chat.models.clear();
        }
        let core = Arc::clone(&self.core);
        let tx = self.event_tx.clone();
        self.tokio.spawn(async move {
            let result = core
                .list_models(&endpoint)
                .await
                .map_err(|error| error.to_string());
            let _ = tx.send(GuiEvent::ModelsLoaded { endpoint, result });
        });
    }

    fn refresh_context_window(&mut self) {
        let (endpoint, model, context_window) = {
            let chat = self.chat();
            (
                chat.endpoint.clone(),
                chat.model.clone(),
                chat.context_window,
            )
        };
        if context_window.is_some() {
            return;
        }
        let core = Arc::clone(&self.core);
        let tx = self.event_tx.clone();
        self.tokio.spawn(async move {
            let window = core.context_window(&endpoint, &model).await;
            let _ = tx.send(GuiEvent::ContextWindowLoaded {
                endpoint,
                model,
                window,
            });
        });
    }

    fn refresh_permissions(&mut self) {
        let grants = self.core.permission_grant_list();
        let rules = self.core.persistent_permission_list();
        let endpoint = self.chat().endpoint.clone();
        let settings = self.core.settings(&endpoint);
        let mut chat = self.chat();
        chat.permission_grants = grants;
        chat.persistent_rules = rules;
        chat.permission_settings = Some(settings);
        chat.clamp_selections();
    }

    fn toggle_permission_policy(&mut self, index: usize, cx: &mut Context<Self>) {
        let (endpoint, mut settings) = {
            let chat = self.chat();
            let Some(settings) = chat.permission_settings.clone() else {
                return;
            };
            (chat.endpoint.clone(), settings)
        };
        match index {
            0 => settings.allow_repo_reads = !settings.allow_repo_reads,
            1 => settings.allow_repo_writes = !settings.allow_repo_writes,
            2 => settings.auto_approve_shell = !settings.auto_approve_shell,
            3 => settings.auto_approve_destructive = !settings.auto_approve_destructive,
            _ => return,
        }
        match self.core.save_settings(&endpoint, &settings) {
            Ok(_) => {
                self.refresh_permissions();
                self.set_status(
                    format!(
                        "permission policy updated ({})",
                        policy_setting_label(index)
                    ),
                    cx,
                );
            }
            Err(error) => self.set_status(format!("failed to save permission policy: {error}"), cx),
        }
    }

    fn refresh_after_turn(&mut self) {
        self.refresh_sessions();
        let git_status = self.core.git_status();
        let resources = self.core.resources();
        let skills = resources
            .skills
            .iter()
            .map(|skill| (skill.name.clone(), skill.description.clone()))
            .collect::<Vec<_>>();
        let mut chat = self.chat();
        chat.git_status = git_status;
        chat.resource_sources = resources.sources.len();
        chat.skill_names = skills.iter().map(|(name, _)| name.clone()).collect();
        chat.skills = skills;
        chat.project_files = hilo_core::project::list_files(&self.core.project_dir);
        chat.project_branch =
            hilo_core::project::ProjectInfo::detect(&self.core.project_dir).git_branch;
    }

    fn revoke_grant(&mut self, tool: String, risk: Risk, cx: &mut Context<Self>) {
        let removed = self.core.revoke_permission_grant(&tool, risk);
        self.refresh_permissions();
        let message = if removed {
            format!("revoked always-allow for {tool} ({})", risk_label(risk))
        } else {
            "grant was already inactive".into()
        };
        self.set_status(message, cx);
    }

    fn revoke_rule(&mut self, tool: String, risk: Risk, cx: &mut Context<Self>) {
        match self.core.revoke_persistent_permission_rule(&tool, risk) {
            Ok(removed) => {
                self.refresh_permissions();
                let message = if removed {
                    format!("removed persistent rule for {tool} ({})", risk_label(risk))
                } else {
                    "rule was already inactive".into()
                };
                self.set_status(message, cx);
            }
            Err(error) => self.set_status(format!("failed to save permission rule: {error}"), cx),
        }
    }

    fn clear_grants(&mut self, cx: &mut Context<Self>) {
        self.core.clear_permission_grants();
        self.refresh_permissions();
        self.set_status("cleared all session grants", cx);
    }

    fn clear_rules(&mut self, cx: &mut Context<Self>) {
        match self.core.clear_persistent_permission_rules() {
            Ok(()) => {
                self.refresh_permissions();
                self.set_status("cleared all persistent rules", cx);
            }
            Err(error) => self.set_status(format!("failed to save permission rules: {error}"), cx),
        }
    }

    fn open_git(&mut self, cx: &mut Context<Self>) {
        let status = self.core.git_status();
        let diff = if status.is_some() {
            self.core.git_diff().unwrap_or_default()
        } else {
            String::new()
        };
        let mut chat = self.chat();
        chat.git_status = status;
        chat.git_diff = Some(diff);
        chat.open_panel(Panel::Git);
        drop(chat);
        cx.notify();
    }

    fn open_desktop(&mut self, cx: &mut Context<Self>) {
        {
            let mut chat = self.chat();
            chat.open_panel(Panel::Desktop);
            chat.desktop.loading = true;
            chat.desktop.error = None;
            chat.desktop.notice = None;
            chat.desktop.observation = None;
        }
        self.load_desktop(None);
        cx.notify();
    }

    fn load_desktop(&mut self, observe_window: Option<u64>) {
        let tx = self.event_tx.clone();
        self.tokio.spawn(async move {
            let snapshot = desktop::load_snapshot(observe_window).await;
            let _ = tx.send(GuiEvent::DesktopLoaded(Box::new(snapshot)));
        });
    }

    fn request_desktop_permissions(&mut self, cx: &mut Context<Self>) {
        {
            let mut chat = self.chat();
            chat.desktop.loading = true;
            chat.desktop.error = None;
            chat.desktop.notice = None;
        }
        let tx = self.event_tx.clone();
        self.tokio.spawn(async move {
            let snapshot = desktop::request_permissions().await;
            let _ = tx.send(GuiEvent::DesktopLoaded(Box::new(snapshot)));
        });
        cx.notify();
    }

    fn open_desktop_permission_settings(
        &mut self,
        permission: PermissionKind,
        cx: &mut Context<Self>,
    ) {
        match hilo_desktop::open_permission_settings(permission) {
            Ok(()) => self.set_status(format!("opened macOS {} settings", permission.label()), cx),
            Err(error) => self.set_status(format!("failed to open System Settings: {error}"), cx),
        }
    }

    fn observe_desktop_window(&mut self, window_id: u64, cx: &mut Context<Self>) {
        let snapshot = {
            let mut chat = self.chat();
            chat.desktop.loading = true;
            chat.desktop.clone()
        };
        let tx = self.event_tx.clone();
        self.tokio.spawn(async move {
            let snapshot = desktop::observe_window(snapshot, window_id).await;
            let _ = tx.send(GuiEvent::DesktopLoaded(Box::new(snapshot)));
        });
        cx.notify();
    }

    fn undo_last_turn(&mut self, cx: &mut Context<Self>) {
        if self.chat().running {
            self.set_status("wait for the current turn to finish", cx);
            return;
        }
        let Some(session) = self.chat().session.clone() else {
            return;
        };
        match self.core.undo_last_turn(&session) {
            Ok(outcome) => {
                let message = outcome.summary();
                let mut chat = self.chat();
                chat.status = Some(message.clone());
                chat.transcript.push_notice(message);
                chat.git_status = self.core.git_status();
                drop(chat);
                cx.notify();
            }
            Err(error) => {
                let message = error.to_string();
                let mut chat = self.chat();
                chat.status = Some(message.clone());
                chat.transcript.push_notice(message);
                drop(chat);
                cx.notify();
            }
        }
    }

    // --- modals ------------------------------------------------------------

    fn respond_approval(&mut self, decision: ApprovalDecision, cx: &mut Context<Self>) {
        let sender = {
            let mut chat = self.chat();
            if chat.approval.is_none() {
                return;
            }
            chat.approval = None;
            chat.approval_responder.take()
        };
        if let Some(sender) = sender {
            let _ = sender.send(decision);
        }
        cx.notify();
    }

    fn sync_question_state(&mut self, request: &QuestionRequest) {
        if self.question_id.as_deref() != Some(request.id.as_str()) {
            self.question_id = Some(request.id.clone());
            self.question_selected = vec![Vec::new(); request.questions.len()];
            self.question_custom = vec![String::new(); request.questions.len()];
            self.question_editing = None;
        }
    }

    fn clear_question_state(&mut self) {
        self.question_id = None;
        self.question_selected.clear();
        self.question_custom.clear();
        self.question_editing = None;
    }

    fn toggle_question_option(
        &mut self,
        question_index: usize,
        label: String,
        multi_select: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(selected) = self.question_selected.get_mut(question_index) else {
            return;
        };
        if multi_select {
            if let Some(position) = selected.iter().position(|item| item == &label) {
                selected.remove(position);
            } else {
                selected.push(label);
            }
        } else {
            *selected = vec![label];
        }
        cx.notify();
    }

    fn submit_question(&mut self, cx: &mut Context<Self>) {
        let (response, sender) = {
            let mut chat = self.chat();
            let Some(request) = chat.question.clone() else {
                return;
            };
            let answers = request
                .questions
                .iter()
                .enumerate()
                .map(|(index, question)| {
                    let custom = self
                        .question_custom
                        .get(index)
                        .map(|text| text.trim().to_string())
                        .filter(|text| !text.is_empty());
                    QuestionAnswer {
                        header: question.header.clone(),
                        question: question.question.clone(),
                        selected: self
                            .question_selected
                            .get(index)
                            .cloned()
                            .unwrap_or_default(),
                        custom,
                    }
                })
                .collect();
            chat.question = None;
            (QuestionResponse { answers }, chat.question_responder.take())
        };
        if let Some(sender) = sender {
            let _ = sender.send(Some(response));
        }
        self.clear_question_state();
        cx.notify();
    }

    fn dismiss_question(&mut self, cx: &mut Context<Self>) {
        let sender = {
            let mut chat = self.chat();
            if chat.question.is_none() {
                return;
            }
            chat.question = None;
            chat.question_responder.take()
        };
        if let Some(sender) = sender {
            let _ = sender.send(None);
        }
        self.clear_question_state();
        cx.notify();
    }

    fn toggle_tool(&mut self, id: String) {
        if !self.expanded_tools.remove(&id) {
            self.expanded_tools.insert(id);
        }
    }

    fn close_panel(&mut self, cx: &mut Context<Self>) {
        self.chat().close_panel();
        cx.notify();
    }

    // --- rendering helpers --------------------------------------------------

    fn render_markdown(&self, text: &str) -> Div {
        let mut container = div().flex().flex_col().gap_2().w_full();
        for block in markdown::parse(text) {
            let element = match block {
                markdown::Block::Paragraph(text) => div()
                    .w_full()
                    .line_height(px(23.))
                    .text_color(rgb(TEXT))
                    .child(text),
                markdown::Block::Heading { level, text } => div()
                    .w_full()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .when(level <= 1, |this| this.text_lg())
                    .when(level == 2, |this| this.text_base())
                    .text_color(rgb(TEXT))
                    .child(text),
                markdown::Block::Code { lang, lines } => {
                    let mut block = div()
                        .w_full()
                        .rounded_lg()
                        .border_1()
                        .border_color(rgb(BORDER))
                        .bg(rgb(CODE_BG))
                        .overflow_hidden()
                        .flex()
                        .flex_col();
                    if let Some(lang) = lang {
                        block = block.child(
                            div()
                                .px_3()
                                .py_1()
                                .bg(rgb(SURFACE))
                                .border_b_1()
                                .border_color(rgb(BORDER))
                                .text_xs()
                                .text_color(rgb(SUBTLE))
                                .child(lang),
                        );
                    }
                    let mut body = div()
                        .p_3()
                        .flex()
                        .flex_col()
                        .gap_0p5()
                        .font_family("Menlo")
                        .text_sm()
                        .line_height(px(20.))
                        .text_color(rgb(0xd6d6dc));
                    for line in lines {
                        body = body.child(div().child(line));
                    }
                    block.child(body)
                }
                markdown::Block::Bullet { indent, text } => div()
                    .w_full()
                    .pl(px(indent as f32 * 16.))
                    .flex()
                    .flex_row()
                    .gap_2()
                    .items_start()
                    .child(div().text_color(rgb(ACCENT)).child("•"))
                    .child(
                        div()
                            .flex_1()
                            .line_height(px(23.))
                            .text_color(rgb(TEXT))
                            .child(text),
                    ),
                markdown::Block::Quote(text) => div()
                    .w_full()
                    .pl_3()
                    .border_l_2()
                    .border_color(rgb(BORDER_STRONG))
                    .line_height(px(22.))
                    .text_color(rgb(MUTED))
                    .child(text),
                markdown::Block::Rule => div().w_full().h(px(1.)).bg(rgb(BORDER)),
            };
            container = container.child(element);
        }
        container
    }

    fn render_entry(&self, entry: &Entry, show_reasoning: bool, cx: &mut Context<Self>) -> Div {
        match entry {
            Entry::User { text } => {
                let mentions = mention_paths(text);
                let mut bubble = div()
                    .flex()
                    .flex_col()
                    .items_end()
                    .gap_1()
                    .max_w(px(560.))
                    .child(
                        div()
                            .px_3()
                            .py_2()
                            .rounded_xl()
                            .bg(rgb(USER_BUBBLE))
                            .border_1()
                            .border_color(rgb(BORDER))
                            .line_height(px(22.))
                            .text_color(rgb(TEXT))
                            .child(text.clone()),
                    );
                if !mentions.is_empty() {
                    let mut links = div().flex().flex_row().flex_wrap().justify_end().gap_1();
                    for (index, path) in mentions.into_iter().enumerate() {
                        let target = path.clone();
                        let on_open = cx.listener(
                            move |view: &mut WorkspaceView, _: &ClickEvent, _window, cx| {
                                view.open_in_editor_path(&target, None, cx);
                            },
                        );
                        links = links.child(ghost_button(
                            format!("mention-open-{index}-{path}"),
                            format!("↗ {path}"),
                            on_open,
                        ));
                    }
                    bubble = bubble.child(links);
                }
                div().flex().flex_row().justify_end().w_full().child(bubble)
            }
            Entry::Assistant { text, streaming } => div()
                .w_full()
                .text_color(rgb(if *streaming { MUTED } else { TEXT }))
                .child(self.render_markdown(&format!(
                    "{}{}",
                    text,
                    if *streaming { "▌" } else { "" }
                ))),
            Entry::Reasoning { text, streaming } => {
                if !show_reasoning {
                    return div();
                }
                div()
                    .w_full()
                    .pl_3()
                    .border_l_2()
                    .border_color(rgb(BORDER_STRONG))
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(rgb(SUBTLE))
                            .child(if *streaming {
                                "THINKING…"
                            } else {
                                "THINKING"
                            }),
                    )
                    .child(
                        div()
                            .text_sm()
                            .line_height(px(21.))
                            .text_color(rgb(SUBTLE))
                            .child(text.clone()),
                    )
            }
            Entry::Tool {
                id,
                name,
                args,
                depth,
                status,
                detail,
            } => {
                let expanded = self.expanded_tools.contains(id);
                let (marker, color) = match status {
                    ToolStatus::Pending => ("○", SUBTLE),
                    ToolStatus::Running => ("◐", ACCENT),
                    ToolStatus::Done => ("✓", OK),
                    ToolStatus::Error => ("✕", ERROR),
                    ToolStatus::Cancelled => ("⊘", WARN),
                };
                let indent = px(*depth as f32 * 16.0);
                let caret = if expanded { "▾" } else { "▸" };
                let click_id = id.clone();
                let on_click = cx.listener(
                    move |view: &mut WorkspaceView, _: &ClickEvent, _window, cx| {
                        view.toggle_tool(click_id.clone());
                        cx.notify();
                    },
                );
                let shown_args = if expanded {
                    args.clone()
                } else {
                    truncate(args, 120)
                };
                let detail = detail.as_ref().map(|detail| {
                    if expanded {
                        detail.clone()
                    } else {
                        crate::transcript::preview_text(detail)
                    }
                });
                let open_target = tool_open_target(args);
                let open_button = open_target.map(|(path, line)| {
                    let on_open = cx.listener(
                        move |view: &mut WorkspaceView, _: &ClickEvent, _window, cx| {
                            cx.stop_propagation();
                            view.open_in_editor_path(&path, line, cx);
                        },
                    );
                    ghost_button(format!("tool-open-{id}"), "Open ↗", on_open)
                });
                let mut card = div()
                    .id(format!("tool-{id}"))
                    .w_full()
                    .ml(indent)
                    .rounded_lg()
                    .border_1()
                    .border_color(rgb(if expanded { BORDER_STRONG } else { BORDER }))
                    .bg(rgb(if expanded { SURFACE } else { BG }))
                    .px_3()
                    .py_2()
                    .cursor_pointer()
                    .hover(|style| style.bg(rgb(SURFACE)))
                    .on_click(on_click)
                    .flex()
                    .flex_col()
                    .gap_2();
                let mut header = div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .w(px(14.))
                            .text_sm()
                            .text_color(rgb(color))
                            .child(marker),
                    )
                    .child(
                        div()
                            .text_sm()
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(rgb(TEXT))
                            .child(name.clone()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .text_sm()
                            .text_color(rgb(SUBTLE))
                            .truncate()
                            .child(shown_args),
                    );
                if let Some(open) = open_button {
                    header = header.child(open);
                }
                header = header.child(div().text_xs().text_color(rgb(SUBTLE)).child(caret));
                card = card.child(header);
                if expanded && let Some(detail) = detail {
                    card = card.child(
                        div()
                            .ml(px(22.))
                            .p_2()
                            .rounded_md()
                            .bg(rgb(CODE_BG))
                            .border_1()
                            .border_color(rgb(BORDER))
                            .font_family("Menlo")
                            .text_xs()
                            .line_height(px(18.))
                            .text_color(rgb(MUTED))
                            .child(detail),
                    );
                }
                div().w_full().child(card)
            }
            Entry::Notice { text } => div()
                .w_full()
                .rounded_lg()
                .border_1()
                .border_color(rgb(BORDER))
                .bg(rgb(SURFACE))
                .px_3()
                .py_2()
                .text_sm()
                .text_color(rgb(MUTED))
                .child(text.clone()),
        }
    }

    fn render_sidebar(&self, cx: &mut Context<Self>) -> Div {
        let (project, sessions, active_id, endpoint, model, sidebar_open) = {
            let chat = self.chat();
            (
                chat.project.clone(),
                chat.sessions.clone(),
                chat.session.as_ref().map(|session| session.meta.id.clone()),
                chat.endpoint.clone(),
                chat.model.clone(),
                chat.sidebar_open,
            )
        };
        if !sidebar_open {
            return div();
        }
        let new_click = cx.listener(|view: &mut WorkspaceView, _: &ClickEvent, _window, cx| {
            view.new_session(cx);
        });
        let nav = [
            (Panel::Sessions, "Sessions", "▤"),
            (Panel::Models, "Models", "◎"),
            (Panel::Git, "Git", "⑂"),
            (Panel::Permissions, "Permissions", "◆"),
            (Panel::Desktop, "Desktop", "▣"),
            (Panel::Status, "Status", "●"),
            (Panel::Tasks, "Tasks", "▷"),
            (Panel::Resources, "MCP & Skills", "✧"),
            (Panel::Settings, "Settings", "⚙"),
            (Panel::Help, "Help", "?"),
        ];
        let mut nav_column = div().flex().flex_row().flex_wrap().gap_1().w_full();
        for (panel, label, glyph) in nav {
            let click = cx.listener(
                move |view: &mut WorkspaceView, _: &ClickEvent, _window, cx| match panel {
                    Panel::Sessions => view.open_sessions(None, cx),
                    Panel::Models => view.open_models(None, cx),
                    Panel::Git => view.open_git(cx),
                    Panel::Permissions => {
                        view.refresh_permissions();
                        view.chat().open_panel(Panel::Permissions);
                        cx.notify();
                    }
                    Panel::Desktop => view.open_desktop(cx),
                    Panel::Status => {
                        view.refresh_permissions();
                        view.chat().open_panel(Panel::Status);
                        cx.notify();
                    }
                    Panel::Tasks => view.open_tasks(cx),
                    Panel::Resources => view.open_resources(ResourceTab::Mcp, cx),
                    Panel::Settings => view.open_settings(cx),
                    Panel::Help => {
                        view.chat().open_panel(Panel::Help);
                        cx.notify();
                    }
                    _ => {}
                },
            );
            nav_column = nav_column.child(div().w(px(117.)).child(nav_button(
                format!("nav-{label}"),
                format!("{glyph}  {label}"),
                click,
            )));
        }

        let mut session_list = div().flex().flex_col().gap_0p5().w_full();
        if sessions.is_empty() {
            session_list = session_list.child(
                div()
                    .px_2()
                    .py_2()
                    .text_xs()
                    .text_color(rgb(SUBTLE))
                    .child("No saved sessions yet"),
            );
        }
        for meta in sessions.iter().take(14) {
            let id = meta.id.clone();
            let active = active_id.as_deref() == Some(meta.id.as_str());
            let label = meta.display_name();
            let stamp = meta.updated_at.format("%m/%d").to_string();
            let click = cx.listener(
                move |view: &mut WorkspaceView, event: &ClickEvent, _window, cx| {
                    let modifiers = event.modifiers();
                    if modifiers.platform || modifiers.control {
                        view.request_open_session_in_new_tab(&id, cx);
                    } else {
                        view.open_session(&id, cx);
                    }
                },
            );
            session_list = session_list.child(
                div()
                    .id(format!("sidebar-session-{}", meta.id))
                    .w_full()
                    .px_2()
                    .py_2()
                    .rounded_lg()
                    .bg(rgb(if active { SURFACE } else { SIDEBAR }))
                    .hover(move |style| style.bg(rgb(if active { SURFACE_HI } else { SURFACE })))
                    .cursor_pointer()
                    .on_click(click)
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(div().size(px(5.)).rounded_full().bg(rgb(if active {
                        ACCENT
                    } else {
                        SIDEBAR
                    })))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .truncate()
                            .text_sm()
                            .font_weight(if active {
                                gpui::FontWeight::MEDIUM
                            } else {
                                gpui::FontWeight::NORMAL
                            })
                            .text_color(rgb(if active { TEXT } else { MUTED }))
                            .child(label),
                    )
                    .child(div().text_xs().text_color(rgb(SUBTLE)).child(stamp)),
            );
        }

        div()
            .w(px(264.))
            .h_full()
            .flex()
            .flex_col()
            .bg(rgb(SIDEBAR))
            .border_r_1()
            .border_color(rgb(BORDER))
            .child(
                div()
                    .p_4()
                    .pb_3()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_3()
                    .child(
                        div()
                            .size(px(30.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_lg()
                            .bg(rgb(ACCENT_SOFT))
                            .border_1()
                            .border_color(rgb(ACCENT_BORDER))
                            .text_sm()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(rgb(ACCENT_TEXT))
                            .child("H"),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_0p5()
                            .min_w(px(0.))
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(rgb(TEXT))
                                    .child("Hilo"),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(SUBTLE))
                                    .truncate()
                                    .child(project_basename(&project)),
                            ),
                    ),
            )
            .child(
                div().px_3().pb_3().child(
                    div()
                        .id("sidebar-new-session")
                        .w_full()
                        .px_3()
                        .py_2()
                        .rounded_lg()
                        .bg(rgb(ACCENT))
                        .text_sm()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(rgb(BG))
                        .cursor_pointer()
                        .hover(|style| style.bg(rgb(0x8aa8ff)))
                        .on_click(new_click)
                        .child("＋  New session"),
                ),
            )
            .child(
                div()
                    .px_4()
                    .pb_1()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_xs()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(rgb(SUBTLE))
                            .child("SESSIONS"),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(SUBTLE))
                            .child(sessions.len().to_string()),
                    ),
            )
            .child(
                div()
                    .id("sidebar-sessions")
                    .px_2()
                    .pb_2()
                    .flex_1()
                    .min_h(px(0.))
                    .overflow_y_scroll()
                    .child(session_list),
            )
            .child(
                div()
                    .px_2()
                    .py_2()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .border_t_1()
                    .border_color(rgb(BORDER))
                    .child(nav_column)
                    .child(
                        div()
                            .mt_1()
                            .px_2()
                            .py_1()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .child(div().size(px(6.)).rounded_full().bg(rgb(OK)))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .truncate()
                                    .text_xs()
                                    .text_color(rgb(SUBTLE))
                                    .child(format!("{model} · {endpoint}")),
                            ),
                    ),
            )
    }

    fn render_header(&self, cx: &mut Context<Self>) -> Div {
        let (title, endpoint, model, running, compacting, show_reasoning) = {
            let chat = self.chat();
            let title = chat
                .session
                .as_ref()
                .map(|session| session.meta.display_name())
                .unwrap_or_else(|| "New session".into());
            (
                title,
                chat.endpoint.clone(),
                chat.model.clone(),
                chat.running,
                chat.compacting,
                chat.show_reasoning,
            )
        };
        let sidebar_click = cx.listener(|view: &mut WorkspaceView, _: &ClickEvent, _window, cx| {
            let mut chat = view.chat();
            chat.sidebar_open = !chat.sidebar_open;
            drop(chat);
            cx.notify();
        });
        let models_click = cx.listener(|view: &mut WorkspaceView, _: &ClickEvent, _window, cx| {
            view.open_models(None, cx);
        });
        let reasoning_click =
            cx.listener(|view: &mut WorkspaceView, _: &ClickEvent, _window, cx| {
                let mut chat = view.chat();
                chat.show_reasoning = !chat.show_reasoning;
                drop(chat);
                cx.notify();
            });
        let state_label = if compacting {
            "Compacting"
        } else if running {
            "Working"
        } else {
            "Ready"
        };
        let state_color = if running || compacting { WARN } else { OK };
        div()
            .w_full()
            .h(px(52.))
            .px_4()
            .bg(rgb(BG))
            .border_b_1()
            .border_color(rgb(BORDER))
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap_3()
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .min_w(px(0.))
                    .child(icon_button("toggle-sidebar", "☰", sidebar_click))
                    .child(
                        div()
                            .text_sm()
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(rgb(TEXT))
                            .truncate()
                            .child(title),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_1()
                            .px_2()
                            .py_1()
                            .rounded_full()
                            .border_1()
                            .border_color(rgb(BORDER))
                            .bg(rgb(SURFACE))
                            .child(div().size(px(6.)).rounded_full().bg(rgb(state_color)))
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(rgb(MUTED))
                                    .child(state_label),
                            ),
                    )
                    .child(chip_button(
                        "header-models",
                        truncate(&format!("{model} · {endpoint}"), 30),
                        false,
                        models_click,
                    ))
                    .child(chip_button(
                        "header-reasoning",
                        "Reasoning",
                        show_reasoning,
                        reasoning_click,
                    )),
            )
    }

    fn render_status_bar(&self) -> Div {
        let (status, running, compacting, usage, context_window, queued, pending) = {
            let chat = self.chat();
            (
                chat.status.clone(),
                chat.running,
                chat.compacting,
                chat.usage.clone(),
                chat.context_window,
                chat.queued_followups.len(),
                chat.pending_steering.len(),
            )
        };
        let left = status.unwrap_or_else(|| {
            if compacting {
                "Compacting context…".into()
            } else if running {
                "Agent running · Esc cancels".into()
            } else {
                "Ready · /help for commands".into()
            }
        });
        let mut right_parts = Vec::new();
        if let Some(usage) = usage {
            let input = usage
                .input_tokens
                .map_or_else(|| "?".into(), |value| value.to_string());
            let output = usage
                .output_tokens
                .map_or_else(|| "?".into(), |value| value.to_string());
            right_parts.push(format!("{input} in / {output} out"));
        }
        if let Some(window) = context_window {
            right_parts.push(format!("context {window}"));
        }
        if pending > 0 {
            right_parts.push(format!("{pending} steering"));
        }
        if queued > 0 {
            right_parts.push(format!("{queued} queued"));
        }
        div()
            .w_full()
            .h(px(26.))
            .px_4()
            .bg(rgb(BG))
            .border_t_1()
            .border_color(rgb(BORDER))
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap_2()
            .text_xs()
            .text_color(rgb(SUBTLE))
            .child(div().flex_1().min_w(px(0.)).truncate().child(left))
            .child(div().child(right_parts.join("  ·  ")))
    }

    fn render_composer(
        &self,
        text: String,
        cursor: usize,
        running: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let placeholder = if running {
            "Steer the running turn…"
        } else {
            "Message Hilo…"
        };
        let display = if text.is_empty() {
            format!("▌{placeholder}")
        } else {
            let mut display = String::with_capacity(text.len() + 4);
            display.push_str(&text[..cursor]);
            display.push('▌');
            display.push_str(&text[cursor..]);
            display
        };
        let send_click = cx.listener(|view: &mut WorkspaceView, _: &ClickEvent, _window, cx| {
            view.submit(cx);
        });
        let cancel_click = cx.listener(|view: &mut WorkspaceView, _: &ClickEvent, _window, cx| {
            view.cancel_turn(cx);
        });

        let mut column = div().w_full().max_w(px(720.)).flex().flex_col().gap_2();
        let live_suggestions = self.current_suggestions();
        if !live_suggestions.is_empty() {
            let mut list = div()
                .w_full()
                .rounded_lg()
                .border_1()
                .border_color(rgb(BORDER))
                .bg(rgb(SURFACE))
                .p_1()
                .flex()
                .flex_col()
                .gap_0p5();
            for (index, suggestion) in live_suggestions.into_iter().take(6).enumerate() {
                let action = suggestion.clone();
                let click = cx.listener(
                    move |view: &mut WorkspaceView, _: &ClickEvent, _window, cx| {
                        view.apply_suggestion(action.clone(), false, cx);
                    },
                );
                let mut row = div()
                    .id(format!("suggest-{index}-{}", suggestion.label))
                    .w_full()
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .cursor_pointer()
                    .hover(|style| style.bg(rgb(SURFACE_HI)))
                    .on_click(click)
                    .child(
                        div()
                            .text_sm()
                            .text_color(rgb(TEXT))
                            .child(suggestion.label.clone()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .text_xs()
                            .text_color(rgb(SUBTLE))
                            .truncate()
                            .child(suggestion.detail.clone()),
                    );
                if suggestion.kind == SuggestionKind::File {
                    let path = suggestion.label.clone();
                    let on_open = cx.listener(
                        move |view: &mut WorkspaceView, _: &ClickEvent, _window, cx| {
                            cx.stop_propagation();
                            view.open_in_editor_path(&path, None, cx);
                        },
                    );
                    row = row.child(ghost_button(
                        format!("suggest-open-{index}-{}", suggestion.label),
                        "↗",
                        on_open,
                    ));
                }
                list = list.child(row);
            }
            column = column.child(list);
        }

        let input_card = div()
            .w_full()
            .rounded_xl()
            .bg(rgb(SURFACE))
            .border_1()
            .border_color(rgb(if running { WARN } else { BORDER_STRONG }))
            .px_3()
            .pt_3()
            .pb_2()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .min_h(px(44.))
                    .cursor(CursorStyle::IBeam)
                    .line_height(px(22.))
                    .when(text.is_empty(), |this| {
                        this.text_color(rgb(SUBTLE)).child(display.clone())
                    })
                    .when(!text.is_empty(), |this| {
                        this.text_color(rgb(TEXT)).child(display.clone())
                    }),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .truncate()
                            .text_xs()
                            .text_color(rgb(SUBTLE))
                            .child(if running {
                                "Enter steers  ·  Alt+Enter queues follow-up  ·  Esc cancels"
                            } else {
                                "Enter sends  ·  Shift+Enter newline  ·  / commands  ·  @ files"
                            }),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .when(running, |this| {
                                this.child(button(
                                    "composer-cancel",
                                    "Cancel",
                                    SUBTLE,
                                    cancel_click,
                                ))
                            })
                            .child(primary_button(
                                "composer-send",
                                if running { "Steer" } else { "Send" },
                                send_click,
                            )),
                    ),
            );

        column = column.child(input_card);
        div()
            .w_full()
            .flex()
            .justify_center()
            .px_4()
            .pt_2()
            .pb_3()
            .bg(rgb(BG))
            .child(column)
    }

    fn render_panel(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let panel = self.chat().panel;
        if panel == Panel::None {
            return div().into_any_element();
        }
        let title = match panel {
            Panel::Help => "Help & shortcuts",
            Panel::Sessions => "Sessions",
            Panel::Models => "Models",
            Panel::Permissions => "Permissions",
            Panel::Git => "Git working tree",
            Panel::Status => "Session status",
            Panel::Desktop => "Desktop observation",
            Panel::Find => "Find in transcript",
            Panel::Rename => "Rename session",
            Panel::Fork => "Fork session",
            Panel::Tasks => "Background tasks",
            Panel::Resources => "MCP tools & skills",
            Panel::Settings => "Settings",
            Panel::None => "",
        };
        let close_click = cx.listener(|view: &mut WorkspaceView, _: &ClickEvent, _window, cx| {
            view.close_panel(cx);
        });
        let body = self.render_panel_body(panel, cx);
        div()
            .id("panel-overlay")
            .occlude()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .bg(rgba(0x000000a0))
            .flex()
            .justify_end()
            .child(
                div()
                    .w(px(560.))
                    .h_full()
                    .bg(rgb(BG))
                    .border_l_1()
                    .border_color(rgb(BORDER))
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    .child(
                        div()
                            .w_full()
                            .h(px(52.))
                            .px_4()
                            .border_b_1()
                            .border_color(rgb(BORDER))
                            .flex()
                            .flex_row()
                            .justify_between()
                            .items_center()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(rgb(TEXT))
                                    .child(title),
                            )
                            .child(icon_button("panel-close", "✕", close_click)),
                    )
                    .child(
                        div()
                            .id("panel-body")
                            .flex_1()
                            .min_h(px(0.))
                            .overflow_y_scroll()
                            .track_scroll(&self.panel_scroll)
                            .p_4()
                            .child(body),
                    ),
            )
            .into_any_element()
    }

    fn render_panel_body(&self, panel: Panel, cx: &mut Context<Self>) -> Div {
        match panel {
            Panel::Help => self.render_help_panel(),
            Panel::Sessions => self.render_sessions_panel(cx),
            Panel::Models => render_models_panel(self.models_panel_data(), cx),
            Panel::Permissions => render_permissions_panel(self.permissions_panel_data(), cx),
            Panel::Git => self.render_git_panel(cx),
            Panel::Status => self.render_status_panel(),
            Panel::Desktop => render_desktop_panel(self.desktop_panel_data(), cx),
            Panel::Find => render_find_panel(&self.find_panel_data()),
            Panel::Rename => self.render_rename_panel(cx),
            Panel::Fork => self.render_fork_panel(cx),
            Panel::Tasks => self.render_tasks_panel(cx),
            Panel::Resources => self.render_resources_panel(cx),
            Panel::Settings => render_settings_panel(self.settings_panel_data(), cx),
            Panel::None => div(),
        }
    }

    fn render_help_panel(&self) -> Div {
        let mut panel = div().flex().flex_col().gap_4();
        panel = panel.child(section_title("Commands"));
        let mut commands_col = div().flex().flex_col().gap_1();
        for spec in commands::COMMANDS {
            commands_col = commands_col.child(
                div()
                    .flex()
                    .flex_row()
                    .items_start()
                    .gap_3()
                    .py_0p5()
                    .child(
                        div()
                            .w(px(200.))
                            .text_sm()
                            .font_family("Menlo")
                            .text_color(rgb(MUTED))
                            .child(spec.usage),
                    )
                    .child(
                        div()
                            .flex_1()
                            .text_sm()
                            .text_color(rgb(TEXT))
                            .child(spec.description),
                    ),
            );
        }
        panel = panel
            .child(commands_col)
            .child(section_title("Keyboard shortcuts"));
        let shortcuts = [
            ("Enter", "Send prompt or steer running turn"),
            ("Shift/Alt + Enter", "Insert newline in composer"),
            ("Esc", "Cancel running turn / close panel / skip question"),
            (
                "y / Enter / a / p / n",
                "Approval: allow, always allow, save rule, reject",
            ),
            (
                "Up / Down",
                "Recall submitted prompt history or move panel selection",
            ),
            ("PageUp / PageDown", "Scroll transcript or jump panel lists"),
            (
                "Tab / Enter",
                "Accept command or @file suggestion / panel action",
            ),
            ("Cmd/Ctrl + K", "Toggle this help panel"),
            ("Cmd/Ctrl + B", "Toggle sidebar"),
            ("Cmd/Ctrl + R", "Toggle reasoning visibility"),
            ("Cmd/Ctrl + F", "Find in transcript"),
            (
                "Cmd/Ctrl + T / W",
                "New tab / close tab (confirms while a turn is running)",
            ),
            (
                "Ctrl + Tab / Ctrl + Shift + Tab",
                "Cycle to the next / previous tab",
            ),
            ("Cmd/Ctrl + 1..9", "Switch to the tab at that position"),
            (
                "Cmd/Ctrl + Shift + 1..9",
                "Open sessions/models/git/permissions/desktop/status/help/tasks/settings",
            ),
            (
                "Sessions",
                "↑/↓ select · Enter open · r rename · d delete · / filter",
            ),
            (
                "Permissions",
                "↑/↓ select · Enter/Space toggle or revoke · c clear grants · C clear rules",
            ),
        ];
        let mut keys = div().flex().flex_col().gap_2();
        for (key, description) in shortcuts {
            keys = keys.child(
                div()
                    .flex()
                    .flex_row()
                    .items_start()
                    .gap_3()
                    .child(div().w(px(200.)).child(kbd(key)))
                    .child(
                        div()
                            .flex_1()
                            .text_sm()
                            .line_height(px(21.))
                            .text_color(rgb(TEXT))
                            .child(description),
                    ),
            );
        }
        panel.child(keys)
    }

    fn render_sessions_panel(&self, cx: &mut Context<Self>) -> Div {
        let (sessions, active_id, selected, filtering, filter_text, confirm) = {
            let chat = self.chat();
            (
                chat.filtered_sessions(),
                chat.session.as_ref().map(|session| session.meta.id.clone()),
                chat.session_selected,
                chat.session_filtering,
                chat.session_filter.text().to_string(),
                chat.session_delete_confirm.clone(),
            )
        };
        let new_click = cx.listener(|view: &mut WorkspaceView, _: &ClickEvent, _window, cx| {
            view.new_session(cx);
        });
        let refresh_click = cx.listener(|view: &mut WorkspaceView, _: &ClickEvent, _window, cx| {
            view.refresh_sessions();
            let count = view.chat().sessions.len();
            view.chat().panel = Panel::Sessions;
            view.set_status(format!("{count} saved session(s)"), cx);
        });
        let filter_click = cx.listener(|view: &mut WorkspaceView, _: &ClickEvent, _window, cx| {
            view.chat().session_filtering = true;
            cx.notify();
        });
        let clear_click = cx.listener(|view: &mut WorkspaceView, _: &ClickEvent, _window, cx| {
            {
                let mut chat = view.chat();
                chat.session_filter.clear();
                chat.session_selected = 0;
                chat.session_filtering = false;
            }
            cx.notify();
        });
        let filter_box_click =
            cx.listener(|view: &mut WorkspaceView, _: &ClickEvent, _window, cx| {
                view.chat().session_filtering = true;
                cx.notify();
            });
        let mut panel = div().flex().flex_col().gap_2().child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .child(button("sessions-new", "New session", OK, new_click))
                .child(button("sessions-refresh", "Refresh", ACCENT, refresh_click))
                .child(button(
                    "sessions-filter",
                    "Filter (/)",
                    ACCENT,
                    filter_click,
                ))
                .child(button(
                    "sessions-clear-filter",
                    "Clear",
                    SUBTLE,
                    clear_click,
                )),
        );
        let filter_display = if filter_text.is_empty() {
            if filtering {
                "type to filter sessions…▌".to_string()
            } else {
                "filter by title, id, endpoint or model · press /".to_string()
            }
        } else if filtering {
            format!("{filter_text}▌")
        } else {
            format!("{filter_text} · press / to edit")
        };
        panel = panel.child(
            div()
                .id("sessions-filter-box")
                .w_full()
                .px_2()
                .py_1()
                .rounded_md()
                .bg(rgb(CODE_BG))
                .border_1()
                .border_color(rgb(if filtering { ACCENT_BORDER } else { BORDER }))
                .text_sm()
                .text_color(rgb(if filter_text.is_empty() && !filtering {
                    SUBTLE
                } else {
                    TEXT
                }))
                .cursor_pointer()
                .on_click(filter_box_click)
                .child(filter_display),
        );
        if let Some(confirm_id) = confirm {
            let name = sessions
                .iter()
                .find(|meta| meta.id == confirm_id)
                .map(|meta| meta.display_name())
                .unwrap_or_else(|| confirm_id.chars().take(8).collect::<String>());
            let yes_click = cx.listener(
                move |view: &mut WorkspaceView, _: &ClickEvent, _window, cx| {
                    view.confirm_delete_session(cx);
                },
            );
            let no_click = cx.listener(|view: &mut WorkspaceView, _: &ClickEvent, _window, cx| {
                view.chat().session_delete_confirm = None;
                cx.notify();
            });
            panel = panel.child(
                div()
                    .w_full()
                    .p_2()
                    .rounded_md()
                    .bg(rgb(SURFACE))
                    .border_1()
                    .border_color(rgb(ERROR))
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .text_sm()
                            .text_color(rgb(ERROR))
                            .child(format!("Delete session \"{name}\"? This cannot be undone.")),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .gap_2()
                            .child(button(
                                "sessions-confirm-delete",
                                "Delete (y)",
                                ERROR,
                                yes_click,
                            ))
                            .child(button(
                                "sessions-cancel-delete",
                                "Cancel (n)",
                                SUBTLE,
                                no_click,
                            )),
                    ),
            );
        }
        if sessions.is_empty() {
            panel = panel.child(empty_hint("No saved sessions match."));
        }
        for (index, meta) in sessions.into_iter().enumerate() {
            let id = meta.id.clone();
            let active = active_id.as_deref() == Some(meta.id.as_str());
            let is_selected = index == selected;
            let open_id = id.clone();
            let open_click = cx.listener(
                move |view: &mut WorkspaceView, event: &ClickEvent, _window, cx| {
                    let modifiers = event.modifiers();
                    if modifiers.platform || modifiers.control {
                        view.request_open_session_in_new_tab(&open_id, cx);
                    } else {
                        view.open_session(&open_id, cx);
                    }
                },
            );
            let select_id = id.clone();
            let select_click = cx.listener(
                move |view: &mut WorkspaceView, _: &ClickEvent, _window, cx| {
                    let mut chat = view.chat();
                    if let Some(position) = chat
                        .filtered_sessions()
                        .iter()
                        .position(|item| item.id == select_id)
                    {
                        chat.session_selected = position;
                    }
                    drop(chat);
                    cx.notify();
                },
            );
            let rename_id = id.clone();
            let title = meta.title.clone();
            let rename_click = cx.listener(
                move |view: &mut WorkspaceView, _: &ClickEvent, _window, cx| {
                    view.open_rename_dialog(Some(rename_id.clone()), title.clone(), cx);
                },
            );
            let fork_id = id.clone();
            let fork_active = active;
            let fork_click = cx.listener(
                move |view: &mut WorkspaceView, _: &ClickEvent, _window, cx| {
                    if fork_active {
                        view.open_fork_picker(cx);
                    } else {
                        view.fork_saved_session(&fork_id, cx);
                    }
                },
            );
            let export_id = id.clone();
            let export_active = active;
            let export_click = cx.listener(
                move |view: &mut WorkspaceView, _: &ClickEvent, _window, cx| {
                    if export_active {
                        view.export_session(None, cx);
                    } else {
                        view.export_saved_session(&export_id, cx);
                    }
                },
            );
            let delete_id = id.clone();
            let delete_click = cx.listener(
                move |view: &mut WorkspaceView, _: &ClickEvent, _window, cx| {
                    view.request_delete_session(&delete_id, cx);
                },
            );
            let id_short = meta.id.chars().take(8).collect::<String>();
            let updated = meta.updated_at.format("%Y-%m-%d %H:%M");
            panel = panel.child(
                div()
                    .id(format!("session-row-{id}"))
                    .w_full()
                    .p_2()
                    .rounded_md()
                    .bg(rgb(if is_selected { SURFACE_HI } else { SURFACE }))
                    .when(active, |this| this.border_l_2().border_color(rgb(ACCENT)))
                    .flex()
                    .flex_col()
                    .gap_1()
                    .cursor_pointer()
                    .on_click(select_click)
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_start()
                            .justify_between()
                            .gap_2()
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap_0p5()
                                    .flex_1()
                                    .child(
                                        div()
                                            .font_weight(gpui::FontWeight::SEMIBOLD)
                                            .text_color(rgb(TEXT))
                                            .child(meta.display_name()),
                                    )
                                    .child(div().text_xs().text_color(rgb(SUBTLE)).child(format!(
                                        "{id_short} · {} · {} · {} turns · {} tokens · {updated}",
                                        meta.endpoint,
                                        meta.model,
                                        meta.metrics.turns,
                                        meta.metrics.total_tokens()
                                    ))),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .flex_wrap()
                                    .gap_1()
                                    .child(button(format!("open-{id}"), "Open", ACCENT, open_click))
                                    .child(button(
                                        format!("rename-{id}"),
                                        "Rename",
                                        MUTED,
                                        rename_click,
                                    ))
                                    .child(button(format!("fork-{id}"), "Fork", TEAL, fork_click))
                                    .child(button(
                                        format!("export-{id}"),
                                        "Export",
                                        MUTED,
                                        export_click,
                                    ))
                                    .child(button(
                                        format!("delete-{id}"),
                                        "Delete",
                                        ERROR,
                                        delete_click,
                                    )),
                            ),
                    ),
            );
        }
        panel.child(
            div()
                .text_xs()
                .text_color(rgb(SUBTLE))
                .child("↑/↓ select · Enter open · r rename · d delete · / filter · Esc close"),
        )
    }

    fn render_rename_panel(&self, cx: &mut Context<Self>) -> Div {
        let (target, active_name, input_text, input_cursor) = {
            let chat = self.chat();
            (
                chat.rename_target.clone(),
                chat.session
                    .as_ref()
                    .map(|session| session.meta.display_name())
                    .unwrap_or_default(),
                chat.rename_input.text().to_string(),
                chat.rename_input.cursor(),
            )
        };
        let save_click = cx.listener(|view: &mut WorkspaceView, _: &ClickEvent, _window, cx| {
            view.submit_rename_dialog(cx);
        });
        let cancel_click = cx.listener(|view: &mut WorkspaceView, _: &ClickEvent, _window, cx| {
            view.cancel_rename_dialog(cx);
        });
        let shown = if input_text.is_empty() {
            "type a new session title…▌".to_string()
        } else {
            let mut text = input_text.clone();
            let cursor = input_cursor.min(text.len());
            text.insert(cursor, '▌');
            text
        };
        let heading = match &target {
            Some(id) => format!(
                "Rename saved session {}",
                id.chars().take(8).collect::<String>()
            ),
            None => format!("Rename active session \"{active_name}\""),
        };
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(div().text_sm().text_color(rgb(TEXT)).child(heading))
            .child(
                div()
                    .w_full()
                    .p_2()
                    .rounded_md()
                    .bg(rgb(CODE_BG))
                    .border_1()
                    .border_color(rgb(ACCENT_BORDER))
                    .text_color(rgb(TEXT))
                    .child(shown),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap_2()
                    .child(button("rename-save", "Save (Enter)", OK, save_click))
                    .child(button(
                        "rename-cancel",
                        "Cancel (Esc)",
                        SUBTLE,
                        cancel_click,
                    )),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(SUBTLE))
                    .child("Type the new title · Enter saves · Esc cancels"),
            )
    }

    fn render_fork_panel(&self, cx: &mut Context<Self>) -> Div {
        let (entries, selected) = {
            let chat = self.chat();
            (chat.fork_entries.clone(), chat.fork_selected)
        };
        let fork_click = cx.listener(|view: &mut WorkspaceView, _: &ClickEvent, _window, cx| {
            let entry = {
                let chat = view.chat();
                chat.fork_entries
                    .get(chat.fork_selected)
                    .map(|entry| entry.entry_index)
            };
            if let Some(entry) = entry {
                view.fork_session_at(entry, None, cx);
            }
        });
        let cancel_click = cx.listener(|view: &mut WorkspaceView, _: &ClickEvent, _window, cx| {
            view.close_panel(cx);
        });
        let mut panel = div().flex().flex_col().gap_2().child(
            div()
                .text_sm()
                .text_color(rgb(SUBTLE))
                .child("Choose a message to fork at. The fork includes entries up to this point."),
        );
        let mut list = div().flex().flex_col().gap_1();
        let entry_count = entries.len();
        for (index, entry) in entries.into_iter().enumerate() {
            let is_selected = index == selected;
            let select_click = cx.listener(
                move |view: &mut WorkspaceView, _: &ClickEvent, _window, cx| {
                    view.chat().fork_selected = index;
                    cx.notify();
                },
            );
            let role_color = match entry.role {
                "user" => ACCENT,
                "assistant" => OK,
                "tool" => WARN,
                "reasoning" => MAUVE,
                _ => SUBTLE,
            };
            list = list.child(
                div()
                    .id(format!("fork-row-{}", entry.entry_index))
                    .flex()
                    .flex_row()
                    .items_start()
                    .gap_2()
                    .p_2()
                    .rounded_md()
                    .bg(rgb(if is_selected { SURFACE_HI } else { SURFACE }))
                    .cursor_pointer()
                    .on_click(select_click)
                    .child(
                        div()
                            .w(px(52.))
                            .text_xs()
                            .text_color(rgb(SUBTLE))
                            .child(format!("#{}", entry.entry_index + 1)),
                    )
                    .child(
                        div()
                            .w(px(78.))
                            .text_xs()
                            .text_color(rgb(role_color))
                            .child(entry.role.to_uppercase()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .text_sm()
                            .text_color(rgb(TEXT))
                            .child(format!(
                                "{}{}",
                                if is_selected { "› " } else { "" },
                                entry.preview
                            )),
                    ),
            );
        }
        if entry_count == 0 {
            panel = panel.child(empty_hint("No session entries to fork from."));
        } else {
            panel = panel.child(list);
        }
        panel
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap_2()
                    .child(button(
                        "fork-selected",
                        "Fork at selected (Enter)",
                        OK,
                        fork_click,
                    ))
                    .child(button("fork-cancel", "Cancel (Esc)", SUBTLE, cancel_click)),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(SUBTLE))
                    .child("↑/↓ select · PageUp/PageDown jump · Enter fork · Esc close"),
            )
    }

    fn render_tasks_panel(&self, cx: &mut Context<Self>) -> Div {
        let (tasks, selected) = {
            let chat = self.chat();
            (chat.tasks.clone(), chat.tasks_selected)
        };
        let refresh_click = cx.listener(|view: &mut WorkspaceView, _: &ClickEvent, _window, cx| {
            view.refresh_tasks(cx);
        });
        let cancel_click = cx.listener(|view: &mut WorkspaceView, _: &ClickEvent, _window, cx| {
            view.cancel_selected_task(cx);
        });
        let clear_click = cx.listener(|view: &mut WorkspaceView, _: &ClickEvent, _window, cx| {
            view.clear_finished_tasks(cx);
        });
        let mut panel = div().flex().flex_col().gap_2().child(
            div()
                .flex()
                .flex_row()
                .gap_2()
                .child(button(
                    "tasks-refresh",
                    "Refresh (r)",
                    ACCENT,
                    refresh_click,
                ))
                .child(button(
                    "tasks-cancel",
                    "Cancel selected (x)",
                    ERROR,
                    cancel_click,
                ))
                .child(button(
                    "tasks-clear",
                    "Clear finished (c)",
                    SUBTLE,
                    clear_click,
                )),
        );
        if tasks.is_empty() {
            panel = panel.child(empty_hint("No background subagent tasks."));
        } else {
            let mut list = div().flex().flex_col().gap_1();
            for (index, task) in tasks.into_iter().enumerate() {
                let is_selected = index == selected;
                let select_click = cx.listener(
                    move |view: &mut WorkspaceView, _: &ClickEvent, _window, cx| {
                        view.chat().tasks_selected = index;
                        cx.notify();
                    },
                );
                let color = match task.status {
                    SubagentTaskStatus::Running => ACCENT,
                    SubagentTaskStatus::Completed => OK,
                    SubagentTaskStatus::Failed => ERROR,
                    SubagentTaskStatus::Cancelled => WARN,
                };
                let mut body = div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .flex_1()
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .gap_2()
                            .items_center()
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(color))
                                    .child(task.status.label().to_uppercase()),
                            )
                            .child(div().text_xs().text_color(rgb(SUBTLE)).child(format!(
                                        "{}{} · {:.1}s{}{}",
                                        if is_selected { "› " } else { "" },
                                        task.id,
                                        task.elapsed.as_secs_f64(),
                                        task.endpoint
                                            .as_ref()
                                            .map(|endpoint| format!(" · {endpoint}"))
                                            .unwrap_or_default(),
                                        task.model
                                            .as_ref()
                                            .map(|model| format!("/{model}"))
                                            .unwrap_or_default()
                                    ))),
                    )
                    .child(
                        div()
                            .text_sm()
                            .text_color(rgb(TEXT))
                            .child(truncate(&task.prompt, 240)),
                    );
                if let Some(error) = task.error {
                    body = body.child(div().text_xs().text_color(rgb(ERROR)).child(error));
                }
                if let Some(output) = task.output {
                    body = body.child(
                        div()
                            .text_xs()
                            .text_color(rgb(SUBTLE))
                            .child(truncate(&output, 240)),
                    );
                }
                list = list.child(
                    div()
                        .id(format!("task-row-{}", task.id))
                        .flex()
                        .flex_row()
                        .gap_2()
                        .p_2()
                        .rounded_md()
                        .bg(rgb(if is_selected { SURFACE_HI } else { SURFACE }))
                        .cursor_pointer()
                        .on_click(select_click)
                        .child(body),
                );
            }
            panel = panel.child(list);
        }
        panel.child(
            div()
                .text_xs()
                .text_color(rgb(SUBTLE))
                .child("↑/↓ select · Enter/x cancel running task · c clear finished · r refresh"),
        )
    }

    fn render_resources_panel(&self, cx: &mut Context<Self>) -> Div {
        let (tab, filter_text, filtering, mcp_loading, mcp_error, mcp_items, skills, selected) = {
            let chat = self.chat();
            (
                chat.resource_tab,
                chat.resource_filter.text().to_string(),
                chat.resource_filtering,
                chat.mcp_loading,
                chat.mcp_error.clone(),
                chat.filtered_mcp(),
                chat.filtered_skills(),
                chat.mcp_selected,
            )
        };
        let mcp_click = cx.listener(|view: &mut WorkspaceView, _: &ClickEvent, _window, cx| {
            view.open_resources(ResourceTab::Mcp, cx);
        });
        let skills_click = cx.listener(|view: &mut WorkspaceView, _: &ClickEvent, _window, cx| {
            view.open_resources(ResourceTab::Skills, cx);
        });
        let filter_click = cx.listener(|view: &mut WorkspaceView, _: &ClickEvent, _window, cx| {
            view.chat().resource_filtering = true;
            cx.notify();
        });
        let clear_click = cx.listener(|view: &mut WorkspaceView, _: &ClickEvent, _window, cx| {
            {
                let mut chat = view.chat();
                chat.resource_filter.clear();
                chat.mcp_selected = 0;
                chat.resource_filtering = false;
            }
            cx.notify();
        });
        let filter_box_click =
            cx.listener(|view: &mut WorkspaceView, _: &ClickEvent, _window, cx| {
                view.chat().resource_filtering = true;
                cx.notify();
            });
        let mut panel = div().flex().flex_col().gap_2().child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .child(button(
                    "resources-tab-mcp",
                    if tab == ResourceTab::Mcp {
                        "[MCP]"
                    } else {
                        "MCP"
                    },
                    if tab == ResourceTab::Mcp {
                        ACCENT
                    } else {
                        SUBTLE
                    },
                    mcp_click,
                ))
                .child(button(
                    "resources-tab-skills",
                    if tab == ResourceTab::Skills {
                        "[Skills]"
                    } else {
                        "Skills"
                    },
                    if tab == ResourceTab::Skills {
                        ACCENT
                    } else {
                        SUBTLE
                    },
                    skills_click,
                ))
                .child(button(
                    "resources-filter",
                    "Filter (/)",
                    ACCENT,
                    filter_click,
                ))
                .child(button(
                    "resources-clear-filter",
                    "Clear",
                    SUBTLE,
                    clear_click,
                )),
        );
        let filter_display = if filter_text.is_empty() {
            if filtering {
                "type to filter resources…▌".to_string()
            } else {
                "filter resources · press /".to_string()
            }
        } else if filtering {
            format!("{filter_text}▌")
        } else {
            format!("{filter_text} · press / to edit")
        };
        panel = panel.child(
            div()
                .id("resources-filter-box")
                .w_full()
                .px_2()
                .py_1()
                .rounded_md()
                .bg(rgb(CODE_BG))
                .border_1()
                .border_color(rgb(if filtering { ACCENT_BORDER } else { BORDER }))
                .text_sm()
                .text_color(rgb(if filter_text.is_empty() && !filtering {
                    SUBTLE
                } else {
                    TEXT
                }))
                .cursor_pointer()
                .on_click(filter_box_click)
                .child(filter_display),
        );
        match tab {
            ResourceTab::Mcp => {
                if mcp_loading {
                    panel = panel.child(empty_hint("Connecting to MCP servers…"));
                } else if let Some(error) = mcp_error {
                    panel = panel.child(
                        div()
                            .w_full()
                            .p_2()
                            .rounded_md()
                            .bg(rgb(SURFACE))
                            .text_sm()
                            .text_color(rgb(ERROR))
                            .child(error),
                    );
                } else if mcp_items.is_empty() {
                    panel = panel.child(empty_hint(
                        "No MCP tools configured. Add servers under [mcp] in config.",
                    ));
                } else {
                    let mut list = div().flex().flex_col().gap_1();
                    for (index, tool) in mcp_items.into_iter().enumerate() {
                        let is_selected = index == selected;
                        let qualified = tool.qualified_name.clone();
                        let enabled = tool.enabled;
                        let toggle_click = cx.listener(
                            move |view: &mut WorkspaceView, _: &ClickEvent, _window, cx| {
                                view.chat().mcp_selected = index;
                                view.toggle_mcp_tool(qualified.clone(), !enabled, cx);
                            },
                        );
                        list = list.child(
                            div()
                                .id(format!("mcp-row-{}", tool.qualified_name))
                                .flex()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .gap_2()
                                .p_2()
                                .rounded_md()
                                .bg(rgb(if is_selected { SURFACE_HI } else { SURFACE }))
                                .cursor_pointer()
                                .on_click(toggle_click)
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .gap_0p5()
                                        .flex_1()
                                        .child(
                                            div()
                                                .text_sm()
                                                .text_color(rgb(if tool.enabled {
                                                    TEXT
                                                } else {
                                                    SUBTLE
                                                }))
                                                .child(format!(
                                                    "{}{}",
                                                    if is_selected { "› " } else { "" },
                                                    tool.qualified_name
                                                )),
                                        )
                                        .child(div().text_xs().text_color(rgb(SUBTLE)).child(
                                            if tool.description.trim().is_empty() {
                                                format!("server: {}", tool.server)
                                            } else {
                                                format!("{} · {}", tool.server, tool.description)
                                            },
                                        )),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(rgb(if tool.enabled { OK } else { SUBTLE }))
                                        .child(if tool.enabled { "enabled" } else { "disabled" }),
                                ),
                        );
                    }
                    panel = panel.child(list);
                }
            }
            ResourceTab::Skills => {
                if skills.is_empty() {
                    panel = panel.child(empty_hint(
                        "No project skills discovered. Add .hilo/skills/<name>/SKILL.md.",
                    ));
                } else {
                    let mut list = div().flex().flex_col().gap_1();
                    for (index, (name, description)) in skills.into_iter().enumerate() {
                        let is_selected = index == selected;
                        let click = cx.listener(
                            move |view: &mut WorkspaceView, _: &ClickEvent, _window, cx| {
                                view.chat().mcp_selected = index;
                                view.activate_resource_row(cx);
                            },
                        );
                        list = list.child(
                            div()
                                .id(format!("skill-row-{name}"))
                                .flex()
                                .flex_col()
                                .gap_0p5()
                                .p_2()
                                .rounded_md()
                                .bg(rgb(if is_selected { SURFACE_HI } else { SURFACE }))
                                .cursor_pointer()
                                .on_click(click)
                                .child(div().text_sm().text_color(rgb(TEXT)).child(format!(
                                    "{}/skills {name}",
                                    if is_selected { "› " } else { "" }
                                )))
                                .child(div().text_xs().text_color(rgb(SUBTLE)).child(description)),
                        );
                    }
                    panel = panel.child(list);
                }
            }
        }
        panel.child(div().text_xs().text_color(rgb(SUBTLE)).child(
            "Tab switch catalog · ↑/↓ select · Enter/Space toggle MCP tool or insert skill · / filter",
        ))
    }

    fn render_git_panel(&self, cx: &mut Context<Self>) -> Div {
        let (status, diff) = {
            let chat = self.chat();
            (
                chat.git_status.clone(),
                chat.git_diff.clone().unwrap_or_default(),
            )
        };
        let mut panel = div().flex().flex_col().gap_3();
        match status {
            Some(status) => {
                panel = panel.child(
                    div()
                        .font_weight(gpui::FontWeight::BOLD)
                        .text_color(rgb(if status.dirty { WARN } else { OK }))
                        .child(format!("Working tree: {}", status.summary())),
                );
                if status.files.is_empty() {
                    panel = panel.child(empty_hint("No changed files."));
                } else {
                    let mut files = div().flex().flex_col().gap_1();
                    for file in status.files {
                        let path = file.path.clone();
                        let open_path = path.clone();
                        let on_open = cx.listener(
                            move |view: &mut WorkspaceView, _: &ClickEvent, _window, cx| {
                                view.open_in_editor_path(&open_path, None, cx);
                            },
                        );
                        files = files.child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap_2()
                                .child(
                                    div()
                                        .w(px(90.))
                                        .text_sm()
                                        .text_color(rgb(WARN))
                                        .child(file.label()),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .text_sm()
                                        .text_color(rgb(TEXT))
                                        .child(path.clone()),
                                )
                                .child(button(
                                    format!("git-open-{path}"),
                                    "Open ↗",
                                    ACCENT,
                                    on_open,
                                )),
                        );
                    }
                    panel = panel.child(files);
                }
                panel = panel.child(section_title("Diff"));
                if diff.trim().is_empty() {
                    panel = panel.child(empty_hint("No diff for tracked changes."));
                } else {
                    panel = panel.child(
                        div()
                            .w_full()
                            .p_2()
                            .rounded_md()
                            .bg(rgb(CODE_BG))
                            .font_family("Menlo")
                            .text_sm()
                            .text_color(rgb(TEXT))
                            .child(diff),
                    );
                }
            }
            None => {
                panel = panel.child(empty_hint("Not a Git repository (or git is unavailable)."));
            }
        }
        panel
    }

    fn render_status_panel(&self) -> Div {
        let (
            project,
            session_id,
            title,
            endpoint,
            model,
            context_window,
            usage,
            metrics,
            resource_sources,
            skills,
            show_reasoning,
            compacting,
        ) = {
            let chat = self.chat();
            let (session_id, title) = match &chat.session {
                Some(session) => (session.meta.id.clone(), session.meta.display_name()),
                None => ("—".into(), "—".into()),
            };
            (
                chat.project.clone(),
                session_id,
                title,
                chat.endpoint.clone(),
                chat.model.clone(),
                chat.context_window,
                chat.usage.clone(),
                chat.session_metrics.clone(),
                chat.resource_sources,
                chat.skill_names.clone(),
                chat.show_reasoning,
                chat.compacting,
            )
        };
        let usage_text = usage.map_or_else(
            || "no usage yet".into(),
            |usage| {
                format!(
                    "input {} / output {}",
                    usage
                        .input_tokens
                        .map_or_else(|| "?".into(), |value| value.to_string()),
                    usage
                        .output_tokens
                        .map_or_else(|| "?".into(), |value| value.to_string())
                )
            },
        );
        let rows = [
            (
                "Session",
                format!(
                    "{title} · {}",
                    session_id.chars().take(12).collect::<String>()
                ),
            ),
            ("Project", project),
            ("Endpoint", endpoint),
            ("Model", model),
            (
                "Context window",
                context_window.map_or_else(|| "unknown".into(), |window| window.to_string()),
            ),
            ("Latest request", usage_text),
            (
                "Completed turns",
                format!(
                    "{} turns · {} tool calls · {} total tokens · {:.1}s",
                    metrics.turns,
                    metrics.tool_calls,
                    metrics.total_tokens(),
                    metrics.elapsed_ms as f64 / 1000.0
                ),
            ),
            (
                "Resources",
                format!(
                    "{} instruction file(s) · {} skill(s){}",
                    resource_sources,
                    skills.len(),
                    if skills.is_empty() {
                        String::new()
                    } else {
                        format!(" ({})", skills.join(", "))
                    }
                ),
            ),
            (
                "Reasoning view",
                if show_reasoning { "visible" } else { "hidden" }.into(),
            ),
            (
                "Compaction",
                if compacting { "running" } else { "idle" }.into(),
            ),
        ];
        let mut panel = div().flex().flex_col().gap_1();
        for (label, value) in rows {
            panel = panel.child(
                div()
                    .flex()
                    .flex_row()
                    .gap_2()
                    .py_1()
                    .border_b_1()
                    .border_color(rgb(BORDER))
                    .child(
                        div()
                            .w(px(150.))
                            .text_sm()
                            .text_color(rgb(SUBTLE))
                            .child(label),
                    )
                    .child(div().flex_1().text_sm().text_color(rgb(TEXT)).child(value)),
            );
        }
        panel
    }

    fn render_approval(&self, info: ApprovalInfo, cx: &mut Context<Self>) -> Div {
        let allow = cx.listener(
            move |view: &mut WorkspaceView, _: &ClickEvent, _window, cx| {
                view.respond_approval(ApprovalDecision::Allow, cx);
            },
        );
        let always = cx.listener(
            move |view: &mut WorkspaceView, _: &ClickEvent, _window, cx| {
                view.respond_approval(ApprovalDecision::AlwaysAllow, cx);
            },
        );
        let always_persistent = cx.listener(
            move |view: &mut WorkspaceView, _: &ClickEvent, _window, cx| {
                view.respond_approval(ApprovalDecision::AlwaysAllowPersistent, cx);
            },
        );
        let reject = cx.listener(
            move |view: &mut WorkspaceView, _: &ClickEvent, _window, cx| {
                view.respond_approval(ApprovalDecision::Reject, cx);
            },
        );
        let mut card = div()
            .w_full()
            .max_w(px(720.))
            .p_4()
            .rounded_xl()
            .bg(rgb(SURFACE))
            .border_1()
            .border_color(rgb(BORDER_STRONG))
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_3()
                    .child(
                        div()
                            .size(px(28.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_full()
                            .bg(rgb(0x2a1f10))
                            .text_color(rgb(WARN))
                            .child("!"),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_0p5()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(rgb(TEXT))
                                    .child("Approval required"),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(SUBTLE))
                                    .child(format!("{} · risk {}", info.tool_name, info.risk)),
                            ),
                    ),
            )
            .child(
                div()
                    .text_sm()
                    .line_height(px(21.))
                    .text_color(rgb(MUTED))
                    .child(info.summary.clone()),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(SUBTLE))
                    .child(info.working_dir.clone()),
            );
        if let Some(detail) = info.ui_detail.clone() {
            card = card.child(
                div()
                    .w_full()
                    .p_3()
                    .rounded_lg()
                    .bg(rgb(CODE_BG))
                    .border_1()
                    .border_color(rgb(BORDER))
                    .text_sm()
                    .line_height(px(21.))
                    .text_color(rgb(TEXT))
                    .child(detail),
            );
        }
        card = card.child(
            div()
                .w_full()
                .p_3()
                .rounded_lg()
                .bg(rgb(CODE_BG))
                .border_1()
                .border_color(rgb(BORDER))
                .font_family("Menlo")
                .text_xs()
                .line_height(px(18.))
                .text_color(rgb(SUBTLE))
                .child(info.arguments.clone()),
        );
        if let Some((path, line)) = approval_open_target(&info) {
            let open_path = path.clone();
            let on_open = cx.listener(
                move |view: &mut WorkspaceView, _: &ClickEvent, _window, cx| {
                    view.open_in_editor_path(&open_path, line, cx);
                },
            );
            card = card.child(div().flex().flex_row().justify_end().child(ghost_button(
                format!("approval-open-{path}"),
                format!("↗ Open {path} in editor"),
                on_open,
            )));
        }
        div()
            .w_full()
            .flex()
            .justify_center()
            .px_4()
            .pb_3()
            .pt_1()
            .bg(rgb(BG))
            .child(
                card.child(
                    div()
                        .flex()
                        .flex_row()
                        .flex_wrap()
                        .justify_end()
                        .items_center()
                        .gap_2()
                        .child(button("reject", "Reject (n)", SUBTLE, reject))
                        .child(button(
                            "approve-persistent",
                            "Always allow & save (p)",
                            WARN,
                            always_persistent,
                        ))
                        .child(button("approve-always", "Always allow (a)", OK, always))
                        .child(button("approve-once", "Allow once (y)", ACCENT, allow)),
                ),
            )
    }

    fn render_question(&self, request: &QuestionRequest, cx: &mut Context<Self>) -> Div {
        let skip = cx.listener(
            move |view: &mut WorkspaceView, _: &ClickEvent, _window, cx| {
                view.dismiss_question(cx);
            },
        );
        let submit = cx.listener(
            move |view: &mut WorkspaceView, _: &ClickEvent, _window, cx| {
                view.submit_question(cx);
            },
        );

        let mut modal = div()
            .w_full()
            .max_w(px(720.))
            .p_4()
            .rounded_xl()
            .bg(rgb(SURFACE))
            .border_1()
            .border_color(rgb(BORDER_STRONG))
            .flex()
            .flex_col()
            .gap_4()
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_3()
                    .child(
                        div()
                            .size(px(28.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_full()
                            .bg(rgb(ACCENT_SOFT))
                            .text_color(rgb(ACCENT_TEXT))
                            .child("?"),
                    )
                    .child(
                        div()
                            .text_sm()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(rgb(TEXT))
                            .child("Hilo has a question"),
                    ),
            );

        if request.questions.is_empty() {
            modal = modal.child(div().text_sm().text_color(rgb(MUTED)).child("Question"));
        }

        for (q_index, question) in request.questions.iter().enumerate() {
            let mut block = div().flex().flex_col().gap_2().child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(rgb(SUBTLE))
                            .child(question.header.clone().to_uppercase()),
                    )
                    .child(
                        div()
                            .text_base()
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .line_height(px(22.))
                            .text_color(rgb(TEXT))
                            .child(question.question.clone()),
                    ),
            );
            for (option_index, option) in question.options.iter().enumerate() {
                let label = option.label.clone();
                let checked = self
                    .question_selected
                    .get(q_index)
                    .is_some_and(|selected| selected.iter().any(|item| item == &label));
                let click_label = label.clone();
                let multi = question.multi_select;
                let on_click = cx.listener(
                    move |view: &mut WorkspaceView, _: &ClickEvent, _window, cx| {
                        view.toggle_question_option(q_index, click_label.clone(), multi, cx);
                    },
                );
                let mut label_col = div().flex().flex_col().gap_0p5().flex_1().child(
                    div()
                        .text_sm()
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(rgb(TEXT))
                        .child(option.label.clone()),
                );
                if let Some(description) = &option.description {
                    label_col = label_col.child(
                        div()
                            .text_xs()
                            .line_height(px(17.))
                            .text_color(rgb(SUBTLE))
                            .child(description.clone()),
                    );
                }
                let row = div()
                    .id(format!("question-{q_index}-option-{option_index}"))
                    .w_full()
                    .px_3()
                    .py_2()
                    .rounded_lg()
                    .border_1()
                    .border_color(rgb(if checked { ACCENT_BORDER } else { BORDER }))
                    .bg(rgb(if checked { ACCENT_SOFT } else { CODE_BG }))
                    .cursor_pointer()
                    .hover(move |style| {
                        style
                            .bg(rgb(if checked { ACCENT_SOFT } else { SURFACE_HI }))
                            .border_color(rgb(if checked {
                                ACCENT_BORDER
                            } else {
                                BORDER_STRONG
                            }))
                    })
                    .on_click(on_click)
                    .flex()
                    .flex_row()
                    .items_start()
                    .gap_3()
                    .child(
                        div()
                            .text_sm()
                            .text_color(rgb(if checked { ACCENT_TEXT } else { SUBTLE }))
                            .child(if checked { "●" } else { "○" }),
                    )
                    .child(label_col);
                block = block.child(row);
            }
            if question.allow_custom {
                let editing = self.question_editing == Some(q_index);
                let custom = self
                    .question_custom
                    .get(q_index)
                    .map(String::as_str)
                    .unwrap_or_default();
                let label = if editing {
                    format!("{custom}▌")
                } else if custom.trim().is_empty() {
                    "Custom answer…".to_string()
                } else {
                    custom.to_string()
                };
                let on_custom = cx.listener(
                    move |view: &mut WorkspaceView, _: &ClickEvent, _window, cx| {
                        view.question_editing = Some(q_index);
                        cx.notify();
                    },
                );
                block = block.child(
                    div()
                        .id(format!("question-{q_index}-custom"))
                        .w_full()
                        .px_3()
                        .py_2()
                        .rounded_lg()
                        .border_1()
                        .border_color(rgb(if editing { ACCENT_BORDER } else { BORDER }))
                        .bg(rgb(if editing { ACCENT_SOFT } else { CODE_BG }))
                        .text_sm()
                        .text_color(rgb(if custom.trim().is_empty() && !editing {
                            SUBTLE
                        } else {
                            TEXT
                        }))
                        .cursor_pointer()
                        .on_click(on_custom)
                        .child(label),
                );
            }
            modal = modal.child(block);
        }

        let content = modal.child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap_3()
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(SUBTLE))
                        .child("Select an option, then Submit · Esc skips"),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .gap_2()
                        .child(button("question-skip", "Skip", SUBTLE, skip))
                        .child(primary_button("question-submit", "Submit", submit)),
                ),
        );
        div()
            .w_full()
            .flex()
            .justify_center()
            .px_4()
            .pb_3()
            .pt_1()
            .bg(rgb(BG))
            .child(content)
    }
}

fn hydrate_chat(core: &CoreApp, chat: &mut ChatState) {
    chat.project = core.project_dir.display().to_string();
    chat.endpoints = core.endpoints();
    chat.sessions = core.sessions().unwrap_or_default();
    let endpoint = chat
        .session
        .as_ref()
        .map(|session| session.meta.endpoint.clone())
        .unwrap_or_else(|| chat.endpoint.clone());
    let settings = core.settings(&endpoint);
    chat.show_reasoning = settings.show_reasoning;
    let resources = core.resources();
    chat.resource_sources = resources.sources.len();
    let skills = resources
        .skills
        .iter()
        .map(|skill| (skill.name.clone(), skill.description.clone()))
        .collect::<Vec<_>>();
    chat.skill_names = skills.iter().map(|(name, _)| name.clone()).collect();
    chat.skills = skills;
    chat.project_files = hilo_core::project::list_files(&core.project_dir);
    chat.project_branch = hilo_core::project::ProjectInfo::detect(&core.project_dir).git_branch;
    chat.permission_grants = core.permission_grant_list();
    chat.persistent_rules = core.persistent_permission_list();
    chat.git_status = core.git_status();
    chat.sync_session_meta();
    chat.context_window = chat
        .endpoints
        .iter()
        .find(|item| item.name == chat.endpoint)
        .and_then(|summary| summary.context_window);
}

impl WorkspaceView {
    fn settings_panel_data(&self) -> SettingsPanelData {
        let chat = self.chat();
        SettingsPanelData {
            draft: chat.settings_draft.clone(),
            selected: chat.settings_selected,
            editing: chat
                .settings_editing
                .as_ref()
                .map(|input| (input.text().to_string(), input.cursor())),
            status: chat.settings_status.clone(),
        }
    }

    fn models_panel_data(&self) -> ModelsPanelData {
        let chat = self.chat();
        ModelsPanelData {
            endpoints: chat.endpoints.clone(),
            active_endpoint: chat.endpoint.clone(),
            active_model: chat.model.clone(),
            models: chat.filtered_models(),
            models_endpoint: chat.models_endpoint.clone(),
            loading: chat.models_loading,
            error: chat.models_error.clone(),
            selected: chat.model_selected,
            filtering: chat.models_filtering,
            filter_text: chat.models_filter.text().to_string(),
        }
    }

    fn permissions_panel_data(&self) -> PermissionsPanelData {
        let chat = self.chat();
        PermissionsPanelData {
            grants: chat.permission_grants.clone(),
            rules: chat.persistent_rules.clone(),
            settings: chat.permission_settings.clone(),
            selected: chat.permission_selected,
            status: chat.permission_status.clone(),
        }
    }

    fn desktop_panel_data(&self) -> DesktopPanelData {
        DesktopPanelData {
            snapshot: self.chat().desktop.clone(),
        }
    }

    fn find_panel_data(&self) -> FindPanelData {
        let chat = self.chat();
        let entries: Vec<SearchEntry> = chat
            .transcript
            .entries()
            .iter()
            .enumerate()
            .map(|(index, entry)| {
                let (role, text) = match entry {
                    Entry::User { text } => ("user", text.clone()),
                    Entry::Assistant { text, .. } => ("assistant", text.clone()),
                    Entry::Reasoning { text, .. } => ("reasoning", text.clone()),
                    Entry::Tool {
                        name, args, detail, ..
                    } => (
                        "tool",
                        format!(
                            "{name} {args}{}",
                            detail
                                .as_ref()
                                .map(|detail| format!("\n{detail}"))
                                .unwrap_or_default()
                        ),
                    ),
                    Entry::Notice { text } => ("notice", text.clone()),
                };
                SearchEntry { index, role, text }
            })
            .collect();
        let query = chat.find_input.text().to_string();
        let matches: Vec<FindMatch> = hilo_search::model::find_matches(&entries, &query);
        FindPanelData {
            query,
            cursor: chat.find_input.cursor(),
            matches,
            selected: None,
        }
    }
}

impl SettingsHost for WorkspaceView {
    fn settings_action(&mut self, action: SettingsAction, cx: &mut Context<Self>) {
        match action {
            SettingsAction::SaveSettings => self.save_settings_draft(cx),
            SettingsAction::ClosePanel => self.close_panel(cx),
            SettingsAction::SelectSetting(index) => {
                {
                    let mut chat = self.chat();
                    if chat.settings_editing.is_some() && chat.settings_selected != index {
                        return;
                    }
                    chat.settings_selected = index;
                    chat.settings_status = None;
                }
                self.apply_setting_value(false, cx);
            }
            SettingsAction::SwitchEndpoint(name) => self.switch_endpoint(name, cx),
            SettingsAction::SelectModel(model) => self.select_model(model, cx),
            SettingsAction::StartModelFilter => {
                self.chat().models_filtering = true;
                cx.notify();
            }
            SettingsAction::ClearModelFilter => {
                {
                    let mut chat = self.chat();
                    chat.models_filter.clear();
                    chat.model_selected = 0;
                    chat.models_filtering = false;
                }
                cx.notify();
            }
            SettingsAction::SelectPermissionRow(row) => {
                self.chat().permission_selected = row;
                cx.notify();
            }
            SettingsAction::TogglePolicy(index) => {
                self.chat().permission_selected = index;
                self.toggle_permission_policy(index, cx);
            }
            SettingsAction::RevokeGrant { tool, risk } => {
                self.revoke_grant(tool, risk, cx);
                self.chat().clamp_selections();
                cx.notify();
            }
            SettingsAction::RevokeRule { tool, risk } => {
                self.revoke_rule(tool, risk, cx);
                self.chat().clamp_selections();
                cx.notify();
            }
            SettingsAction::ClearGrants => self.clear_grants(cx),
            SettingsAction::ClearRules => self.clear_rules(cx),
            SettingsAction::DesktopRefresh => {
                {
                    let mut chat = self.chat();
                    chat.desktop.loading = true;
                    chat.desktop.error = None;
                    chat.desktop.notice = None;
                }
                self.load_desktop(None);
                cx.notify();
            }
            SettingsAction::DesktopRequestPermissions => {
                self.request_desktop_permissions(cx);
            }
            SettingsAction::DesktopOpenSettings(permission) => {
                self.open_desktop_permission_settings(permission, cx);
            }
            SettingsAction::DesktopObserve(id) => self.observe_desktop_window(id, cx),
        }
    }
}

impl Render for WorkspaceView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (entries, running, status, approval, question, show_reasoning, panel) = {
            let chat = self.chat();
            (
                chat.transcript.entries().to_vec(),
                chat.running,
                chat.status.clone(),
                chat.approval.clone(),
                chat.question.clone(),
                chat.show_reasoning,
                chat.panel,
            )
        };
        let _ = status;
        if let Some(request) = &question {
            self.sync_question_state(request);
        }
        let composer_text = self.composer.text().to_string();
        let composer_cursor = self.composer.cursor();
        let focus_handle = self.focus_handle.clone();

        let transcript_body =
            if entries.is_empty() {
                div()
                    .w_full()
                    .max_w(px(760.))
                    .px_5()
                    .pt(px(96.))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_3()
                    .child(
                        div()
                            .size(px(44.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_xl()
                            .bg(rgb(ACCENT_SOFT))
                            .border_1()
                            .border_color(rgb(ACCENT_BORDER))
                            .text_lg()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(rgb(ACCENT_TEXT))
                            .child("H"),
                    )
                    .child(
                        div()
                            .text_lg()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(rgb(TEXT))
                            .child("What should we build?"),
                    )
                    .child(div().text_sm().text_color(rgb(SUBTLE)).child(
                        "Ask Hilo to inspect the repository, explain code, or make a change.",
                    ))
            } else {
                div()
                    .w_full()
                    .max_w(px(760.))
                    .px_5()
                    .py_5()
                    .flex()
                    .flex_col()
                    .gap_5()
                    .children(
                        entries
                            .iter()
                            .map(|entry| self.render_entry(entry, show_reasoning, cx)),
                    )
            };

        let transcript = div()
            .id("transcript")
            .flex_1()
            .min_h(px(0.))
            .overflow_y_scroll()
            .track_scroll(&self.scroll_handle)
            .child(
                div()
                    .w_full()
                    .flex()
                    .justify_center()
                    .child(transcript_body),
            );

        let mut main = div()
            .flex_1()
            .min_w(px(0.))
            .h_full()
            .flex()
            .flex_col()
            .bg(rgb(BG))
            .text_color(rgb(TEXT))
            .child(self.render_header(cx))
            .child(transcript);

        if approval.is_none() && question.is_none() {
            main = main.child(self.render_composer(composer_text, composer_cursor, running, cx));
        }
        if let Some(approval) = approval {
            main = main.child(self.render_approval(approval, cx));
        }
        if let Some(question) = &question {
            main = main.child(self.render_question(question, cx));
        }
        main = main.child(self.render_status_bar());

        let mut root = div()
            .relative()
            .size_full()
            .flex()
            .flex_row()
            .bg(rgb(BG))
            .text_color(rgb(TEXT))
            .key_context("WorkspaceView")
            .track_focus(&focus_handle)
            .on_key_down(cx.listener(
                |view: &mut WorkspaceView, event: &KeyDownEvent, _window, cx| {
                    view.handle_key(event, cx);
                },
            ));
        if self.chat().sidebar_open {
            root = root.child(self.render_sidebar(cx));
        }
        root = root.child(main);
        if panel != Panel::None {
            root = root.child(self.render_panel(cx));
        }
        root
    }
}

impl WorkspaceView {
    fn current_suggestions(&self) -> Vec<Suggestion> {
        let chat = self.chat();
        let command_specs: Vec<CommandSuggestionSpec> = commands::COMMANDS
            .iter()
            .map(|spec| CommandSuggestionSpec {
                usage: spec.usage,
                description: spec.description,
            })
            .collect();
        suggestions::suggestions(
            self.composer.text(),
            self.composer.cursor(),
            &chat.project_files,
            &command_specs,
        )
    }

    fn apply_suggestion(&mut self, suggestion: Suggestion, submit: bool, cx: &mut Context<Self>) {
        self.composer
            .replace_before_cursor(suggestion.replace_chars, &suggestion.completion);
        self.suggestion_selected = 0;
        self.suggestion_dismissed = true;
        if submit {
            self.submit(cx);
        } else {
            cx.notify();
        }
    }

    fn handle_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        if self.input_blocked {
            return;
        }
        let keystroke = &event.keystroke;
        let normalized = keystroke.key.to_ascii_lowercase();
        let key = normalized.as_str();
        let (has_approval, has_question, panel) = {
            let chat = self.chat();
            (chat.approval.is_some(), chat.question.is_some(), chat.panel)
        };

        if has_approval {
            match key {
                "escape" | "n" => self.respond_approval(ApprovalDecision::Reject, cx),
                "enter" | "y" => self.respond_approval(ApprovalDecision::Allow, cx),
                "a" => self.respond_approval(ApprovalDecision::AlwaysAllow, cx),
                "p" => self.respond_approval(ApprovalDecision::AlwaysAllowPersistent, cx),
                _ => {}
            }
            return;
        }
        if has_question {
            if let Some(index) = self.question_editing {
                if keystroke.modifiers.platform || keystroke.modifiers.control {
                    return;
                }
                match key {
                    "escape" | "enter" => {
                        self.question_editing = None;
                        cx.notify();
                    }
                    "backspace" => {
                        if let Some(text) = self.question_custom.get_mut(index) {
                            text.pop();
                        }
                        cx.notify();
                    }
                    _ => {
                        if let Some(ch) = printable_char(keystroke) {
                            if let Some(text) = self.question_custom.get_mut(index) {
                                text.push_str(ch);
                            }
                            cx.notify();
                        }
                    }
                }
                return;
            }
            match key {
                "escape" => self.dismiss_question(cx),
                "enter" => self.submit_question(cx),
                _ => {}
            }
            return;
        }

        let command_mod = keystroke.modifiers.platform || keystroke.modifiers.control;
        if command_mod {
            if panel != Panel::None && (key == "u" || (panel == Panel::Settings && key == "s")) {
                self.handle_panel_key(key, keystroke, cx);
                return;
            }
            match key {
                "k" | "p" => {
                    let open = self.chat().panel == Panel::Help;
                    if open {
                        self.chat().close_panel();
                    } else {
                        self.chat().open_panel(Panel::Help);
                    }
                    cx.notify();
                }
                "b" => {
                    let mut chat = self.chat();
                    chat.sidebar_open = !chat.sidebar_open;
                    drop(chat);
                    cx.notify();
                }
                "r" => {
                    let mut chat = self.chat();
                    chat.show_reasoning = !chat.show_reasoning;
                    drop(chat);
                    cx.notify();
                }
                "f" => {
                    let mut chat = self.chat();
                    chat.find_input.clear();
                    chat.open_panel(Panel::Find);
                    drop(chat);
                    cx.notify();
                }
                "1" if keystroke.modifiers.shift => self.open_sessions(None, cx),
                "2" if keystroke.modifiers.shift => self.open_models(None, cx),
                "3" if keystroke.modifiers.shift => self.open_git(cx),
                "4" if keystroke.modifiers.shift => {
                    self.refresh_permissions();
                    let mut chat = self.chat();
                    chat.permission_status = None;
                    chat.open_panel(Panel::Permissions);
                    drop(chat);
                    cx.notify();
                }
                "5" if keystroke.modifiers.shift => self.open_desktop(cx),
                "6" if keystroke.modifiers.shift => {
                    self.refresh_permissions();
                    self.chat().open_panel(Panel::Status);
                    cx.notify();
                }
                "7" if keystroke.modifiers.shift => {
                    self.chat().open_panel(Panel::Help);
                    cx.notify();
                }
                "8" if keystroke.modifiers.shift => self.open_tasks(cx),
                "9" if keystroke.modifiers.shift => self.open_settings(cx),
                "," => self.open_settings(cx),
                _ => {}
            }
            return;
        }

        if panel != Panel::None {
            self.handle_panel_key(key, keystroke, cx);
            return;
        }

        // Composer suggestion popup (slash commands and @file mentions).
        let suggestions = if self.suggestion_dismissed {
            Vec::new()
        } else {
            self.current_suggestions()
        };
        if !suggestions.is_empty() {
            match key {
                "up" => {
                    self.suggestion_selected = self
                        .suggestion_selected
                        .saturating_sub(1)
                        .min(suggestions.len().saturating_sub(1));
                    cx.notify();
                    return;
                }
                "down" => {
                    self.suggestion_selected =
                        (self.suggestion_selected + 1).min(suggestions.len().saturating_sub(1));
                    cx.notify();
                    return;
                }
                "tab" => {
                    if let Some(suggestion) = suggestions
                        .get(self.suggestion_selected.min(suggestions.len() - 1))
                        .cloned()
                    {
                        self.apply_suggestion(suggestion, false, cx);
                    }
                    return;
                }
                "escape" => {
                    self.suggestion_dismissed = true;
                    cx.notify();
                    return;
                }
                "enter" if !keystroke.modifiers.alt && !keystroke.modifiers.shift => {
                    if let Some(suggestion) = suggestions
                        .get(self.suggestion_selected.min(suggestions.len() - 1))
                        .cloned()
                    {
                        let submit = suggestion.kind == SuggestionKind::Command;
                        self.apply_suggestion(suggestion, submit, cx);
                    }
                    return;
                }
                _ => {}
            }
        }

        if key == "enter" {
            if keystroke.modifiers.alt || keystroke.modifiers.shift {
                if self.chat().running {
                    let prompt = self.composer.text().trim().to_string();
                    if !prompt.is_empty() {
                        if let Some(command) = commands::parse(&prompt) {
                            self.composer.clear();
                            self.chat().history_index = None;
                            self.execute_command(command, cx);
                            return;
                        }
                        self.composer.clear();
                        self.chat().queue_followup(prompt);
                        cx.notify();
                    }
                } else {
                    self.composer.insert_str("\n");
                    cx.notify();
                }
                return;
            }
            self.submit(cx);
            return;
        }
        if keystroke.modifiers.alt {
            if key == "backspace" || key == "delete" {
                self.composer.delete_word_before_cursor();
                self.suggestion_dismissed = false;
                cx.notify();
            }
            return;
        }
        match key {
            "escape" => {
                if self.chat().running {
                    self.cancel_turn(cx);
                }
            }
            "up" | "down" => {
                let draft = self.composer.text().to_string();
                let next = {
                    let mut chat = self.chat();
                    if key == "up" {
                        chat.history_previous(&draft)
                    } else {
                        chat.history_next()
                    }
                };
                if let Some(text) = next {
                    self.composer.set_text(text);
                    self.suggestion_dismissed = true;
                    cx.notify();
                }
            }
            "backspace" if command_mod => {
                self.composer.delete_word_before_cursor();
                self.suggestion_dismissed = false;
                cx.notify();
            }
            "u" if command_mod => {
                self.composer.clear();
                self.suggestion_dismissed = false;
                cx.notify();
            }
            "backspace" => {
                self.composer.press(SpecialKey::Backspace);
                self.suggestion_selected = 0;
                self.suggestion_dismissed = false;
                cx.notify();
            }
            "delete" => {
                self.composer.press(SpecialKey::Delete);
                self.suggestion_dismissed = false;
                cx.notify();
            }
            "left" => {
                self.composer.press(SpecialKey::Left);
                cx.notify();
            }
            "right" => {
                self.composer.press(SpecialKey::Right);
                cx.notify();
            }
            "home" => {
                self.composer.press(SpecialKey::Home);
                cx.notify();
            }
            "end" => {
                self.composer.press(SpecialKey::End);
                cx.notify();
            }
            "pageup" => self.scroll_transcript(false, cx),
            "pagedown" => self.scroll_transcript(true, cx),
            "tab" => {}
            _ => {
                if let Some(ch) = printable_char(keystroke) {
                    self.composer.insert_str(ch);
                    self.chat().history_index = None;
                    self.suggestion_selected = 0;
                    self.suggestion_dismissed = false;
                    cx.notify();
                }
            }
        }
    }

    fn handle_panel_key(&mut self, key: &str, keystroke: &gpui::Keystroke, cx: &mut Context<Self>) {
        let panel = self.chat().panel;
        let command_mod = keystroke.modifiers.platform || keystroke.modifiers.control;
        match panel {
            Panel::None => {}
            Panel::Find => {
                if key == "escape" {
                    self.close_panel(cx);
                } else {
                    let mut chat = self.chat();
                    if apply_text_key(&mut chat.find_input, key, keystroke) {
                        cx.notify();
                    }
                }
            }
            Panel::Rename => match key {
                "escape" => {
                    self.chat().rename_target = None;
                    self.close_panel(cx);
                }
                "enter" => self.submit_rename_dialog(cx),
                _ => {
                    let mut chat = self.chat();
                    if apply_text_key(&mut chat.rename_input, key, keystroke) {
                        cx.notify();
                    }
                }
            },
            Panel::Sessions => {
                let pending_delete = self.chat().session_delete_confirm.clone();
                if let Some(id) = pending_delete {
                    match key {
                        "y" | "enter" if !command_mod => {
                            self.chat().session_delete_confirm = None;
                            self.delete_session(&id, cx);
                            self.chat().panel = Panel::Sessions;
                            cx.notify();
                        }
                        "escape" | "n" => {
                            self.chat().session_delete_confirm = None;
                            cx.notify();
                        }
                        _ => {}
                    }
                    return;
                }
                if self.chat().session_filtering {
                    match key {
                        "escape" | "enter" => {
                            let mut chat = self.chat();
                            chat.session_filtering = false;
                            chat.clamp_selections();
                            drop(chat);
                            cx.notify();
                        }
                        "up" => {
                            let mut chat = self.chat();
                            chat.session_selected = chat.session_selected.saturating_sub(1);
                            drop(chat);
                            cx.notify();
                        }
                        "down" => {
                            let mut chat = self.chat();
                            let count = chat.filtered_sessions().len();
                            chat.session_selected =
                                (chat.session_selected + 1).min(count.saturating_sub(1));
                            drop(chat);
                            cx.notify();
                        }
                        _ => {
                            let mut chat = self.chat();
                            if apply_text_key(&mut chat.session_filter, key, keystroke) {
                                chat.session_selected = 0;
                                cx.notify();
                            }
                        }
                    }
                    return;
                }
                match key {
                    "escape" => self.close_panel(cx),
                    "/" | "f" => {
                        self.chat().session_filtering = true;
                        cx.notify();
                    }
                    "up" => self.move_list_selection(Panel::Sessions, -1, cx),
                    "down" => self.move_list_selection(Panel::Sessions, 1, cx),
                    "home" => self.set_list_selection(Panel::Sessions, 0, cx),
                    "end" => {
                        let count = self.chat().filtered_sessions().len();
                        self.set_list_selection(Panel::Sessions, count.saturating_sub(1), cx)
                    }
                    "pageup" => self.move_list_selection(Panel::Sessions, -8, cx),
                    "pagedown" => self.move_list_selection(Panel::Sessions, 8, cx),
                    "d" | "delete" => {
                        let id = {
                            let chat = self.chat();
                            chat.filtered_sessions()
                                .get(chat.session_selected)
                                .map(|meta| meta.id.clone())
                        };
                        if let Some(id) = id {
                            self.request_delete_session(&id, cx);
                        }
                    }
                    "r" => {
                        let meta = {
                            let chat = self.chat();
                            chat.filtered_sessions().get(chat.session_selected).cloned()
                        };
                        if let Some(meta) = meta {
                            self.open_rename_dialog(Some(meta.id.clone()), meta.title.clone(), cx);
                        }
                    }
                    "enter" => {
                        let id = {
                            let chat = self.chat();
                            chat.filtered_sessions()
                                .get(chat.session_selected)
                                .map(|meta| meta.id.clone())
                        };
                        if let Some(id) = id {
                            self.open_session(&id, cx);
                        }
                    }
                    "u" if command_mod => {
                        let mut chat = self.chat();
                        chat.session_filter.clear();
                        chat.session_selected = 0;
                        drop(chat);
                        cx.notify();
                    }
                    _ => {}
                }
            }
            Panel::Models => {
                if self.chat().models_filtering {
                    match key {
                        "escape" | "enter" => {
                            let mut chat = self.chat();
                            chat.models_filtering = false;
                            chat.clamp_selections();
                            drop(chat);
                            cx.notify();
                        }
                        "up" => self.move_list_selection(Panel::Models, -1, cx),
                        "down" => self.move_list_selection(Panel::Models, 1, cx),
                        _ => {
                            let mut chat = self.chat();
                            if apply_text_key(&mut chat.models_filter, key, keystroke) {
                                chat.model_selected = 0;
                                cx.notify();
                            }
                        }
                    }
                    return;
                }
                match key {
                    "escape" => self.close_panel(cx),
                    "/" | "f" => {
                        self.chat().models_filtering = true;
                        cx.notify();
                    }
                    "up" => self.move_list_selection(Panel::Models, -1, cx),
                    "down" => self.move_list_selection(Panel::Models, 1, cx),
                    "home" => self.set_list_selection(Panel::Models, 0, cx),
                    "end" => {
                        let count = self.chat().filtered_models().len();
                        self.set_list_selection(Panel::Models, count.saturating_sub(1), cx)
                    }
                    "enter" => {
                        let model = {
                            let chat = self.chat();
                            chat.filtered_models().get(chat.model_selected).cloned()
                        };
                        if let Some(model) = model {
                            self.select_model(model, cx);
                        }
                    }
                    "u" if command_mod => {
                        let mut chat = self.chat();
                        chat.models_filter.clear();
                        chat.model_selected = 0;
                        drop(chat);
                        cx.notify();
                    }
                    _ => {}
                }
            }
            Panel::Permissions => {
                let row_count = self.chat().permission_row_count();
                match key {
                    "escape" => self.close_panel(cx),
                    "up" => {
                        let mut chat = self.chat();
                        chat.permission_selected = chat.permission_selected.saturating_sub(1);
                        drop(chat);
                        cx.notify();
                    }
                    "down" => {
                        let mut chat = self.chat();
                        chat.permission_selected =
                            (chat.permission_selected + 1).min(row_count.saturating_sub(1));
                        drop(chat);
                        cx.notify();
                    }
                    "home" => {
                        self.chat().permission_selected = 0;
                        cx.notify();
                    }
                    "end" => {
                        self.chat().permission_selected = row_count.saturating_sub(1);
                        cx.notify();
                    }
                    "enter" | " " => self.activate_permission_row(cx),
                    "x" | "delete" => self.revoke_permission_row(cx),
                    "c" if keystroke.modifiers.shift => self.clear_rules(cx),
                    "c" => self.clear_grants(cx),
                    _ => {}
                }
            }
            Panel::Fork => match key {
                "escape" => self.close_panel(cx),
                "up" => self.move_list_selection(Panel::Fork, -1, cx),
                "down" => self.move_list_selection(Panel::Fork, 1, cx),
                "pageup" => self.move_list_selection(Panel::Fork, -7, cx),
                "pagedown" => self.move_list_selection(Panel::Fork, 7, cx),
                "enter" => {
                    let entry = {
                        let chat = self.chat();
                        chat.fork_entries
                            .get(chat.fork_selected)
                            .map(|entry| entry.entry_index)
                    };
                    if let Some(entry) = entry {
                        self.fork_session_at(entry, None, cx);
                    }
                }
                _ => {}
            },
            Panel::Tasks => match key {
                "escape" => self.close_panel(cx),
                "up" => self.move_list_selection(Panel::Tasks, -1, cx),
                "down" => self.move_list_selection(Panel::Tasks, 1, cx),
                "enter" | "delete" | "x" => self.cancel_selected_task(cx),
                "c" => self.clear_finished_tasks(cx),
                "r" => self.refresh_tasks(cx),
                _ => {}
            },
            Panel::Resources => {
                if self.chat().resource_filtering {
                    match key {
                        "escape" | "enter" => {
                            let mut chat = self.chat();
                            chat.resource_filtering = false;
                            chat.clamp_selections();
                            drop(chat);
                            cx.notify();
                        }
                        "up" => self.move_list_selection(Panel::Resources, -1, cx),
                        "down" => self.move_list_selection(Panel::Resources, 1, cx),
                        _ => {
                            let mut chat = self.chat();
                            if apply_text_key(&mut chat.resource_filter, key, keystroke) {
                                chat.mcp_selected = 0;
                                cx.notify();
                            }
                        }
                    }
                    return;
                }
                match key {
                    "escape" => self.close_panel(cx),
                    "tab" => {
                        let next = {
                            let mut chat = self.chat();
                            chat.resource_tab = match chat.resource_tab {
                                ResourceTab::Mcp => ResourceTab::Skills,
                                ResourceTab::Skills => ResourceTab::Mcp,
                            };
                            chat.resource_filter.clear();
                            chat.mcp_selected = 0;
                            chat.resource_tab
                        };
                        if next == ResourceTab::Mcp && self.chat().mcp_items.is_empty() {
                            self.load_mcp_catalog(cx);
                        } else {
                            cx.notify();
                        }
                    }
                    "/" | "f" => {
                        self.chat().resource_filtering = true;
                        cx.notify();
                    }
                    "up" => self.move_list_selection(Panel::Resources, -1, cx),
                    "down" => self.move_list_selection(Panel::Resources, 1, cx),
                    "enter" | " " => self.activate_resource_row(cx),
                    "u" if command_mod => {
                        let mut chat = self.chat();
                        chat.resource_filter.clear();
                        chat.mcp_selected = 0;
                        drop(chat);
                        cx.notify();
                    }
                    _ => {}
                }
            }
            Panel::Settings => {
                if self.chat().settings_editing.is_some() {
                    match key {
                        "escape" => {
                            let mut chat = self.chat();
                            chat.settings_editing = None;
                            chat.settings_status = Some("edit cancelled".into());
                            drop(chat);
                            cx.notify();
                        }
                        "enter" => {
                            self.commit_setting_edit(cx);
                        }
                        _ => {
                            let mut chat = self.chat();
                            if let Some(input) = chat.settings_editing.as_mut()
                                && apply_text_key(input, key, keystroke)
                            {
                                cx.notify();
                            }
                        }
                    }
                    return;
                }
                match key {
                    "escape" => {
                        self.chat().settings_status = Some("changes discarded".into());
                        self.close_panel(cx);
                    }
                    "up" => self.move_list_selection(Panel::Settings, -1, cx),
                    "down" => self.move_list_selection(Panel::Settings, 1, cx),
                    "home" => self.set_list_selection(Panel::Settings, 0, cx),
                    "end" => {
                        let count = SETTING_FIELDS.len();
                        self.set_list_selection(Panel::Settings, count.saturating_sub(1), cx)
                    }
                    "pageup" => self.move_list_selection(Panel::Settings, -8, cx),
                    "pagedown" => self.move_list_selection(Panel::Settings, 8, cx),
                    "enter" | " " => self.apply_setting_value(false, cx),
                    "left" => {
                        let field = SETTING_FIELDS[self
                            .chat()
                            .settings_selected
                            .min(SETTING_FIELDS.len().saturating_sub(1))];
                        if field.kind() == SettingKind::Choice {
                            self.apply_setting_value(true, cx);
                        }
                    }
                    "right" => {
                        let field = SETTING_FIELDS[self
                            .chat()
                            .settings_selected
                            .min(SETTING_FIELDS.len().saturating_sub(1))];
                        if field.kind() == SettingKind::Choice {
                            self.apply_setting_value(false, cx);
                        }
                    }
                    "s" => self.save_settings_draft(cx),
                    _ => {}
                }
            }
            _ => {
                if key == "escape" {
                    self.close_panel(cx);
                }
            }
        }
    }

    fn move_list_selection(&mut self, panel: Panel, delta: isize, cx: &mut Context<Self>) {
        let count = self.panel_list_len(panel);
        if count == 0 {
            return;
        }
        let mut chat = self.chat();
        let current = match panel {
            Panel::Sessions => &mut chat.session_selected,
            Panel::Models => &mut chat.model_selected,
            Panel::Fork => &mut chat.fork_selected,
            Panel::Tasks => &mut chat.tasks_selected,
            Panel::Resources => &mut chat.mcp_selected,
            Panel::Settings => &mut chat.settings_selected,
            _ => return,
        };
        let next = (*current as isize + delta).clamp(0, count.saturating_sub(1) as isize);
        *current = next as usize;
        if panel == Panel::Settings {
            chat.settings_status = None;
        }
        drop(chat);
        cx.notify();
    }

    fn set_list_selection(&mut self, panel: Panel, index: usize, cx: &mut Context<Self>) {
        let count = self.panel_list_len(panel);
        if count == 0 {
            return;
        }
        let mut chat = self.chat();
        let target = match panel {
            Panel::Sessions => &mut chat.session_selected,
            Panel::Models => &mut chat.model_selected,
            Panel::Fork => &mut chat.fork_selected,
            Panel::Tasks => &mut chat.tasks_selected,
            Panel::Resources => &mut chat.mcp_selected,
            Panel::Settings => &mut chat.settings_selected,
            _ => return,
        };
        *target = index.min(count.saturating_sub(1));
        if panel == Panel::Settings {
            chat.settings_status = None;
        }
        drop(chat);
        cx.notify();
    }

    fn panel_list_len(&self, panel: Panel) -> usize {
        let chat = self.chat();
        match panel {
            Panel::Sessions => chat.filtered_sessions().len(),
            Panel::Models => chat.filtered_models().len(),
            Panel::Fork => chat.fork_entries.len(),
            Panel::Tasks => chat.tasks.len(),
            Panel::Resources => match chat.resource_tab {
                ResourceTab::Mcp => chat.filtered_mcp().len(),
                ResourceTab::Skills => chat.filtered_skills().len(),
            },
            Panel::Settings => SETTING_FIELDS.len(),
            _ => 0,
        }
    }

    fn activate_permission_row(&mut self, cx: &mut Context<Self>) {
        let selected = self.chat().permission_selected;
        if selected < 4 {
            self.toggle_permission_policy(selected, cx);
            return;
        }
        let grant = {
            let chat = self.chat();
            chat.permission_grants
                .get(selected.saturating_sub(4))
                .cloned()
        };
        if let Some((tool, risk)) = grant {
            self.revoke_grant(tool, risk, cx);
            self.chat().clamp_selections();
            cx.notify();
            return;
        }
        let rule = {
            let chat = self.chat();
            let start = 4 + chat.permission_grants.len();
            chat.persistent_rules
                .get(selected.saturating_sub(start))
                .cloned()
        };
        if let Some((tool, risk)) = rule {
            self.revoke_rule(tool, risk, cx);
            self.chat().clamp_selections();
            cx.notify();
        }
    }

    fn revoke_permission_row(&mut self, cx: &mut Context<Self>) {
        let selected = self.chat().permission_selected;
        if selected < 4 {
            return;
        }
        let grant = {
            let chat = self.chat();
            chat.permission_grants
                .get(selected.saturating_sub(4))
                .cloned()
        };
        if let Some((tool, risk)) = grant {
            self.revoke_grant(tool, risk, cx);
            self.chat().clamp_selections();
            cx.notify();
            return;
        }
        let rule = {
            let chat = self.chat();
            let start = 4 + chat.permission_grants.len();
            chat.persistent_rules
                .get(selected.saturating_sub(start))
                .cloned()
        };
        if let Some((tool, risk)) = rule {
            self.revoke_rule(tool, risk, cx);
            self.chat().clamp_selections();
            cx.notify();
        }
    }

    fn activate_resource_row(&mut self, cx: &mut Context<Self>) {
        let (tab, index) = {
            let chat = self.chat();
            (chat.resource_tab, chat.mcp_selected)
        };
        match tab {
            ResourceTab::Skills => {
                let skill = {
                    let chat = self.chat();
                    chat.filtered_skills().get(index).cloned()
                };
                if let Some((name, _)) = skill {
                    {
                        let mut chat = self.chat();
                        chat.close_panel();
                    }
                    self.composer.set_text(format!("/skills {name} "));
                    self.suggestion_dismissed = true;
                    cx.notify();
                }
            }
            ResourceTab::Mcp => {
                let tool = {
                    let chat = self.chat();
                    chat.filtered_mcp().get(index).cloned()
                };
                if let Some(tool) = tool {
                    self.toggle_mcp_tool(tool.qualified_name, !tool.enabled, cx);
                }
            }
        }
    }

    fn scroll_transcript(&mut self, down: bool, cx: &mut Context<Self>) {
        let max = self.scroll_handle.max_offset().y;
        let current = self.scroll_handle.offset().y;
        let step = px(400.0);
        let y = if down {
            (current - step).max(-max)
        } else {
            (current + step).min(px(0.0))
        };
        self.scroll_handle.set_offset(gpui::point(px(0.0), y));
        cx.notify();
    }
}

/// Extract a file path and optional line from a tool call's JSON arguments.
fn tool_open_target(args: &str) -> Option<(String, Option<u32>)> {
    let value: serde_json::Value = serde_json::from_str(args).ok()?;
    let path = ["path", "file", "file_path", "target", "filename"]
        .iter()
        .find_map(|key| value.get(*key).and_then(|field| field.as_str()))
        .map(str::trim)
        .filter(|path| !path.is_empty())?
        .to_string();
    let line = ["line", "start_line", "lineno"]
        .iter()
        .find_map(|key| value.get(*key).and_then(|field| field.as_u64()))
        .and_then(|line| u32::try_from(line).ok());
    Some((path, line))
}

fn approval_open_target(info: &ApprovalInfo) -> Option<(String, Option<u32>)> {
    if let Some((path, line)) = tool_open_target(&info.arguments) {
        return Some((path, line));
    }
    let detail = info.ui_detail.as_deref()?;
    diff_paths(detail)
        .into_iter()
        .next()
        .map(|path| (path, None))
}

/// Paths referenced by a unified diff, in order of first appearance.
fn diff_paths(diff: &str) -> Vec<String> {
    let mut paths = Vec::new();
    for line in diff.lines() {
        let candidate = if let Some(rest) = line.strip_prefix("diff --git ") {
            rest.split_whitespace()
                .last()
                .and_then(|path| path.strip_prefix("b/"))
        } else {
            line.strip_prefix("+++ b/").map(str::trim)
        };
        if let Some(path) = candidate
            && !path.is_empty()
            && path != "/dev/null"
            && !paths.iter().any(|existing| existing == path)
        {
            paths.push(path.to_string());
        }
    }
    paths
}

/// `@file` mentions in a message that start at a word boundary.
fn mention_paths(text: &str) -> Vec<String> {
    let mut paths = Vec::new();
    let mut rest = text;
    while let Some(index) = rest.find('@') {
        let prefix = &rest[..index];
        let starts_token =
            index == 0 || prefix.chars().next_back().is_some_and(char::is_whitespace);
        let after = &rest[index + 1..];
        if starts_token {
            let quote = after.chars().next().filter(|ch| *ch == '"' || *ch == '\'');
            let (token, consumed) = if let Some(quote) = quote {
                let quoted = &after[1..];
                match quoted.find(quote) {
                    Some(end) => (quoted[..end].to_string(), end + 2),
                    None => (quoted.to_string(), after.len()),
                }
            } else {
                let end = after.find(char::is_whitespace).unwrap_or(after.len());
                let raw = &after[..end];
                let trimmed = raw.trim_end_matches([',', '.', ';', ':', ')', ']', '}']);
                (trimmed.to_string(), raw.len())
            };
            if !token.is_empty() && !paths.contains(&token) {
                paths.push(token);
            }
            rest = &after[consumed.min(after.len())..];
        } else {
            rest = after;
        }
    }
    paths
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tool_open_target_reads_path_and_line() {
        assert_eq!(
            tool_open_target(r#"{"path":"src/main.rs","line":12}"#),
            Some(("src/main.rs".into(), Some(12)))
        );
        assert_eq!(tool_open_target(r#"{"command":"ls"}"#), None);
        assert_eq!(tool_open_target("not json"), None);
    }

    #[test]
    fn diff_paths_deduplicates_files() {
        let diff = "diff --git a/src/a.rs b/src/a.rs\n+++ b/src/a.rs\n@@\n+foo\ndiff --git a/b.rs b/b.rs\n+++ b/b.rs\n";
        assert_eq!(
            diff_paths(diff),
            vec!["src/a.rs".to_string(), "b.rs".to_string()]
        );
    }

    #[test]
    fn mention_paths_only_reads_word_boundary_tokens() {
        assert_eq!(
            mention_paths("look at @src/main.rs and @'docs/a b.md'?"),
            vec!["src/main.rs".to_string(), "docs/a b.md".to_string()]
        );
        assert_eq!(
            mention_paths("mail user@example.com and @\"docs/guide.md\" ok"),
            vec!["docs/guide.md".to_string()]
        );
    }
}
