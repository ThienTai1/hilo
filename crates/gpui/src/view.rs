//! GPUI desktop window: sidebar, transcript, composer, panels, and modals.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use gpui::{
    App, AppContext, Bounds, ClickEvent, Context, CursorStyle, Div, ElementId, FocusHandle,
    Focusable, IntoElement, KeyDownEvent, Render, ScrollHandle, Task, TaskExt, Window,
    WindowBounds, WindowOptions, div, prelude::*, px, rgb, rgba, size,
};
use gpui_platform::application;

use hilo_core::agent::{Cancellation, Steering};
use hilo_core::app::App as CoreApp;
use hilo_core::error::Result;
use hilo_core::interaction::{QuestionAnswer, QuestionRequest, QuestionResponse};
use hilo_core::permission::ApprovalDecision;
use hilo_core::session::Session;
use hilo_core::tools::Risk;
use tokio::runtime::Handle;

use crate::channel::{ApprovalInfo, GuiChannelUi, GuiEvent};
use crate::commands::{self, GuiCommand};
use crate::composer::{Composer, SpecialKey};
use crate::desktop;
use crate::markdown;
use crate::state::{Action, ChatState, Panel};
use crate::transcript::{Entry, ToolStatus, Transcript};

const BG: u32 = 0x1e1e2e;
const SIDEBAR: u32 = 0x181825;
const CODE_BG: u32 = 0x11111b;
const SURFACE: u32 = 0x313244;
const SURFACE_HI: u32 = 0x45475a;
const TEXT: u32 = 0xcdd6f4;
const SUBTLE: u32 = 0x7f849c;
const ACCENT: u32 = 0x89b4fa;
const ERROR: u32 = 0xf38ba8;
const OK: u32 = 0xa6e3a1;
const WARN: u32 = 0xf9e2af;

/// Root view: owns the chat state, composer, and the agent bridge.
pub struct HiloView {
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
    question_id: Option<String>,
    question_selected: Vec<Vec<String>>,
    question_custom: Vec<String>,
    question_editing: Option<usize>,
    _drain: Option<Task<()>>,
}

impl Focusable for HiloView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl HiloView {
    fn new(
        core: Arc<CoreApp>,
        session: Session,
        state: Arc<Mutex<ChatState>>,
        tokio: Handle,
        cx: &mut Context<Self>,
    ) -> Self {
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
            question_id: None,
            question_selected: Vec::new(),
            question_custom: Vec::new(),
            question_editing: None,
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
                        let prompt = view.chat().pop_followup();
                        if let Some(prompt) = prompt {
                            view.start_prompt(prompt, cx);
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

    fn set_status(&mut self, message: impl Into<String>, cx: &mut Context<Self>) {
        self.chat().status = Some(message.into());
        cx.notify();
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
            GuiCommand::Reasoning => {
                let mut chat = self.chat();
                chat.show_reasoning = !chat.show_reasoning;
                let shown = chat.show_reasoning;
                chat.status = Some(if shown {
                    "reasoning visible".into()
                } else {
                    "reasoning hidden".into()
                });
                drop(chat);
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
            GuiCommand::Rename(title) => self.rename_session(title, cx),
            GuiCommand::Export(path) => self.export_session(path, cx),
            GuiCommand::Fork(title) => self.fork_session(title, cx),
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
                self.chat().open_panel(Panel::Permissions);
                cx.notify();
            }
            GuiCommand::Desktop => self.open_desktop(cx),
            GuiCommand::Undo => self.undo_last_turn(cx),
            GuiCommand::Reload => {
                let resources = self.core.reload_resources();
                let mut chat = self.chat();
                chat.resource_sources = resources.sources.len();
                chat.skill_names = resources
                    .skills
                    .into_iter()
                    .map(|skill| skill.name)
                    .collect();
                chat.status = Some(format!(
                    "reloaded {} instruction file(s) and {} skill(s)",
                    chat.resource_sources,
                    chat.skill_names.len()
                ));
                drop(chat);
                cx.notify();
            }
            GuiCommand::Init => {
                match self.core.init_project_instructions() {
                    Ok(path) => {
                        let resources = self.core.resources();
                        let mut chat = self.chat();
                        chat.resource_sources = resources.sources.len();
                        chat.skill_names = resources
                            .skills
                            .into_iter()
                            .map(|skill| skill.name)
                            .collect();
                        let message = format!(
                            "created {} ({} instruction file(s) loaded)",
                            path.display(),
                            resources.sources.len()
                        );
                        chat.transcript.push_notice(message.clone());
                        chat.status = Some(message);
                    }
                    Err(error) => {
                        self.chat().status = Some(error.to_string());
                    }
                }
                cx.notify();
            }
            GuiCommand::Find(query) => {
                let mut chat = self.chat();
                chat.find_query = query.unwrap_or_default();
                chat.open_panel(Panel::Find);
                drop(chat);
                cx.notify();
            }
            GuiCommand::Unknown(input) => {
                self.set_status(format!("unknown command: {input}"), cx);
            }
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

    fn new_session(&mut self, cx: &mut Context<Self>) {
        if self.chat().running {
            self.set_status("wait for the current turn to finish", cx);
            return;
        }
        match self.core.new_session() {
            Ok(session) => {
                let id = session.meta.display_name();
                self.switch_session(session, cx, format!("new session {id}"));
            }
            Err(error) => self.set_status(format!("new session failed: {error}"), cx),
        }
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
            Err(error) => self.set_status(format!("resume failed: {error}"), cx),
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
        if self.chat().running {
            self.set_status("wait for the current turn to finish", cx);
            return;
        }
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
        if self.chat().running {
            self.set_status("wait for the current turn to finish", cx);
            return;
        }
        if let Some(name) = argument {
            self.switch_endpoint(name, cx);
            return;
        }
        let endpoint = self.chat().endpoint.clone();
        {
            let mut chat = self.chat();
            chat.endpoints = self.core.endpoints();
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
        let mut chat = self.chat();
        chat.git_status = git_status;
        chat.resource_sources = resources.sources.len();
        chat.skill_names = resources
            .skills
            .into_iter()
            .map(|skill| skill.name)
            .collect();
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
        let mut container = div().flex().flex_col().gap_1().w_full();
        for block in markdown::parse(text) {
            let element = match block {
                markdown::Block::Paragraph(text) => {
                    div().w_full().text_color(rgb(TEXT)).child(text)
                }
                markdown::Block::Heading { level, text } => div()
                    .w_full()
                    .font_weight(gpui::FontWeight::BOLD)
                    .when(level == 1, |this| this.text_lg())
                    .text_color(rgb(TEXT))
                    .child(text),
                markdown::Block::Code { lang, lines } => {
                    let mut block = div()
                        .w_full()
                        .p_2()
                        .rounded_md()
                        .bg(rgb(CODE_BG))
                        .flex()
                        .flex_col()
                        .gap_0p5()
                        .font_family("Menlo")
                        .text_sm()
                        .text_color(rgb(TEXT));
                    if let Some(lang) = lang {
                        block = block.child(div().text_xs().text_color(rgb(SUBTLE)).child(lang));
                    }
                    for line in lines {
                        block = block.child(div().child(line));
                    }
                    block
                }
                markdown::Block::Bullet { indent, text } => div()
                    .w_full()
                    .pl(px(indent as f32 * 14.0))
                    .flex()
                    .flex_row()
                    .gap_1()
                    .child(div().text_color(rgb(ACCENT)).child("•"))
                    .child(div().flex_1().text_color(rgb(TEXT)).child(text)),
                markdown::Block::Quote(text) => div()
                    .w_full()
                    .pl_2()
                    .border_l_2()
                    .border_color(rgb(SUBTLE))
                    .text_color(rgb(SUBTLE))
                    .child(text),
                markdown::Block::Rule => div().w_full().h(px(1.)).bg(rgb(SURFACE)),
            };
            container = container.child(element);
        }
        container
    }

    fn render_entry(&self, entry: &Entry, show_reasoning: bool, cx: &mut Context<Self>) -> Div {
        match entry {
            Entry::User { text } => div().flex().flex_row().justify_end().w_full().child(
                div()
                    .max_w(px(620.))
                    .p_2()
                    .rounded_lg()
                    .bg(rgb(ACCENT))
                    .text_color(rgb(BG))
                    .child(text.clone()),
            ),
            Entry::Assistant { text, streaming } => div()
                .w_full()
                .text_color(rgb(if *streaming { SUBTLE } else { TEXT }))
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
                    .pl_2()
                    .border_l_2()
                    .border_color(rgb(SURFACE_HI))
                    .text_sm()
                    .text_color(rgb(SUBTLE))
                    .child(format!(
                        "Thinking{}\n{text}",
                        if *streaming { "…" } else { "" }
                    ))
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
                    ToolStatus::Pending => ("◌", SUBTLE),
                    ToolStatus::Running => ("⋯", ACCENT),
                    ToolStatus::Done => ("✓", OK),
                    ToolStatus::Error => ("✗", ERROR),
                    ToolStatus::Cancelled => ("⊘", WARN),
                };
                let indent = px(*depth as f32 * 16.0);
                let caret = if expanded { "▾" } else { "▸" };
                let click_id = id.clone();
                let on_click =
                    cx.listener(move |view: &mut HiloView, _: &ClickEvent, _window, cx| {
                        view.toggle_tool(click_id.clone());
                        cx.notify();
                    });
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
                div().w_full().child(
                    div()
                        .id(format!("tool-{id}"))
                        .w_full()
                        .ml(indent)
                        .p_1()
                        .rounded_md()
                        .when(expanded, |this| this.bg(rgb(SIDEBAR)))
                        .cursor_pointer()
                        .on_click(on_click)
                        .flex()
                        .flex_row()
                        .gap_2()
                        .child(
                            div()
                                .text_color(rgb(color))
                                .child(format!("{marker} {caret}")),
                        )
                        .child(
                            div()
                                .flex_1()
                                .flex()
                                .flex_col()
                                .gap_1()
                                .child(
                                    div()
                                        .text_color(rgb(TEXT))
                                        .child(format!("{name} {shown_args}")),
                                )
                                .when_some(detail, |this, detail| {
                                    this.child(
                                        div()
                                            .text_sm()
                                            .text_color(rgb(SUBTLE))
                                            .when(expanded, |this| this.font_family("Menlo"))
                                            .child(detail),
                                    )
                                }),
                        ),
                )
            }
            Entry::Notice { text } => div()
                .w_full()
                .text_sm()
                .text_color(rgb(SUBTLE))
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
        let new_click = cx.listener(|view: &mut HiloView, _: &ClickEvent, _window, cx| {
            view.new_session(cx);
        });
        let nav = [
            (Panel::Sessions, "Sessions"),
            (Panel::Models, "Models"),
            (Panel::Git, "Git"),
            (Panel::Permissions, "Permissions"),
            (Panel::Desktop, "Desktop"),
            (Panel::Status, "Status"),
            (Panel::Help, "Help & shortcuts"),
        ];
        let mut nav_column = div().flex().flex_col().gap_1().w_full();
        for (panel, label) in nav {
            let click =
                cx.listener(
                    move |view: &mut HiloView, _: &ClickEvent, _window, cx| match panel {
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
                        Panel::Help => {
                            view.chat().open_panel(Panel::Help);
                            cx.notify();
                        }
                        _ => {}
                    },
                );
            nav_column = nav_column.child(nav_button(format!("nav-{label}"), label, click));
        }

        let mut session_list = div().flex().flex_col().gap_1().w_full();
        if sessions.is_empty() {
            session_list = session_list.child(
                div()
                    .text_xs()
                    .text_color(rgb(SUBTLE))
                    .child("No saved sessions yet"),
            );
        }
        for meta in sessions.iter().take(14) {
            let id = meta.id.clone();
            let active = active_id.as_deref() == Some(meta.id.as_str());
            let label = meta.display_name();
            let click = cx.listener(move |view: &mut HiloView, _: &ClickEvent, _window, cx| {
                view.open_session(&id, cx);
            });
            session_list = session_list.child(
                div()
                    .id(format!("sidebar-session-{}", meta.id))
                    .w_full()
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .cursor_pointer()
                    .when(active, |this| this.bg(rgb(SURFACE)))
                    .text_color(rgb(if active { ACCENT } else { TEXT }))
                    .text_sm()
                    .truncate()
                    .on_click(click)
                    .child(label),
            );
        }

        div()
            .w(px(250.))
            .h_full()
            .flex()
            .flex_col()
            .bg(rgb(SIDEBAR))
            .border_r_1()
            .border_color(rgb(SURFACE))
            .child(
                div()
                    .p_3()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .text_lg()
                            .font_weight(gpui::FontWeight::BOLD)
                            .text_color(rgb(ACCENT))
                            .child("Hilo"),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(SUBTLE))
                            .truncate()
                            .child(project_basename(&project)),
                    ),
            )
            .child(div().px_3().pb_2().child(button(
                "sidebar-new-session",
                "＋ New session",
                OK,
                new_click,
            )))
            .child(
                div()
                    .px_3()
                    .pb_1()
                    .text_xs()
                    .font_weight(gpui::FontWeight::BOLD)
                    .text_color(rgb(SUBTLE))
                    .child("SESSIONS"),
            )
            .child(
                div()
                    .id("sidebar-sessions")
                    .px_3()
                    .flex_1()
                    .overflow_y_scroll()
                    .child(session_list),
            )
            .child(
                div()
                    .px_3()
                    .py_2()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .border_t_1()
                    .border_color(rgb(SURFACE))
                    .child(nav_column)
                    .child(
                        div()
                            .pt_2()
                            .text_xs()
                            .text_color(rgb(SUBTLE))
                            .truncate()
                            .child(format!("{endpoint} · {model}")),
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
        let sidebar_click = cx.listener(|view: &mut HiloView, _: &ClickEvent, _window, cx| {
            let mut chat = view.chat();
            chat.sidebar_open = !chat.sidebar_open;
            drop(chat);
            cx.notify();
        });
        let models_click = cx.listener(|view: &mut HiloView, _: &ClickEvent, _window, cx| {
            view.open_models(None, cx);
        });
        let reasoning_click = cx.listener(|view: &mut HiloView, _: &ClickEvent, _window, cx| {
            let mut chat = view.chat();
            chat.show_reasoning = !chat.show_reasoning;
            drop(chat);
            cx.notify();
        });
        let state_label = if compacting {
            "compacting…"
        } else if running {
            "working…"
        } else {
            "ready"
        };
        let state_color = if running || compacting { WARN } else { OK };
        div()
            .w_full()
            .px_3()
            .py_2()
            .bg(rgb(SURFACE))
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap_2()
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(button("toggle-sidebar", "☰", TEXT, sidebar_click))
                    .child(
                        div()
                            .font_weight(gpui::FontWeight::BOLD)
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
                            .text_xs()
                            .font_weight(gpui::FontWeight::BOLD)
                            .text_color(rgb(state_color))
                            .child(state_label),
                    )
                    .child(button(
                        "header-models",
                        &format!("{endpoint} · {model}"),
                        ACCENT,
                        models_click,
                    ))
                    .child(button(
                        "header-reasoning",
                        if show_reasoning {
                            "Reasoning: on"
                        } else {
                            "Reasoning: off"
                        },
                        if show_reasoning { ACCENT } else { SUBTLE },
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
                "compacting context…".into()
            } else if running {
                "agent running · Esc cancels".into()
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
            right_parts.push(format!("tokens {input} in / {output} out"));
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
            .px_3()
            .py_1()
            .bg(rgb(SIDEBAR))
            .border_t_1()
            .border_color(rgb(SURFACE))
            .flex()
            .flex_row()
            .justify_between()
            .gap_2()
            .text_xs()
            .text_color(rgb(SUBTLE))
            .child(div().flex_1().truncate().child(left))
            .child(div().child(right_parts.join(" · ")))
    }

    fn render_composer(
        &self,
        text: String,
        cursor: usize,
        running: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let placeholder = if running {
            "Message Hilo to steer… (Enter steers, Alt+Enter follow-up, Esc cancels)"
        } else {
            "Message Hilo… (Enter sends, Shift/Alt+Enter newline, Up/Down history)"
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
        let send_click = cx.listener(|view: &mut HiloView, _: &ClickEvent, _window, cx| {
            view.submit(cx);
        });
        let cancel_click = cx.listener(|view: &mut HiloView, _: &ClickEvent, _window, cx| {
            view.cancel_turn(cx);
        });

        let mut suggestions = div().flex().flex_row().flex_wrap().gap_1().pb_1();
        let mut has_suggestions = false;
        if text.starts_with('/') && !text.contains('\n') {
            let matches = commands::completions(&text);
            if !matches.is_empty() && matches.iter().any(|spec| spec.usage != text) {
                has_suggestions = true;
                for spec in matches.into_iter().take(6) {
                    let insert = suggestion_text(spec.usage);
                    let click =
                        cx.listener(move |view: &mut HiloView, _: &ClickEvent, _window, cx| {
                            view.composer.set_text(insert.clone());
                            cx.notify();
                        });
                    suggestions = suggestions.child(button(
                        format!("suggest-{}", spec.usage),
                        spec.usage,
                        SUBTLE,
                        click,
                    ));
                }
            }
        }

        let mut panel = div()
            .w_full()
            .p_3()
            .pt_1()
            .bg(rgb(SIDEBAR))
            .border_t_1()
            .border_color(rgb(SURFACE))
            .flex()
            .flex_col();
        if has_suggestions {
            panel = panel.child(suggestions);
        }
        panel
            .child(
                div()
                    .w_full()
                    .p_2()
                    .rounded_md()
                    .bg(rgb(BG))
                    .border_1()
                    .border_color(rgb(if running { WARN } else { ACCENT }))
                    .cursor(CursorStyle::IBeam)
                    .when(text.is_empty(), |this| {
                        this.child(div().text_color(rgb(SUBTLE)).child(display.clone()))
                    })
                    .when(!text.is_empty(), |this| {
                        this.child(div().text_color(rgb(TEXT)).child(display.clone()))
                    }),
            )
            .child(
                div()
                    .pt_2()
                    .flex()
                    .flex_row()
                    .justify_between()
                    .items_center()
                    .child(div().text_xs().text_color(rgb(SUBTLE)).child(if running {
                        "Enter pushes steering into the running turn"
                    } else {
                        "Slash commands: /help · /sessions · /model · /desktop"
                    }))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .gap_2()
                            .when(running, |this| {
                                this.child(button("composer-cancel", "Cancel", ERROR, cancel_click))
                            })
                            .child(button(
                                "composer-send",
                                if running { "Steer" } else { "Send" },
                                ACCENT,
                                send_click,
                            )),
                    ),
            )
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
            Panel::None => "",
        };
        let close_click = cx.listener(|view: &mut HiloView, _: &ClickEvent, _window, cx| {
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
            .bg(rgba(0x000000aa))
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .w(px(780.))
                    .h(px(560.))
                    .bg(rgb(BG))
                    .border_1()
                    .border_color(rgb(ACCENT))
                    .rounded_lg()
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    .child(
                        div()
                            .w_full()
                            .px_3()
                            .py_2()
                            .bg(rgb(SURFACE))
                            .flex()
                            .flex_row()
                            .justify_between()
                            .items_center()
                            .child(
                                div()
                                    .font_weight(gpui::FontWeight::BOLD)
                                    .text_color(rgb(TEXT))
                                    .child(title),
                            )
                            .child(button("panel-close", "Close (Esc)", SUBTLE, close_click)),
                    )
                    .child(
                        div()
                            .id("panel-body")
                            .flex_1()
                            .overflow_y_scroll()
                            .track_scroll(&self.panel_scroll)
                            .p_3()
                            .child(body),
                    ),
            )
            .into_any_element()
    }

    fn render_panel_body(&self, panel: Panel, cx: &mut Context<Self>) -> Div {
        match panel {
            Panel::Help => self.render_help_panel(),
            Panel::Sessions => self.render_sessions_panel(cx),
            Panel::Models => self.render_models_panel(cx),
            Panel::Permissions => self.render_permissions_panel(cx),
            Panel::Git => self.render_git_panel(),
            Panel::Status => self.render_status_panel(),
            Panel::Desktop => self.render_desktop_panel(cx),
            Panel::Find => self.render_find_panel(),
            Panel::None => div(),
        }
    }

    fn render_help_panel(&self) -> Div {
        let mut panel = div().flex().flex_col().gap_3();
        panel = panel.child(section_title("Commands"));
        let mut commands_col = div().flex().flex_col().gap_1();
        for spec in commands::COMMANDS {
            commands_col = commands_col.child(
                div()
                    .flex()
                    .flex_row()
                    .gap_2()
                    .child(
                        div()
                            .w(px(210.))
                            .font_family("Menlo")
                            .text_sm()
                            .text_color(rgb(ACCENT))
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
            ("Up / Down", "Recall submitted prompt history"),
            ("PageUp / PageDown", "Scroll transcript"),
            ("Cmd/Ctrl + K", "Toggle this help panel"),
            ("Cmd/Ctrl + B", "Toggle sidebar"),
            ("Cmd/Ctrl + T", "Toggle reasoning visibility"),
            (
                "Cmd/Ctrl + 1..7",
                "Open sessions/models/git/permissions/desktop/status/help",
            ),
        ];
        let mut keys = div().flex().flex_col().gap_1();
        for (key, description) in shortcuts {
            keys = keys.child(
                div()
                    .flex()
                    .flex_row()
                    .gap_2()
                    .child(
                        div()
                            .w(px(210.))
                            .font_family("Menlo")
                            .text_sm()
                            .text_color(rgb(ACCENT))
                            .child(key),
                    )
                    .child(
                        div()
                            .flex_1()
                            .text_sm()
                            .text_color(rgb(TEXT))
                            .child(description),
                    ),
            );
        }
        panel.child(keys)
    }

    fn render_sessions_panel(&self, cx: &mut Context<Self>) -> Div {
        let sessions = self.chat().sessions.clone();
        let active_id = self
            .chat()
            .session
            .as_ref()
            .map(|session| session.meta.id.clone());
        let new_click = cx.listener(|view: &mut HiloView, _: &ClickEvent, _window, cx| {
            view.new_session(cx);
        });
        let refresh_click = cx.listener(|view: &mut HiloView, _: &ClickEvent, _window, cx| {
            let sessions = view.core.sessions().unwrap_or_default();
            let count = sessions.len();
            let mut chat = view.chat();
            chat.sessions = sessions;
            chat.status = Some(format!("{count} saved session(s)"));
            drop(chat);
            cx.notify();
        });
        let mut panel = div().flex().flex_col().gap_2().child(
            div()
                .flex()
                .flex_row()
                .gap_2()
                .child(button("sessions-new", "New session", OK, new_click))
                .child(button("sessions-refresh", "Refresh", ACCENT, refresh_click)),
        );
        if sessions.is_empty() {
            panel = panel.child(empty_hint("No saved sessions match."));
        }
        for meta in sessions {
            let id = meta.id.clone();
            let active = active_id.as_deref() == Some(meta.id.as_str());
            let open_id = id.clone();
            let open_click =
                cx.listener(move |view: &mut HiloView, _: &ClickEvent, _window, cx| {
                    view.open_session(&open_id, cx);
                });
            let delete_id = id.clone();
            let delete_click =
                cx.listener(move |view: &mut HiloView, _: &ClickEvent, _window, cx| {
                    view.delete_session(&delete_id, cx);
                });
            panel = panel.child(
                div()
                    .w_full()
                    .p_2()
                    .rounded_md()
                    .when(active, |this| this.bg(rgb(SURFACE)))
                    .flex()
                    .flex_row()
                    .items_center()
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
                                    .font_weight(gpui::FontWeight::BOLD)
                                    .text_color(rgb(if active { ACCENT } else { TEXT }))
                                    .child(meta.display_name()),
                            )
                            .child(div().text_xs().text_color(rgb(SUBTLE)).child(format!(
                                "{} · {} · {} · {} entries",
                                meta.id.chars().take(8).collect::<String>(),
                                meta.endpoint,
                                meta.model,
                                meta.metrics.turns
                            ))),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .gap_2()
                            .child(button(format!("open-{id}"), "Open", ACCENT, open_click))
                            .child(button(
                                format!("delete-{id}"),
                                "Delete",
                                ERROR,
                                delete_click,
                            )),
                    ),
            );
        }
        panel
    }

    fn render_models_panel(&self, cx: &mut Context<Self>) -> Div {
        let (endpoints, active_endpoint, active_model, models, models_endpoint, loading, error) = {
            let chat = self.chat();
            (
                chat.endpoints.clone(),
                chat.endpoint.clone(),
                chat.model.clone(),
                chat.models.clone(),
                chat.models_endpoint.clone(),
                chat.models_loading,
                chat.models_error.clone(),
            )
        };
        let mut panel = div().flex().flex_col().gap_3();
        panel = panel.child(section_title("Endpoints"));
        let mut endpoint_rows = div().flex().flex_col().gap_1();
        for endpoint in endpoints {
            let name = endpoint.name.clone();
            let click = cx.listener(move |view: &mut HiloView, _: &ClickEvent, _window, cx| {
                view.switch_endpoint(name.clone(), cx);
            });
            let active = endpoint.name == active_endpoint;
            endpoint_rows = endpoint_rows.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .p_2()
                    .rounded_md()
                    .when(active, |this| this.bg(rgb(SURFACE)))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_0p5()
                            .child(
                                div()
                                    .font_weight(gpui::FontWeight::BOLD)
                                    .text_color(rgb(if active { ACCENT } else { TEXT }))
                                    .child(format!("{} · {}", endpoint.name, endpoint.provider)),
                            )
                            .child(div().text_xs().text_color(rgb(SUBTLE)).child(format!(
                                        "default model: {}{}",
                                        endpoint.model,
                                        endpoint
                                            .context_window
                                            .map(|window| format!(" · context {window}"))
                                            .unwrap_or_default()
                                    ))),
                    )
                    .child(button(
                        format!("use-endpoint-{}", endpoint.name),
                        if active { "Active" } else { "Use" },
                        ACCENT,
                        click,
                    )),
            );
        }
        panel = panel.child(endpoint_rows).child(section_title(&format!(
            "Models on {}",
            models_endpoint.unwrap_or_else(|| active_endpoint.clone())
        )));
        if loading {
            panel = panel.child(empty_hint("Loading models…"));
        } else if let Some(error) = error {
            panel = panel.child(div().text_sm().text_color(rgb(ERROR)).child(error));
        } else if models.is_empty() {
            panel = panel.child(empty_hint(
                "No models reported yet. Pick an endpoint to query it.",
            ));
        } else {
            let mut list = div().flex().flex_col().gap_1();
            for model in models {
                let model_name = model.clone();
                let click = cx.listener(move |view: &mut HiloView, _: &ClickEvent, _window, cx| {
                    view.select_model(model_name.clone(), cx);
                });
                let current = model == active_model;
                list = list.child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .p_2()
                        .rounded_md()
                        .when(current, |this| this.bg(rgb(SURFACE)))
                        .child(
                            div()
                                .text_color(rgb(if current { ACCENT } else { TEXT }))
                                .child(model.clone()),
                        )
                        .child(button(format!("use-model-{model}"), "Use", ACCENT, click)),
                );
            }
            panel = panel.child(list);
        }
        panel
    }

    fn render_permissions_panel(&self, cx: &mut Context<Self>) -> Div {
        let (grants, rules, settings) = {
            let chat = self.chat();
            (
                chat.permission_grants.clone(),
                chat.persistent_rules.clone(),
                chat.permission_settings.clone(),
            )
        };
        let clear_grants_click = cx.listener(|view: &mut HiloView, _: &ClickEvent, _window, cx| {
            view.clear_grants(cx);
        });
        let clear_rules_click = cx.listener(|view: &mut HiloView, _: &ClickEvent, _window, cx| {
            view.clear_rules(cx);
        });
        let mut panel = div().flex().flex_col().gap_3();
        panel = panel.child(section_title("Policy"));
        if let Some(settings) = settings {
            let policy = [
                ("Allow repository reads", settings.allow_repo_reads),
                ("Allow repository writes", settings.allow_repo_writes),
                ("Auto-approve shell commands", settings.auto_approve_shell),
                (
                    "Auto-approve destructive commands",
                    settings.auto_approve_destructive,
                ),
            ];
            let mut rows = div().flex().flex_col().gap_1();
            for (index, (label, enabled)) in policy.into_iter().enumerate() {
                let click = cx.listener(move |view: &mut HiloView, _: &ClickEvent, _window, cx| {
                    view.toggle_permission_policy(index, cx);
                });
                rows = rows.child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .p_2()
                        .rounded_md()
                        .bg(rgb(SURFACE))
                        .child(div().text_sm().text_color(rgb(TEXT)).child(label))
                        .child(button(
                            format!("policy-toggle-{index}"),
                            if enabled { "On" } else { "Off" },
                            if enabled { OK } else { SUBTLE },
                            click,
                        )),
                );
            }
            panel = panel.child(rows);
        } else {
            panel = panel.child(empty_hint("Policy settings are not loaded yet."));
        }
        panel = panel.child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .child(section_title("Session grants"))
                .child(button(
                    "clear-grants",
                    "Clear all",
                    ERROR,
                    clear_grants_click,
                )),
        );
        if grants.is_empty() {
            panel = panel.child(empty_hint("No session \"always allow\" grants."));
        } else {
            let mut list = div().flex().flex_col().gap_1();
            for (tool, risk) in grants {
                let tool_name = tool.clone();
                let click = cx.listener(move |view: &mut HiloView, _: &ClickEvent, _window, cx| {
                    view.revoke_grant(tool_name.clone(), risk, cx);
                });
                list = list.child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .p_2()
                        .rounded_md()
                        .bg(rgb(SURFACE))
                        .child(format!("{tool} · {}", risk_label(risk)))
                        .child(button(format!("revoke-{tool}"), "Revoke", ERROR, click)),
                );
            }
            panel = panel.child(list);
        }
        panel = panel.child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .child(section_title("Persistent rules"))
                .child(button("clear-rules", "Clear all", ERROR, clear_rules_click)),
        );
        if rules.is_empty() {
            panel = panel.child(empty_hint("No persistent permission rules in config."));
        } else {
            let mut list = div().flex().flex_col().gap_1();
            for (tool, risk) in rules {
                let tool_name = tool.clone();
                let click = cx.listener(move |view: &mut HiloView, _: &ClickEvent, _window, cx| {
                    view.revoke_rule(tool_name.clone(), risk, cx);
                });
                list = list.child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .p_2()
                        .rounded_md()
                        .bg(rgb(SURFACE))
                        .child(format!("{tool} · {}", risk_label(risk)))
                        .child(button(format!("remove-{tool}"), "Remove", ERROR, click)),
                );
            }
            panel = panel.child(list);
        }
        panel
    }

    fn render_git_panel(&self) -> Div {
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
                        files = files.child(
                            div()
                                .flex()
                                .flex_row()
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
                                        .child(file.path),
                                ),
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
                    .border_color(rgb(SURFACE))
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

    fn render_desktop_panel(&self, cx: &mut Context<Self>) -> Div {
        let snapshot = self.chat().desktop.clone();
        let refresh_click = cx.listener(|view: &mut HiloView, _: &ClickEvent, _window, cx| {
            let mut chat = view.chat();
            chat.desktop.loading = true;
            drop(chat);
            view.load_desktop(None);
            cx.notify();
        });
        let mut panel = div().flex().flex_col().gap_3();
        panel = panel.child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .child(section_title("Permissions"))
                .child(button("desktop-refresh", "Refresh", ACCENT, refresh_click)),
        );
        if snapshot.loading {
            panel = panel.child(empty_hint("Loading desktop state…"));
        }
        if let Some(error) = snapshot.error.clone() {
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
        }
        let permissions = snapshot.permission_lines();
        if permissions.is_empty() {
            panel = panel.child(empty_hint("Permission status not available yet."));
        } else {
            let mut rows = div().flex().flex_col().gap_1();
            for (label, granted) in permissions {
                rows = rows.child(
                    div()
                        .flex()
                        .flex_row()
                        .gap_2()
                        .text_sm()
                        .child(
                            div()
                                .text_color(rgb(if granted { OK } else { ERROR }))
                                .child(if granted { "✓" } else { "✗" }),
                        )
                        .child(div().text_color(rgb(TEXT)).child(label)),
                );
            }
            panel = panel.child(rows);
        }
        panel = panel.child(section_title("On-screen windows"));
        if snapshot.windows.is_empty() {
            panel = panel.child(empty_hint(
                "No windows listed. Accessibility/CoreGraphics access may be missing.",
            ));
        } else {
            let mut windows = div().flex().flex_col().gap_1();
            for window in &snapshot.windows {
                let id = window.id;
                let observe_click =
                    cx.listener(move |view: &mut HiloView, _: &ClickEvent, _window, cx| {
                        view.observe_desktop_window(id, cx);
                    });
                windows = windows.child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .p_2()
                        .rounded_md()
                        .bg(rgb(SURFACE))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap_0p5()
                                .flex_1()
                                .child(
                                    div()
                                        .text_sm()
                                        .font_weight(gpui::FontWeight::BOLD)
                                        .text_color(rgb(TEXT))
                                        .truncate()
                                        .child(format!(
                                            "{} — {}",
                                            window.app,
                                            if window.title.trim().is_empty() {
                                                "(untitled)"
                                            } else {
                                                window.title.as_str()
                                            }
                                        )),
                                )
                                .child(div().text_xs().text_color(rgb(SUBTLE)).child(format!(
                                    "#{} · pid {} · {:.0}×{:.0}",
                                    window.id,
                                    window.pid,
                                    window.bounds.width,
                                    window.bounds.height
                                ))),
                        )
                        .child(button(
                            format!("observe-window-{id}"),
                            "Observe",
                            ACCENT,
                            observe_click,
                        )),
                );
            }
            panel = panel.child(windows);
        }
        if let Some(observation) = snapshot.observation {
            panel = panel.child(section_title(&format!(
                "Observation: {} — {}",
                observation.window.app,
                if observation.window.title.trim().is_empty() {
                    "(untitled)"
                } else {
                    observation.window.title.as_str()
                }
            )));
            if !observation.text.trim().is_empty() {
                panel = panel.child(
                    div()
                        .w_full()
                        .p_2()
                        .rounded_md()
                        .bg(rgb(CODE_BG))
                        .text_sm()
                        .text_color(rgb(TEXT))
                        .child(observation.text),
                );
            }
            if observation.text_truncated {
                panel = panel.child(empty_hint(
                    "Visible text reached the observation character budget and was truncated.",
                ));
            }
            panel = panel.child(section_title(&format!(
                "Interactive elements ({})",
                observation.elements.len()
            )));
            let mut elements = div().flex().flex_col().gap_1();
            let element_count = observation.elements.len();
            let elements_truncated = observation.elements_truncated;
            for element in observation.elements {
                elements = elements.child(
                    div()
                        .flex()
                        .flex_row()
                        .gap_2()
                        .text_sm()
                        .child(
                            div()
                                .w(px(34.))
                                .text_color(rgb(SUBTLE))
                                .child(format!("#{}", element.index)),
                        )
                        .child(
                            div()
                                .w(px(130.))
                                .text_color(rgb(ACCENT))
                                .child(element.role),
                        )
                        .child(
                            div()
                                .flex_1()
                                .text_color(rgb(if element.enabled { TEXT } else { SUBTLE }))
                                .child(match element.value {
                                    Some(value) if !value.trim().is_empty() => {
                                        format!("{} = {}", element.label, value)
                                    }
                                    _ => element.label,
                                }),
                        ),
                );
            }
            if element_count == 0 {
                panel = panel.child(empty_hint("No interactive elements reported."));
            } else {
                panel = panel.child(elements);
                if elements_truncated {
                    panel = panel.child(empty_hint(
                        "Interactive elements reached the observation budget and were truncated.",
                    ));
                }
            }
        }
        panel
    }

    fn render_find_panel(&self) -> Div {
        let query = self.chat().find_query.clone();
        let mut panel = div().flex().flex_col().gap_2();
        if query.trim().is_empty() {
            return panel.child(empty_hint(
                "Type /find <text> to list matching transcript entries.",
            ));
        }
        let matches = self.transcript_matches(&query);
        panel = panel.child(div().text_sm().text_color(rgb(SUBTLE)).child(format!(
            "{} match(es) for \"{}\"",
            matches.len(),
            query
        )));
        if matches.is_empty() {
            return panel.child(empty_hint("No matching entries in the visible transcript."));
        }
        let mut list = div().flex().flex_col().gap_1();
        for (index, role, text) in matches {
            list = list.child(
                div()
                    .w_full()
                    .p_2()
                    .rounded_md()
                    .bg(rgb(SURFACE))
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(ACCENT))
                            .child(format!("#{} · {role}", index + 1)),
                    )
                    .child(div().text_sm().text_color(rgb(TEXT)).child(text)),
            );
        }
        panel.child(list)
    }

    fn transcript_matches(&self, query: &str) -> Vec<(usize, &'static str, String)> {
        let needle = query.trim().to_ascii_lowercase();
        let mut matches = Vec::new();
        for (index, entry) in self.chat().transcript.entries().iter().enumerate() {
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
            if text.to_ascii_lowercase().contains(&needle) {
                matches.push((index, role, truncate(&text, 500)));
            }
        }
        matches
    }

    fn render_approval(&self, info: ApprovalInfo, cx: &mut Context<Self>) -> Div {
        let allow = cx.listener(move |view: &mut HiloView, _: &ClickEvent, _window, cx| {
            view.respond_approval(ApprovalDecision::Allow, cx);
        });
        let always = cx.listener(move |view: &mut HiloView, _: &ClickEvent, _window, cx| {
            view.respond_approval(ApprovalDecision::AlwaysAllow, cx);
        });
        let always_persistent =
            cx.listener(move |view: &mut HiloView, _: &ClickEvent, _window, cx| {
                view.respond_approval(ApprovalDecision::AlwaysAllowPersistent, cx);
            });
        let reject = cx.listener(move |view: &mut HiloView, _: &ClickEvent, _window, cx| {
            view.respond_approval(ApprovalDecision::Reject, cx);
        });
        div()
            .w_full()
            .p_3()
            .bg(rgb(SURFACE))
            .border_t_1()
            .border_color(rgb(WARN))
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .font_weight(gpui::FontWeight::BOLD)
                    .text_color(rgb(WARN))
                    .child(format!("Approval required: {}", info.tool_name)),
            )
            .child(div().child(info.summary.clone()))
            .child(
                div()
                    .text_color(rgb(SUBTLE))
                    .child(format!("{} · risk {}", info.working_dir, info.risk)),
            )
            .when_some(info.ui_detail.clone(), |this, detail| {
                this.child(div().text_color(rgb(TEXT)).child(detail))
            })
            .child(div().text_color(rgb(SUBTLE)).child(info.arguments))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap_2()
                    .child(button("approve-once", "Allow once (y)", OK, allow))
                    .child(button("approve-always", "Always allow (a)", OK, always))
                    .child(button(
                        "approve-persistent",
                        "Always allow & save (p)",
                        WARN,
                        always_persistent,
                    ))
                    .child(button("reject", "Reject (n)", ERROR, reject)),
            )
    }

    fn render_question(&self, request: &QuestionRequest, cx: &mut Context<Self>) -> Div {
        let skip = cx.listener(move |view: &mut HiloView, _: &ClickEvent, _window, cx| {
            view.dismiss_question(cx);
        });
        let submit = cx.listener(move |view: &mut HiloView, _: &ClickEvent, _window, cx| {
            view.submit_question(cx);
        });

        let mut modal = div()
            .w_full()
            .p_3()
            .bg(rgb(SURFACE))
            .border_t_1()
            .border_color(rgb(ACCENT))
            .flex()
            .flex_col()
            .gap_2();

        if request.questions.is_empty() {
            modal = modal.child(div().child("Question"));
        }

        for (q_index, question) in request.questions.iter().enumerate() {
            modal = modal.child(
                div().flex().flex_col().gap_1().child(
                    div()
                        .font_weight(gpui::FontWeight::BOLD)
                        .child(format!("{}: {}", question.header, question.question)),
                ),
            );
            for (option_index, option) in question.options.iter().enumerate() {
                let label = option.label.clone();
                let checked = self
                    .question_selected
                    .get(q_index)
                    .is_some_and(|selected| selected.iter().any(|item| item == &label));
                let marker = if checked { "●" } else { "○" };
                let title = if let Some(description) = &option.description {
                    format!("{marker} {} — {description}", option.label)
                } else {
                    format!("{marker} {}", option.label)
                };
                let multi = question.multi_select;
                let click_label = label.clone();
                let on_click =
                    cx.listener(move |view: &mut HiloView, _: &ClickEvent, _window, cx| {
                        view.toggle_question_option(q_index, click_label.clone(), multi, cx);
                    });
                modal = modal.child(button(
                    format!("question-{q_index}-option-{option_index}"),
                    &title,
                    if checked { ACCENT } else { TEXT },
                    on_click,
                ));
            }
            if question.allow_custom {
                let editing = self.question_editing == Some(q_index);
                let custom = self
                    .question_custom
                    .get(q_index)
                    .map(String::as_str)
                    .unwrap_or_default();
                let label = if editing {
                    format!("Custom answer: {custom}▌ (Enter to save)")
                } else if custom.trim().is_empty() {
                    "Custom answer…".to_string()
                } else {
                    format!("Custom: {custom}")
                };
                let on_custom =
                    cx.listener(move |view: &mut HiloView, _: &ClickEvent, _window, cx| {
                        view.question_editing = Some(q_index);
                        cx.notify();
                    });
                modal = modal.child(button(
                    format!("question-{q_index}-custom"),
                    &label,
                    if editing { ACCENT } else { TEXT },
                    on_custom,
                ));
            }
        }

        modal
            .child(
                div()
                    .text_color(rgb(SUBTLE))
                    .child("Select an option, then Submit. Esc skips."),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap_2()
                    .child(button("question-submit", "Submit", OK, submit))
                    .child(button("question-skip", "Skip", SUBTLE, skip)),
            )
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
    chat.skill_names = resources
        .skills
        .into_iter()
        .map(|skill| skill.name)
        .collect();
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

fn printable_char(keystroke: &gpui::Keystroke) -> Option<&str> {
    let ch = keystroke
        .key_char
        .as_deref()
        .filter(|value| !value.is_empty())
        .or_else(|| (keystroke.key.chars().count() == 1).then_some(keystroke.key.as_str()));
    ch.filter(|value| value.chars().all(|character| !character.is_control()))
}

fn truncate(text: &str, max: usize) -> String {
    if text.chars().count() > max {
        let short: String = text.chars().take(max).collect();
        format!("{short}…")
    } else {
        text.to_string()
    }
}

fn project_basename(path: &str) -> String {
    std::path::Path::new(path)
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| path.to_string())
}

fn policy_setting_label(index: usize) -> &'static str {
    match index {
        0 => "allow repository reads",
        1 => "allow repository writes",
        2 => "auto-approve shell commands",
        3 => "auto-approve destructive commands",
        _ => "policy",
    }
}

fn risk_label(risk: Risk) -> &'static str {
    match risk {
        Risk::ReadOnly => "read-only",
        Risk::RepositoryWrite => "repo write",
        Risk::Shell => "shell",
        Risk::Destructive => "destructive",
        Risk::External => "external",
    }
}

fn suggestion_text(usage: &str) -> String {
    let first = usage.split_whitespace().next().unwrap_or(usage);
    if usage.contains('[') || usage.contains('<') {
        format!("{first} ")
    } else {
        first.to_string()
    }
}

fn section_title(text: &str) -> Div {
    div()
        .pb_1()
        .text_xs()
        .font_weight(gpui::FontWeight::BOLD)
        .text_color(rgb(SUBTLE))
        .child(text.to_uppercase())
}

fn empty_hint(text: &str) -> Div {
    div()
        .w_full()
        .p_2()
        .rounded_md()
        .bg(rgb(SURFACE))
        .text_sm()
        .text_color(rgb(SUBTLE))
        .child(text.to_string())
}

impl Render for HiloView {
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

        let transcript = div()
            .id("transcript")
            .flex_1()
            .overflow_y_scroll()
            .track_scroll(&self.scroll_handle)
            .p_3()
            .flex()
            .flex_col()
            .gap_2()
            .children(
                entries
                    .iter()
                    .map(|entry| self.render_entry(entry, show_reasoning, cx)),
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
        main = main.child(self.render_status_bar());
        if let Some(approval) = approval {
            main = main.child(self.render_approval(approval, cx));
        }
        if let Some(question) = &question {
            main = main.child(self.render_question(question, cx));
        }

        let mut root = div()
            .relative()
            .size_full()
            .flex()
            .flex_row()
            .bg(rgb(BG))
            .text_color(rgb(TEXT))
            .key_context("HiloView")
            .track_focus(&focus_handle)
            .on_key_down(
                cx.listener(|view: &mut HiloView, event: &KeyDownEvent, _window, cx| {
                    view.handle_key(event, cx);
                }),
            );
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

impl HiloView {
    fn handle_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        let normalized = keystroke.key.to_ascii_lowercase();
        let key = normalized.as_str();
        let (has_approval, has_question, running, panel) = {
            let chat = self.chat();
            (
                chat.approval.is_some(),
                chat.question.is_some(),
                chat.running,
                chat.panel,
            )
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
            match key {
                "k" | "p" => {
                    self.chat().toggle_panel(Panel::Help);
                    cx.notify();
                }
                "b" => {
                    let mut chat = self.chat();
                    chat.sidebar_open = !chat.sidebar_open;
                    drop(chat);
                    cx.notify();
                }
                "t" => {
                    let mut chat = self.chat();
                    chat.show_reasoning = !chat.show_reasoning;
                    drop(chat);
                    cx.notify();
                }
                "1" => self.open_sessions(None, cx),
                "2" => self.open_models(None, cx),
                "3" => self.open_git(cx),
                "4" => {
                    if !running {
                        self.refresh_permissions();
                        self.chat().open_panel(Panel::Permissions);
                        cx.notify();
                    }
                }
                "5" => {
                    if !running {
                        self.open_desktop(cx);
                    }
                }
                "6" => {
                    self.refresh_permissions();
                    self.chat().open_panel(Panel::Status);
                    cx.notify();
                }
                "7" => {
                    self.chat().open_panel(Panel::Help);
                    cx.notify();
                }
                _ => {}
            }
            return;
        }

        if panel != Panel::None {
            if key == "escape" {
                self.close_panel(cx);
            }
            return;
        }

        if key == "enter" {
            if keystroke.modifiers.alt || keystroke.modifiers.shift {
                if running {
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
            return;
        }
        match key {
            "escape" => {
                if running {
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
                    cx.notify();
                }
            }
            "backspace" => {
                self.composer.press(SpecialKey::Backspace);
                cx.notify();
            }
            "delete" => {
                self.composer.press(SpecialKey::Delete);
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
                    cx.notify();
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

fn button(
    id: impl Into<ElementId>,
    label: &str,
    color: u32,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .px_3()
        .py_1()
        .rounded_md()
        .bg(rgb(SURFACE))
        .text_color(rgb(color))
        .cursor_pointer()
        .on_click(on_click)
        .child(label.to_string())
}

fn nav_button(
    id: impl Into<ElementId>,
    label: &str,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .w_full()
        .px_2()
        .py_1()
        .rounded_md()
        .bg(rgb(SIDEBAR))
        .text_color(rgb(TEXT))
        .text_sm()
        .cursor_pointer()
        .on_click(on_click)
        .child(label.to_string())
}

/// Launch the GPUI window. Blocks until it closes.
pub fn launch(
    core: CoreApp,
    session: Session,
    state: Arc<Mutex<ChatState>>,
    tokio: Handle,
) -> Result<()> {
    let core = Arc::new(core);
    application()
        .with_quit_mode(gpui::QuitMode::LastWindowClosed)
        .run(move |cx: &mut App| {
            let bounds = Bounds::centered(None, size(px(1120.0), px(740.0)), cx);
            let core = Arc::clone(&core);
            let state = Arc::clone(&state);
            let tokio = tokio.clone();
            cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    ..Default::default()
                },
                move |window, cx| {
                    let view = cx.new(|cx| {
                        HiloView::new(
                            Arc::clone(&core),
                            session.clone(),
                            Arc::clone(&state),
                            tokio.clone(),
                            cx,
                        )
                    });
                    let focus_handle = view.read(cx).focus_handle.clone();
                    window.focus(&focus_handle, cx);
                    view
                },
            )
            .detach_and_log_err(cx);
            cx.activate(true);
        });
    Ok(())
}
