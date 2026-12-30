//! Reducer from [`GuiEvent`]s to transcript mutations and view state.
//!
//! Pure logic, unit-tested without GPUI. The view applies the returned
//! actions after draining the channel.

use std::collections::{HashMap, VecDeque};

use tokio::sync::oneshot;

use super::channel::GuiEvent;
use super::transcript::Transcript;
use crate::commands::ResourceTab;
use crate::rename_dialog::ForkEntry;
use hilo_core::agent::CompactionOutcome;
use hilo_core::app::EndpointSummary;
use hilo_core::config::EditableSettings;
use hilo_core::interaction::{QuestionRequest, QuestionResponse};
use hilo_core::mcp::McpToolSummary;
use hilo_core::permission::ApprovalDecision;
use hilo_core::project::git::GitStatus;
use hilo_core::session::{Session, SessionMeta, SessionMetrics};
use hilo_core::subagent::SubagentTaskSummary;
use hilo_core::tools::Risk;
use hilo_search::filters;
use hilo_settings::model::DesktopSnapshot;
use hilo_shared::composer::Composer;

/// View-level state the reducer updates alongside the transcript.
#[derive(Debug, Default)]
pub struct ChatState {
    pub transcript: Transcript,
    /// Latest session snapshot returned by the agent runtime.
    pub session: Option<Session>,
    /// True while an agent turn is running.
    pub running: bool,
    /// True while context compaction is running.
    pub compacting: bool,
    /// Live token usage from the most recent model request.
    pub usage: Option<hilo_core::provider::TokenUsage>,
    /// Active approval modal, if any.
    pub approval: Option<super::channel::ApprovalInfo>,
    /// Oneshot responder for the active approval modal.
    pub approval_responder: Option<oneshot::Sender<ApprovalDecision>>,
    /// Active question modal, if any.
    pub question: Option<QuestionRequest>,
    /// Oneshot responder for the active question modal.
    pub question_responder: Option<oneshot::Sender<Option<QuestionResponse>>>,
    /// Steering messages submitted while a turn was running and not yet
    /// delivered by the agent. The agent preempts current work to deliver them
    /// immediately.
    pub pending_steering: Vec<String>,
    /// Follow-up prompts waiting for the current turn to finish.
    pub queued_followups: VecDeque<String>,
    /// Latest turn outcome summary, shown in the status bar.
    pub status: Option<String>,
    /// Active project directory, shown in the header and sidebar.
    pub project: String,
    /// Current git branch, when the project is inside a repository.
    pub project_branch: Option<String>,
    /// Active session endpoint and model labels.
    pub endpoint: String,
    pub model: String,
    pub session_title: Option<String>,
    /// Saved sessions for the project (sidebar and session picker).
    pub sessions: Vec<SessionMeta>,
    /// Configured endpoints (model picker and status panel).
    pub endpoints: Vec<EndpointSummary>,
    /// Models reported by the endpoint currently being inspected.
    pub models: Vec<String>,
    pub models_endpoint: Option<String>,
    pub models_loading: bool,
    pub models_error: Option<String>,
    /// Maximum context window for the active endpoint/model, when known.
    pub context_window: Option<usize>,
    /// Cumulative completed-turn metrics for the active session.
    pub session_metrics: SessionMetrics,
    /// Whether model reasoning rows are visible in the transcript.
    pub show_reasoning: bool,
    /// Whether the left sidebar is visible.
    pub sidebar_open: bool,
    /// Active modal panel.
    pub panel: Panel,
    /// Editable permission policy for the Permissions panel.
    pub permission_settings: Option<EditableSettings>,
    /// Session-scoped "always allow" grants.
    pub permission_grants: Vec<(String, Risk)>,
    /// Persistent config-level permission rules.
    pub persistent_rules: Vec<(String, Risk)>,
    /// Latest working-tree status and diff for the Git panel.
    pub git_status: Option<GitStatus>,
    pub git_diff: Option<String>,
    /// Read-only desktop observation state for the Desktop panel.
    pub desktop: DesktopSnapshot,
    /// Submitted prompt history and the current recall cursor.
    pub prompt_history: Vec<String>,
    pub history_index: Option<usize>,
    pub history_draft: String,
    /// Live query used by the transcript Find panel.
    pub find_input: Composer,
    /// Loaded project resources summary for the Status panel.
    pub resource_sources: usize,
    pub skill_names: Vec<String>,
    pub skills: Vec<(String, String)>,
    /// Project-relative files offered by `@file` completion.
    pub project_files: Vec<String>,
    /// Session picker filter/selection state.
    pub session_filter: Composer,
    pub session_filtering: bool,
    pub session_selected: usize,
    pub session_delete_confirm: Option<String>,
    pub session_snippets: HashMap<String, String>,
    pub session_search_query: Option<String>,
    /// Inline rename dialog target: `None` renames the active session,
    /// `Some(id)` renames a saved session from the picker.
    pub rename_target: Option<String>,
    pub rename_input: Composer,
    /// Model picker filter/selection state.
    pub models_filter: Composer,
    pub models_filtering: bool,
    pub model_selected: usize,
    /// Keyboard selection inside the Permissions panel.
    pub permission_selected: usize,
    pub permission_status: Option<String>,
    /// Fork picker rows and selection.
    pub fork_entries: Vec<ForkEntry>,
    pub fork_selected: usize,
    /// Background subagent task snapshots.
    pub tasks: Vec<SubagentTaskSummary>,
    pub tasks_selected: usize,
    /// MCP catalog and resource panel state.
    pub mcp_items: Vec<McpToolSummary>,
    pub mcp_loading: bool,
    pub mcp_error: Option<String>,
    pub mcp_selected: usize,
    pub resource_tab: ResourceTab,
    pub resource_filter: Composer,
    pub resource_filtering: bool,
    /// Editable settings draft for the Settings panel.
    pub settings_draft: Option<EditableSettings>,
    pub settings_selected: usize,
    pub settings_editing: Option<Composer>,
    pub settings_status: Option<String>,
    /// Self-update progress for `/update`.
    pub update_busy: bool,
    pub update_progress: Option<String>,
}

/// Modal surface shown above the chat view.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Panel {
    #[default]
    None,
    Help,
    Sessions,
    Models,
    Permissions,
    Git,
    Status,
    Desktop,
    Find,
    Rename,
    Fork,
    Tasks,
    Resources,
    Settings,
}

/// Side effects the view must perform after applying an event.
#[derive(Debug, PartialEq, Eq)]
pub enum Action {
    None,
    /// The transcript grew; scroll to the tail.
    ScrollToEnd,
    /// A modal appeared; focus it.
    FocusModal,
    /// A modal closed; return focus to the composer.
    FocusComposer,
    /// A turn finished; update the session from the event.
    TurnFinished,
    /// The turn failed or was cancelled with undelivered steering messages;
    /// return them to the editor.
    RestoreSteering,
}

impl ChatState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn open_panel(&mut self, panel: Panel) {
        self.panel = panel;
        self.session_delete_confirm = None;
        self.session_filtering = false;
        self.models_filtering = false;
        self.resource_filtering = false;
        if panel != Panel::Settings {
            self.settings_editing = None;
            self.settings_status = None;
        }
        self.clamp_selections();
    }

    pub fn close_panel(&mut self) {
        self.panel = Panel::None;
        self.session_delete_confirm = None;
        self.session_filtering = false;
        self.models_filtering = false;
        self.resource_filtering = false;
        self.settings_editing = None;
        self.settings_status = None;
        self.settings_draft = None;
    }

    /// Saved sessions matching the current picker filter, preserving order.
    pub fn filtered_sessions(&self) -> Vec<SessionMeta> {
        filters::filter_sessions(&self.sessions, self.session_filter.text())
    }

    /// Models reported by the active endpoint matching the picker filter.
    pub fn filtered_models(&self) -> Vec<String> {
        filters::filter_models(&self.models, self.models_filter.text())
    }

    /// MCP tools matching the resources filter.
    pub fn filtered_mcp(&self) -> Vec<McpToolSummary> {
        filters::filter_mcp(&self.mcp_items, self.resource_filter.text())
    }

    /// Skills matching the resources filter.
    pub fn filtered_skills(&self) -> Vec<(String, String)> {
        filters::filter_skills(&self.skills, self.resource_filter.text())
    }

    /// Number of rows in the Permissions panel: four policy toggles plus
    /// session grants and persistent rules.
    pub fn permission_row_count(&self) -> usize {
        4 + self.permission_grants.len() + self.persistent_rules.len()
    }

    pub fn clamp_selections(&mut self) {
        let sessions = self.filtered_sessions().len();
        self.session_selected = self.session_selected.min(sessions.saturating_sub(1));
        let models = self.filtered_models().len();
        self.model_selected = self.model_selected.min(models.saturating_sub(1));
        let permissions = self.permission_row_count();
        self.permission_selected = self.permission_selected.min(permissions.saturating_sub(1));
        self.tasks_selected = self.tasks_selected.min(self.tasks.len().saturating_sub(1));
        let resources = match self.resource_tab {
            ResourceTab::Mcp => self.filtered_mcp().len(),
            ResourceTab::Skills => self.filtered_skills().len(),
        };
        self.mcp_selected = self.mcp_selected.min(resources.saturating_sub(1));
        self.fork_selected = self
            .fork_selected
            .min(self.fork_entries.len().saturating_sub(1));
    }

    pub fn toggle_panel(&mut self, panel: Panel) {
        self.panel = if self.panel == panel {
            Panel::None
        } else {
            panel
        };
    }

    /// Update header fields from the session snapshot stored in the state.
    pub fn sync_session_meta(&mut self) {
        let Some(session) = self.session.as_ref() else {
            return;
        };
        self.endpoint = session.meta.endpoint.clone();
        self.model = session.meta.model.clone();
        self.session_title = session.meta.title.clone();
        self.session_metrics = session.meta.metrics.clone();
        self.prompt_history = session.meta.prompt_history.clone();
        self.history_index = None;
    }

    /// Remember a submitted prompt for Up/Down recall.
    pub fn record_prompt(&mut self, prompt: &str) {
        if self.prompt_history.last().map(String::as_str) == Some(prompt) {
            return;
        }
        self.prompt_history.push(prompt.to_string());
        self.history_index = None;
        self.history_draft.clear();
    }

    /// Recall an older prompt. Returns `None` when already at the oldest item.
    pub fn history_previous(&mut self, draft: &str) -> Option<String> {
        if self.prompt_history.is_empty() {
            return None;
        }
        let next = match self.history_index {
            None => {
                self.history_draft = draft.to_string();
                self.prompt_history.len() - 1
            }
            Some(0) => return None,
            Some(index) => index - 1,
        };
        self.history_index = Some(next);
        self.prompt_history.get(next).cloned()
    }

    /// Recall a newer prompt, restoring the draft after the newest item.
    pub fn history_next(&mut self) -> Option<String> {
        let index = self.history_index?;
        if index + 1 >= self.prompt_history.len() {
            self.history_index = None;
            return Some(std::mem::take(&mut self.history_draft));
        }
        self.history_index = Some(index + 1);
        self.prompt_history.get(index + 1).cloned()
    }

    /// Track one steering message sent to the active turn. The agent preempts
    /// the in-flight stream or tool and delivers the message immediately.
    pub fn queue_steering(&mut self, text: String) {
        self.pending_steering.push(text);
        self.status = Some(format!(
            "sending now · interrupting current step ({} pending)",
            self.pending_steering.len()
        ));
    }

    /// Queue a follow-up prompt to send when the active turn finishes.
    pub fn queue_followup(&mut self, text: String) {
        self.queued_followups.push_back(text);
        self.status = Some(format!(
            "queued follow-up ({} waiting) · will send when the current task ends",
            self.queued_followups.len()
        ));
    }

    /// Remove and return the next queued follow-up prompt.
    pub fn pop_followup(&mut self) -> Option<String> {
        self.queued_followups.pop_front()
    }

    /// Remove and return undelivered steering messages.
    pub fn take_pending_steering(&mut self) -> Vec<String> {
        std::mem::take(&mut self.pending_steering)
    }

    /// Apply one agent event. Returns the action the view should take.
    pub fn apply(&mut self, event: GuiEvent) -> Action {
        match event {
            GuiEvent::Reasoning(text) => {
                let appended = self.transcript.append_reasoning_text(&text);
                if appended {
                    Action::ScrollToEnd
                } else {
                    Action::None
                }
            }
            GuiEvent::Text(text) => {
                let appended = self.transcript.append_assistant_text(&text);
                if appended {
                    Action::ScrollToEnd
                } else {
                    Action::None
                }
            }
            GuiEvent::ResponseAccepted => {
                self.transcript.finalize_streaming();
                Action::None
            }
            GuiEvent::SteeringDelivered(text) => {
                if let Some(position) = self
                    .pending_steering
                    .iter()
                    .position(|pending| pending == &text)
                {
                    self.pending_steering.remove(position);
                }
                self.transcript.finalize_streaming();
                self.transcript
                    .push(super::transcript::Entry::User { text });
                self.status = Some("sent · working…".into());
                Action::ScrollToEnd
            }
            GuiEvent::AttemptDiscarded => {
                self.transcript.discard_streaming();
                Action::None
            }
            GuiEvent::ReasoningDiscarded => {
                self.transcript.discard_duplicate_reasoning();
                Action::None
            }
            GuiEvent::Usage(usage) => {
                self.usage = Some(usage);
                Action::None
            }
            GuiEvent::ToolPending {
                id,
                name,
                args,
                scope,
                ..
            } => {
                self.transcript.upsert_tool(
                    &id,
                    &name,
                    &args,
                    scope.depth,
                    super::transcript::ToolStatus::Pending,
                );
                Action::ScrollToEnd
            }
            GuiEvent::ToolStart {
                id,
                name,
                args,
                scope,
            } => {
                self.transcript.upsert_tool(
                    &id,
                    &name,
                    &args,
                    scope.depth,
                    super::transcript::ToolStatus::Running,
                );
                Action::ScrollToEnd
            }
            GuiEvent::ToolResult {
                id,
                is_error,
                preview,
                ..
            } => {
                let status = if is_error {
                    super::transcript::ToolStatus::Error
                } else {
                    super::transcript::ToolStatus::Done
                };
                self.transcript.finish_tool(&id, status, Some(preview));
                Action::ScrollToEnd
            }
            GuiEvent::ToolCancelled { id, .. } => {
                self.transcript
                    .finish_tool(&id, super::transcript::ToolStatus::Cancelled, None);
                Action::ScrollToEnd
            }
            GuiEvent::CompactionStarted => {
                self.compacting = true;
                self.transcript.push_notice("compacting context…");
                Action::ScrollToEnd
            }
            GuiEvent::AutoCompactionFinished(outcome) => {
                self.compacting = false;
                self.transcript
                    .push_notice(format!("compacted {} entries", outcome.entries_summarized));
                Action::ScrollToEnd
            }
            GuiEvent::AutoCompactionFailed(message) => {
                self.compacting = false;
                self.transcript
                    .push_notice(format!("compaction failed: {message}"));
                Action::ScrollToEnd
            }
            GuiEvent::Approval { info, respond } => {
                if let Some(previous) = self.approval_responder.take() {
                    let _ = previous.send(ApprovalDecision::Reject);
                }
                self.approval = Some(info);
                self.approval_responder = Some(respond);
                Action::FocusModal
            }
            GuiEvent::ApprovalClosed { request_id } => {
                if self
                    .approval
                    .as_ref()
                    .is_some_and(|active| active.request_id == request_id)
                {
                    self.approval = None;
                    self.approval_responder = None;
                    Action::FocusComposer
                } else {
                    Action::None
                }
            }
            GuiEvent::Question { request, respond } => {
                if let Some(previous) = self.question_responder.take() {
                    let _ = previous.send(None);
                }
                self.question = Some(request);
                self.question_responder = Some(respond);
                Action::FocusModal
            }
            GuiEvent::QuestionClosed { request_id } => {
                if self
                    .question
                    .as_ref()
                    .is_some_and(|active| active.id == request_id)
                {
                    self.question = None;
                    self.question_responder = None;
                    Action::FocusComposer
                } else {
                    Action::None
                }
            }
            GuiEvent::McpLoaded(result) => {
                self.mcp_loading = false;
                match result {
                    Ok(items) => {
                        self.mcp_items = items;
                        self.mcp_error = None;
                    }
                    Err(error) => {
                        self.mcp_items.clear();
                        self.mcp_error = Some(error);
                    }
                }
                let count = match self.resource_tab {
                    ResourceTab::Mcp => self.filtered_mcp().len(),
                    ResourceTab::Skills => self.filtered_skills().len(),
                };
                self.mcp_selected = self.mcp_selected.min(count.saturating_sub(1));
                Action::None
            }
            GuiEvent::UpdateProgress(line) => {
                self.update_progress = Some(line.clone());
                self.status = Some(line);
                Action::None
            }
            GuiEvent::UpdateFinished(result) => {
                self.update_busy = false;
                self.update_progress = None;
                match result {
                    Ok(message) => {
                        self.status = Some(message.clone());
                        self.transcript
                            .push(super::transcript::Entry::Notice { text: message });
                    }
                    Err(error) => {
                        let message = format!("update failed: {error}");
                        self.status = Some(message.clone());
                        self.transcript
                            .push(super::transcript::Entry::Notice { text: message });
                    }
                }
                Action::None
            }
            GuiEvent::Finished { session, result } => {
                self.running = false;
                self.session = Some(*session);
                self.sync_session_meta();
                self.approval = None;
                self.approval_responder = None;
                self.question = None;
                self.question_responder = None;
                self.transcript.finalize_streaming();
                match result {
                    Ok(outcome) => {
                        self.status = Some(format_turn_outcome(&outcome));
                        // Steering messages that missed the final boundary are
                        // safer to run as follow-ups than to drop.
                        let pending = std::mem::take(&mut self.pending_steering);
                        self.queued_followups.extend(pending);
                        Action::TurnFinished
                    }
                    Err(error) => {
                        self.status = Some(format!("error: {error}"));
                        self.transcript.push_notice(format!("error: {error}"));
                        if self.pending_steering.is_empty() {
                            Action::TurnFinished
                        } else {
                            Action::RestoreSteering
                        }
                    }
                }
            }
            GuiEvent::CompactionFinished { session, result } => {
                self.compacting = false;
                self.running = false;
                self.session = Some(*session);
                self.sync_session_meta();
                match result {
                    Ok(outcome) => {
                        self.transcript.push_notice(compaction_notice(&outcome));
                    }
                    Err(error) => {
                        self.transcript
                            .push_notice(format!("compaction failed: {error}"));
                    }
                }
                Action::TurnFinished
            }
            GuiEvent::ModelsLoaded { endpoint, result } => {
                if self.models_endpoint.as_deref() == Some(endpoint.as_str()) {
                    self.models_loading = false;
                    match result {
                        Ok(models) => {
                            self.models = models;
                            self.models_error = None;
                        }
                        Err(error) => {
                            self.models_error = Some(error);
                        }
                    }
                }
                Action::None
            }
            GuiEvent::ContextWindowLoaded {
                endpoint,
                model,
                window,
            } => {
                if self.endpoint == endpoint && self.model == model {
                    self.context_window = window;
                }
                Action::None
            }
            GuiEvent::DesktopLoaded(snapshot) => {
                self.desktop = *snapshot;
                self.desktop.loading = false;
                Action::None
            }
        }
    }
}

fn format_turn_outcome(outcome: &hilo_core::agent::TurnOutcome) -> String {
    let usage = if outcome.total_usage.input_tokens.is_some()
        || outcome.total_usage.output_tokens.is_some()
    {
        &outcome.total_usage
    } else {
        &outcome.usage
    };
    let input = usage
        .input_tokens
        .map_or_else(|| "?".to_string(), |value| value.to_string());
    let output = usage
        .output_tokens
        .map_or_else(|| "?".to_string(), |value| value.to_string());
    format!(
        "tools: {} | tokens: {input} in / {output} out | {:.1}s",
        outcome.tool_calls,
        outcome.elapsed.as_secs_f64()
    )
}

fn compaction_notice(outcome: &CompactionOutcome) -> String {
    format!("compacted {} entries", outcome.entries_summarized)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rename_dialog::ForkEntry;
    use hilo_core::session::EntryKind;

    fn approval_event() -> GuiEvent {
        let (respond, _rx) = oneshot::channel();
        GuiEvent::Approval {
            info: super::super::channel::ApprovalInfo {
                request_id: "a1".into(),
                tool_name: "bash".into(),
                risk: "Shell".into(),
                summary: "rm -rf build".into(),
                arguments: "{}".into(),
                ui_detail: None,
                working_dir: "/tmp".into(),
            },
            respond,
        }
    }

    #[test]
    fn approval_opens_modal_and_focuses() {
        let mut state = ChatState::new();
        assert_eq!(state.apply(approval_event()), Action::FocusModal);
        assert!(state.approval.is_some());
    }

    #[test]
    fn closing_matching_approval_refocuses_composer() {
        let mut state = ChatState::new();
        state.apply(approval_event());
        let action = state.apply(GuiEvent::ApprovalClosed {
            request_id: "a1".into(),
        });
        assert_eq!(action, Action::FocusComposer);
        assert!(state.approval.is_none());
    }

    #[test]
    fn closing_stale_approval_is_ignored() {
        let mut state = ChatState::new();
        state.apply(approval_event());
        let action = state.apply(GuiEvent::ApprovalClosed {
            request_id: "other".into(),
        });
        assert_eq!(action, Action::None);
        assert!(state.approval.is_some());
    }

    #[test]
    fn discarded_attempt_clears_partial_text() {
        let mut state = ChatState::new();
        state.apply(GuiEvent::Text("partial".into()));
        state.apply(GuiEvent::AttemptDiscarded);
        assert!(state.transcript.is_empty());
    }

    #[test]
    fn finished_turn_reports_status() {
        let mut state = ChatState::new();
        state.running = true;
        let outcome = hilo_core::agent::TurnOutcome {
            text: String::new(),
            tool_calls: 2,
            usage: Default::default(),
            total_usage: Default::default(),
            context_tokens: None,
            elapsed: std::time::Duration::from_secs(3),
        };
        let action = state.apply(GuiEvent::Finished {
            session: Box::new(session_stub()),
            result: Ok(outcome),
        });
        assert_eq!(action, Action::TurnFinished);
        assert!(!state.running);
        assert!(state.status.as_deref().unwrap().contains("tools: 2"));
    }

    #[test]
    fn approval_responder_stays_live_until_view_replies() {
        let mut state = ChatState::new();
        let (respond, mut rx) = oneshot::channel();
        state.apply(GuiEvent::Approval {
            info: super::super::channel::ApprovalInfo {
                request_id: "a1".into(),
                tool_name: "bash".into(),
                risk: "Shell".into(),
                summary: "ls".into(),
                arguments: "{}".into(),
                ui_detail: None,
                working_dir: "/tmp".into(),
            },
            respond,
        });
        state.approval = None;
        let sender = state.approval_responder.take().expect("stored responder");
        sender.send(ApprovalDecision::Allow).unwrap();
        assert_eq!(rx.try_recv().unwrap(), ApprovalDecision::Allow);
    }

    #[test]
    fn closing_approval_drops_its_responder() {
        let mut state = ChatState::new();
        let (respond, mut rx) = oneshot::channel();
        state.apply(GuiEvent::Approval {
            info: super::super::channel::ApprovalInfo {
                request_id: "a1".into(),
                tool_name: "bash".into(),
                risk: "Shell".into(),
                summary: "ls".into(),
                arguments: "{}".into(),
                ui_detail: None,
                working_dir: "/tmp".into(),
            },
            respond,
        });
        assert_eq!(
            state.apply(GuiEvent::ApprovalClosed {
                request_id: "a1".into(),
            }),
            Action::FocusComposer
        );
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn replacing_an_approval_rejects_the_previous_waiter() {
        let mut state = ChatState::new();
        let (previous, mut previous_rx) = oneshot::channel();
        state.apply(GuiEvent::Approval {
            info: super::super::channel::ApprovalInfo {
                request_id: "old".into(),
                tool_name: "bash".into(),
                risk: "Shell".into(),
                summary: "ls".into(),
                arguments: "{}".into(),
                ui_detail: None,
                working_dir: "/tmp".into(),
            },
            respond: previous,
        });
        let (next, _rx) = oneshot::channel();
        state.apply(GuiEvent::Approval {
            info: super::super::channel::ApprovalInfo {
                request_id: "new".into(),
                tool_name: "edit".into(),
                risk: "Write".into(),
                summary: "edit file".into(),
                arguments: "{}".into(),
                ui_detail: None,
                working_dir: "/tmp".into(),
            },
            respond: next,
        });
        assert_eq!(previous_rx.try_recv().unwrap(), ApprovalDecision::Reject);
    }

    #[test]
    fn question_responder_stays_live_and_close_drops_it() {
        let mut state = ChatState::new();
        let (respond, mut rx) = oneshot::channel();
        let action = state.apply(GuiEvent::Question {
            request: QuestionRequest {
                id: "q1".into(),
                questions: Vec::new(),
            },
            respond,
        });
        assert_eq!(action, Action::FocusModal);
        let sender = state.question_responder.take().expect("stored responder");
        sender.send(None).unwrap();
        assert_eq!(rx.try_recv().unwrap(), None);
        assert_eq!(
            state.apply(GuiEvent::QuestionClosed {
                request_id: "q1".into(),
            }),
            Action::FocusComposer
        );
        assert!(state.question.is_none());
    }

    #[test]
    fn duplicate_reasoning_event_is_removed_from_transcript() {
        let mut state = ChatState::new();
        state.apply(GuiEvent::Reasoning("same answer".into()));
        state.apply(GuiEvent::Text("same answer".into()));
        state.apply(GuiEvent::ReasoningDiscarded);
        assert_eq!(state.transcript.len(), 1);
        assert!(matches!(
            &state.transcript.entries()[0],
            super::super::transcript::Entry::Assistant { text, .. } if text == "same answer"
        ));
    }

    #[test]
    fn response_accepted_finalizes_streaming_entries() {
        let mut state = ChatState::new();
        state.apply(GuiEvent::Text("done".into()));
        assert_eq!(state.apply(GuiEvent::ResponseAccepted), Action::None);
        assert!(matches!(
            &state.transcript.entries()[0],
            super::super::transcript::Entry::Assistant {
                streaming: false,
                ..
            }
        ));
    }

    #[test]
    fn steering_delivery_appends_user_entry_and_clears_pending() {
        let mut state = ChatState::new();
        state.queue_steering("focus on tests".into());
        assert_eq!(state.pending_steering, vec!["focus on tests"]);
        let action = state.apply(GuiEvent::SteeringDelivered("focus on tests".into()));
        assert_eq!(action, Action::ScrollToEnd);
        assert!(state.pending_steering.is_empty());
        assert_eq!(state.status.as_deref(), Some("sent · working…"));
        assert_eq!(
            state.transcript.entries().last(),
            Some(&super::super::transcript::Entry::User {
                text: "focus on tests".into()
            })
        );
    }

    #[test]
    fn undelivered_steering_becomes_followups_on_success() {
        let mut state = ChatState::new();
        state.running = true;
        state.queue_steering("late direction".into());
        let outcome = turn_outcome();
        let action = state.apply(GuiEvent::Finished {
            session: Box::new(session_stub()),
            result: Ok(outcome),
        });
        assert_eq!(action, Action::TurnFinished);
        assert!(state.pending_steering.is_empty());
        assert_eq!(state.pop_followup().as_deref(), Some("late direction"));
    }

    #[test]
    fn undelivered_steering_restores_to_editor_on_failure() {
        let mut state = ChatState::new();
        state.running = true;
        state.queue_steering("keep this direction".into());
        let action = state.apply(GuiEvent::Finished {
            session: Box::new(session_stub()),
            result: Err(hilo_core::error::HiloError::Cancelled),
        });
        assert_eq!(action, Action::RestoreSteering);
        assert_eq!(
            state.take_pending_steering(),
            vec!["keep this direction".to_string()]
        );
    }

    #[test]
    fn queued_followups_are_fifo() {
        let mut state = ChatState::new();
        state.queue_followup("first".into());
        state.queue_followup("second".into());
        assert_eq!(state.pop_followup().as_deref(), Some("first"));
        assert_eq!(state.pop_followup().as_deref(), Some("second"));
        assert!(state.pop_followup().is_none());
    }

    #[test]
    fn panels_toggle_and_close() {
        let mut state = ChatState::new();
        assert_eq!(state.panel, Panel::None);
        state.open_panel(Panel::Help);
        assert_eq!(state.panel, Panel::Help);
        state.toggle_panel(Panel::Help);
        assert_eq!(state.panel, Panel::None);
        state.toggle_panel(Panel::Desktop);
        assert_eq!(state.panel, Panel::Desktop);
        state.close_panel();
        assert_eq!(state.panel, Panel::None);
    }

    #[test]
    fn prompt_history_recalls_and_restores_draft() {
        let mut state = ChatState::new();
        state.record_prompt("first");
        state.record_prompt("first");
        state.record_prompt("second");
        assert_eq!(state.prompt_history, vec!["first", "second"]);
        assert_eq!(state.history_previous("draft").as_deref(), Some("second"));
        assert_eq!(state.history_previous("").as_deref(), Some("first"));
        assert!(state.history_previous("").is_none());
        assert_eq!(state.history_next().as_deref(), Some("second"));
        assert_eq!(state.history_next().as_deref(), Some("draft"));
        assert!(state.history_next().is_none());
    }

    #[test]
    fn model_load_events_only_apply_to_the_active_endpoint() {
        let mut state = ChatState::new();
        state.models_endpoint = Some("local".into());
        state.models_loading = true;
        state.apply(GuiEvent::ModelsLoaded {
            endpoint: "other".into(),
            result: Ok(vec!["other-model".into()]),
        });
        assert!(state.models_loading);
        assert!(state.models.is_empty());
        state.apply(GuiEvent::ModelsLoaded {
            endpoint: "local".into(),
            result: Ok(vec!["qwen".into()]),
        });
        assert!(!state.models_loading);
        assert_eq!(state.models, vec!["qwen".to_string()]);
        state.apply(GuiEvent::ModelsLoaded {
            endpoint: "local".into(),
            result: Err("offline".into()),
        });
        assert_eq!(state.models_error.as_deref(), Some("offline"));
    }

    #[test]
    fn context_window_event_updates_only_matching_model() {
        let mut state = ChatState::new();
        state.endpoint = "local".into();
        state.model = "qwen".into();
        state.apply(GuiEvent::ContextWindowLoaded {
            endpoint: "local".into(),
            model: "other".into(),
            window: Some(1000),
        });
        assert!(state.context_window.is_none());
        state.apply(GuiEvent::ContextWindowLoaded {
            endpoint: "local".into(),
            model: "qwen".into(),
            window: Some(32768),
        });
        assert_eq!(state.context_window, Some(32768));
    }

    #[test]
    fn desktop_snapshot_replaces_loading_state() {
        let mut state = ChatState::new();
        state.desktop.loading = true;
        let snapshot = hilo_settings::model::DesktopSnapshot {
            loading: true,
            error: Some("permission required".into()),
            ..Default::default()
        };
        state.apply(GuiEvent::DesktopLoaded(Box::new(snapshot)));
        assert!(!state.desktop.loading);
        assert_eq!(state.desktop.error.as_deref(), Some("permission required"));
    }

    #[test]
    fn compaction_finished_clears_running_and_compacting() {
        let mut state = ChatState::new();
        state.running = true;
        state.compacting = true;
        state.apply(GuiEvent::CompactionFinished {
            session: Box::new(session_stub()),
            result: Ok(hilo_core::agent::CompactionOutcome {
                summary: "summary".into(),
                entries_summarized: 3,
                usage: Default::default(),
            }),
        });
        assert!(!state.running);
        assert!(!state.compacting);
    }

    #[test]
    fn session_filter_matches_title_id_and_model() {
        let dir = tempfile::tempdir().unwrap();
        let mut first =
            hilo_core::session::SessionMeta::new(dir.path().to_path_buf(), "local", "qwen3");
        first.id = "aaaa1111".into();
        first.title = Some("Fix parser".into());
        let mut second =
            hilo_core::session::SessionMeta::new(dir.path().to_path_buf(), "cloud", "gpt");
        second.id = "bbbb2222".into();
        let mut state = ChatState::new();
        state.sessions = vec![first, second];
        state.session_filter.set_text("cloud".into());
        let matches = state.filtered_sessions();
        assert_eq!(matches.len(), 1);
        assert_eq!(matches[0].id, "bbbb2222");
        state.session_filter.set_text("parser".into());
        assert_eq!(state.filtered_sessions()[0].id, "aaaa1111");
        state.session_filter.clear();
        assert_eq!(state.filtered_sessions().len(), 2);
    }

    #[test]
    fn model_filter_matches_substring() {
        let mut state = ChatState::new();
        state.models = vec!["qwen3:8b".into(), "llama3:70b".into()];
        assert_eq!(state.filtered_models().len(), 2);
        state.models_filter.set_text("llama".into());
        assert_eq!(state.filtered_models(), vec!["llama3:70b".to_string()]);
    }

    #[test]
    fn permission_row_count_includes_policy_and_rules() {
        let mut state = ChatState::new();
        assert_eq!(state.permission_row_count(), 4);
        state.permission_grants.push(("bash".into(), Risk::Shell));
        state.persistent_rules.push(("read".into(), Risk::ReadOnly));
        assert_eq!(state.permission_row_count(), 6);
        state.permission_selected = 99;
        state.clamp_selections();
        assert_eq!(state.permission_selected, 5);
    }

    #[test]
    fn fork_entries_keep_entry_indices_and_preview() {
        let dir = tempfile::tempdir().unwrap();
        let store = hilo_core::session::SessionStore::new(dir.path());
        let mut session = store
            .create(dir.path().to_path_buf(), "local", "qwen")
            .unwrap();
        session.entries.push(hilo_core::session::SessionEntry::new(
            None,
            EntryKind::User {
                content: "hello\nworld".into(),
            },
        ));
        session.entries.push(hilo_core::session::SessionEntry::new(
            None,
            EntryKind::Assistant {
                content: String::new(),
                tool_calls: vec![],
            },
        ));
        let entries = ForkEntry::from_session(&session);
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].entry_index, 0);
        assert_eq!(entries[0].role, "user");
        assert_eq!(entries[0].preview, "hello world");
    }

    #[test]
    fn opening_a_panel_clears_transient_picker_state() {
        let mut state = ChatState::new();
        state.session_delete_confirm = Some("abc".into());
        state.session_filtering = true;
        state.models_filtering = true;
        state.resource_filtering = true;
        state.settings_editing = Some(Composer::default());
        state.settings_status = Some("editing".into());
        state.open_panel(Panel::Settings);
        assert_eq!(state.panel, Panel::Settings);
        assert!(state.session_delete_confirm.is_none());
        assert!(!state.session_filtering);
        assert!(!state.models_filtering);
        assert!(!state.resource_filtering);
        assert!(state.settings_editing.is_some());
        state.open_panel(Panel::Sessions);
        assert!(state.settings_editing.is_none());
        assert!(state.settings_status.is_none());
    }

    #[test]
    fn mcp_loaded_event_clamps_selection_and_reports_errors() {
        let mut state = ChatState::new();
        state.mcp_selected = 5;
        state.apply(GuiEvent::McpLoaded(Ok(vec![])));
        assert_eq!(state.mcp_selected, 0);
        state.apply(GuiEvent::McpLoaded(Err("offline".into())));
        assert_eq!(state.mcp_error.as_deref(), Some("offline"));
    }

    fn turn_outcome() -> hilo_core::agent::TurnOutcome {
        hilo_core::agent::TurnOutcome {
            text: String::new(),
            tool_calls: 0,
            usage: Default::default(),
            total_usage: Default::default(),
            context_tokens: None,
            elapsed: std::time::Duration::from_secs(1),
        }
    }

    fn session_stub() -> hilo_core::session::Session {
        let dir = tempfile::tempdir().unwrap();
        let store = hilo_core::session::SessionStore::new(dir.path());
        let session = store
            .create(dir.path().to_path_buf(), "endpoint", "model")
            .unwrap();
        std::mem::forget(dir);
        session
    }
}
