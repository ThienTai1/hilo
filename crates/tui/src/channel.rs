use std::time::Duration;

use async_trait::async_trait;
use tokio::sync::{mpsc, oneshot};

use hilo_core::agent::{AgentUi, CompactionOutcome, ToolScope, TurnOutcome};
use hilo_core::auth::{AuthEvent, AuthInteraction, AuthPrompt, LoginOutcome};
use hilo_core::error::{HiloError, Result};
use hilo_core::interaction::{QuestionRequest, QuestionResponse};
use hilo_core::permission::{ApprovalDecision, ApprovalRequest};
use hilo_core::provider::{TokenUsage, ToolCall};
use hilo_core::session::Session;
use hilo_core::tools::ToolOutcome;

/// Approval details rendered in the TUI modal.
pub struct ApprovalInfo {
    pub request_id: String,
    pub tool_name: String,
    pub risk: String,
    pub summary: String,
    pub arguments: String,
    pub ui_detail: Option<String>,
    pub working_dir: String,
}

/// Events flowing from the agent task to the TUI event loop.
pub enum UiEvent {
    McpCatalog(Result<Vec<hilo_core::mcp::McpToolSummary>>),
    Models(Result<Vec<String>>),
    ContextWindow {
        endpoint: String,
        model: String,
        window: Option<usize>,
    },
    AuthPrompt {
        prompt: AuthPrompt,
        respond: oneshot::Sender<Result<String>>,
    },
    AuthEvent(AuthEvent),
    AuthFinished(Result<LoginOutcome>),
    LogoutFinished(Result<(String, bool)>),
    UpdateProgress(String),
    UpdateFinished(Result<hilo_core::update::UpdateOutcome>),
    CompactionStarted,
    AutoCompactionFinished(CompactionOutcome),
    AutoCompactionFailed(String),
    Reasoning(String),
    Text(String),
    SteeringDelivered(String),
    /// Discard text/reasoning streamed by a failed provider attempt.
    AttemptDiscarded,
    /// Remove reasoning that duplicated the visible answer.
    ReasoningDiscarded,
    Usage(TokenUsage),
    ToolPending {
        id: String,
        name: String,
        args: String,
        scope: ToolScope,
    },
    ToolStart {
        id: String,
        name: String,
        args: String,
        scope: ToolScope,
    },
    ToolResult {
        id: String,
        name: String,
        is_error: bool,
        preview: String,
        ui_detail: Option<String>,
        scope: ToolScope,
    },
    ToolCancelled {
        id: String,
        name: String,
        scope: ToolScope,
    },
    Approval {
        info: ApprovalInfo,
        respond: oneshot::Sender<ApprovalDecision>,
    },
    ApprovalClosed {
        request_id: String,
    },
    Question {
        request: QuestionRequest,
        respond: oneshot::Sender<Option<QuestionResponse>>,
    },
    QuestionClosed {
        request_id: String,
    },
    Finished {
        session: Box<Session>,
        result: Result<TurnOutcome>,
    },
    CompactionFinished {
        session: Box<Session>,
        result: Result<CompactionOutcome>,
    },
}

/// `AgentUi` implementation that forwards presentation to the TUI over a
/// channel. Approval is answered by a oneshot from the TUI event loop.
pub struct ChannelUi {
    tx: mpsc::UnboundedSender<UiEvent>,
    approval_timeout: Duration,
}

impl ChannelUi {
    pub fn new(tx: mpsc::UnboundedSender<UiEvent>, approval_timeout: Duration) -> Self {
        Self {
            tx,
            approval_timeout,
        }
    }

    fn send(&self, event: UiEvent) {
        let _ = self.tx.send(event);
    }
}

#[async_trait]
impl AgentUi for ChannelUi {
    fn on_reasoning(&mut self, text: &str) {
        self.send(UiEvent::Reasoning(text.to_string()));
    }

    fn on_text(&mut self, text: &str) {
        self.send(UiEvent::Text(text.to_string()));
    }

    fn on_steering(&mut self, text: &str) {
        self.send(UiEvent::SteeringDelivered(text.to_string()));
    }

    fn on_response_discarded(&mut self) {
        self.send(UiEvent::AttemptDiscarded);
    }

    fn on_reasoning_discarded(&mut self) {
        self.send(UiEvent::ReasoningDiscarded);
    }

    fn on_usage(&mut self, usage: &TokenUsage) {
        self.send(UiEvent::Usage(usage.clone()));
    }

    fn on_compaction_started(&mut self) {
        self.send(UiEvent::CompactionStarted);
    }

    fn on_compaction_finished(&mut self, outcome: &CompactionOutcome) {
        self.send(UiEvent::AutoCompactionFinished(outcome.clone()));
    }

    fn on_compaction_failed(&mut self, message: &str) {
        self.send(UiEvent::AutoCompactionFailed(message.to_string()));
    }

    fn on_tool_pending(&mut self, call: &ToolCall, scope: ToolScope) {
        self.send(UiEvent::ToolPending {
            id: call.id.clone(),
            name: call.name.clone(),
            args: event_args(call),
            scope,
        });
    }

    fn on_tool_start(&mut self, call: &ToolCall, scope: ToolScope) {
        self.send(UiEvent::ToolStart {
            id: call.id.clone(),
            name: call.name.clone(),
            args: event_args(call),
            scope,
        });
    }

    fn on_tool_result(&mut self, call: &ToolCall, outcome: &ToolOutcome, scope: ToolScope) {
        self.send(UiEvent::ToolResult {
            id: call.id.clone(),
            name: call.name.clone(),
            is_error: outcome.is_error,
            preview: preview(&outcome.content),
            ui_detail: outcome.ui_detail.clone(),
            scope,
        });
    }

    fn on_tool_cancelled(&mut self, call: &ToolCall, scope: ToolScope) {
        self.send(UiEvent::ToolCancelled {
            id: call.id.clone(),
            name: call.name.clone(),
            scope,
        });
    }

    fn on_approval_closed(&mut self, request_id: &str) {
        self.send(UiEvent::ApprovalClosed {
            request_id: request_id.to_string(),
        });
    }

    fn on_question_closed(&mut self, request_id: &str) {
        self.send(UiEvent::QuestionClosed {
            request_id: request_id.to_string(),
        });
    }

    async fn ask_user(&mut self, request: &QuestionRequest) -> Option<QuestionResponse> {
        let (respond, response) = oneshot::channel();
        if self
            .tx
            .send(UiEvent::Question {
                request: request.clone(),
                respond,
            })
            .is_err()
        {
            return None;
        }
        // The agent enforces the question timeout and cancellation, then
        // reports closure through on_question_closed.
        response.await.ok().flatten()
    }

    async fn approve(&mut self, request: &ApprovalRequest) -> ApprovalDecision {
        let (respond, response) = oneshot::channel();
        let info = ApprovalInfo {
            request_id: request.id.clone(),
            tool_name: request.tool_name.clone(),
            risk: format!("{:?}", request.risk),
            summary: request.summary.clone(),
            arguments: serde_json::to_string_pretty(&request.arguments)
                .unwrap_or_else(|_| request.arguments.to_string()),
            ui_detail: request.ui_detail.clone(),
            working_dir: request.working_dir.display().to_string(),
        };
        if self.tx.send(UiEvent::Approval { info, respond }).is_err() {
            return ApprovalDecision::Reject;
        }

        match tokio::time::timeout(self.approval_timeout, response).await {
            Ok(Ok(decision)) => decision,
            Ok(Err(_)) => ApprovalDecision::Reject,
            Err(_) => {
                self.send(UiEvent::ApprovalClosed {
                    request_id: request.id.clone(),
                });
                ApprovalDecision::Reject
            }
        }
    }
}

/// `AuthInteraction` implementation that drives the TUI sign-in modal over
/// the same event channel as agent output.
pub struct ChannelAuthInteraction {
    tx: mpsc::UnboundedSender<UiEvent>,
    allow_browser: bool,
}

impl ChannelAuthInteraction {
    pub fn new(tx: mpsc::UnboundedSender<UiEvent>, allow_browser: bool) -> Self {
        Self { tx, allow_browser }
    }
}

#[async_trait]
impl AuthInteraction for ChannelAuthInteraction {
    async fn prompt(&mut self, prompt: AuthPrompt) -> Result<String> {
        let (respond, response) = oneshot::channel();
        if self
            .tx
            .send(UiEvent::AuthPrompt { prompt, respond })
            .is_err()
        {
            return Err(HiloError::Auth("sign-in cancelled".to_string()));
        }
        match response.await {
            Ok(result) => result,
            Err(_) => Err(HiloError::Auth("sign-in cancelled".to_string())),
        }
    }

    fn notify(&mut self, event: AuthEvent) {
        let _ = self.tx.send(UiEvent::AuthEvent(event));
    }

    fn allow_browser(&self) -> bool {
        self.allow_browser
    }
}

/// Keep the full bash command so the TUI can offer retry; all other tool
/// arguments are only needed for the compact card header.
fn event_args(call: &ToolCall) -> String {
    let rendered = call.arguments.to_string();
    if call.name == "bash" {
        rendered
    } else {
        compact(&rendered, 160)
    }
}

fn compact(text: &str, max: usize) -> String {
    if text.chars().count() > max {
        let short: String = text.chars().take(max).collect();
        format!("{short}…")
    } else {
        text.to_string()
    }
}

fn preview(text: &str) -> String {
    let mut lines = text.lines().take(2);
    let first = lines.next().unwrap_or_default();
    let mut preview = compact(first, 160);
    if let Some(second) = lines.next()
        && !second.trim().is_empty()
    {
        preview.push('\n');
        preview.push_str(&compact(second, 160));
    }
    preview
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compact_truncates_on_char_boundaries() {
        assert_eq!(compact("hello", 10), "hello");
        assert_eq!(compact("hello", 3), "hel…");
    }

    #[test]
    fn preview_keeps_two_lines() {
        assert_eq!(preview("one\ntwo\nthree"), "one\ntwo");
    }
}
