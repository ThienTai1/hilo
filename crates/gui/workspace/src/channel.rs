//! Event bridge between the agent task and the GPUI view.
//!
//! Mirrors the terminal client's channel design: the agent runs on a Tokio
//! task, presents through an `AgentUi` implementation that forwards plain
//! events over a channel, and the GPUI view drains those events on the
//! foreground executor. Approvals and questions are answered by the view via
//! oneshot channels.

use std::time::Duration;

use async_trait::async_trait;
use tokio::sync::{mpsc, oneshot};

use hilo_core::agent::{AgentUi, CompactionOutcome, ToolScope, TurnOutcome};
use hilo_core::error::Result;
use hilo_core::interaction::{QuestionRequest, QuestionResponse};
use hilo_core::permission::{ApprovalDecision, ApprovalRequest};
use hilo_core::provider::{TokenUsage, ToolCall};
use hilo_core::session::Session;
use hilo_core::tools::ToolOutcome;

/// Approval details rendered in the GUI modal.
#[derive(Debug, Clone)]
pub struct ApprovalInfo {
    pub request_id: String,
    pub tool_name: String,
    pub risk: String,
    pub summary: String,
    pub arguments: String,
    pub ui_detail: Option<String>,
    pub working_dir: String,
}

/// Events flowing from the agent task to the GUI view.
#[derive(Debug)]
pub enum GuiEvent {
    Reasoning(String),
    Text(String),
    /// The streamed response was accepted and its partial entries are final.
    ResponseAccepted,
    /// A steering message was injected into the running turn.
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
        scope: ToolScope,
    },
    ToolCancelled {
        id: String,
        name: String,
        scope: ToolScope,
    },
    CompactionStarted,
    AutoCompactionFinished(CompactionOutcome),
    AutoCompactionFailed(String),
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
    /// Available models for an endpoint, returned by an async provider call.
    ModelsLoaded {
        endpoint: String,
        result: std::result::Result<Vec<String>, String>,
    },
    /// Native context-window lookup for the active endpoint/model.
    ContextWindowLoaded {
        endpoint: String,
        model: String,
        window: Option<usize>,
    },
    /// Desktop permissions, window list, and optional accessibility snapshot.
    DesktopLoaded(Box<hilo_settings::model::DesktopSnapshot>),
    /// MCP catalog returned by an async connection probe.
    McpLoaded(std::result::Result<Vec<hilo_core::mcp::McpToolSummary>, String>),
    /// Self-update progress line.
    UpdateProgress(String),
    /// Self-update completion (success message or error text).
    UpdateFinished(std::result::Result<String, String>),
}

/// `AgentUi` implementation that forwards presentation to the GUI over a
/// channel. Approval and questions are answered by the view through oneshots.
pub struct GuiChannelUi {
    tx: mpsc::UnboundedSender<GuiEvent>,
    approval_timeout: Duration,
}

impl GuiChannelUi {
    pub fn new(tx: mpsc::UnboundedSender<GuiEvent>, approval_timeout: Duration) -> Self {
        Self {
            tx,
            approval_timeout,
        }
    }

    fn send(&self, event: GuiEvent) {
        let _ = self.tx.send(event);
    }
}

#[async_trait]
impl AgentUi for GuiChannelUi {
    fn on_reasoning(&mut self, text: &str) {
        self.send(GuiEvent::Reasoning(text.to_string()));
    }

    fn on_text(&mut self, text: &str) {
        self.send(GuiEvent::Text(text.to_string()));
    }

    fn on_response_accepted(&mut self) {
        self.send(GuiEvent::ResponseAccepted);
    }

    fn on_response_discarded(&mut self) {
        self.send(GuiEvent::AttemptDiscarded);
    }

    fn on_reasoning_discarded(&mut self) {
        self.send(GuiEvent::ReasoningDiscarded);
    }

    fn on_steering(&mut self, text: &str) {
        self.send(GuiEvent::SteeringDelivered(text.to_string()));
    }

    fn on_usage(&mut self, usage: &TokenUsage) {
        self.send(GuiEvent::Usage(usage.clone()));
    }

    fn on_compaction_started(&mut self) {
        self.send(GuiEvent::CompactionStarted);
    }

    fn on_compaction_finished(&mut self, outcome: &CompactionOutcome) {
        self.send(GuiEvent::AutoCompactionFinished(outcome.clone()));
    }

    fn on_compaction_failed(&mut self, message: &str) {
        self.send(GuiEvent::AutoCompactionFailed(message.to_string()));
    }

    fn on_tool_pending(&mut self, call: &ToolCall, scope: ToolScope) {
        self.send(GuiEvent::ToolPending {
            id: call.id.clone(),
            name: call.name.clone(),
            args: event_args(call),
            scope,
        });
    }

    fn on_tool_start(&mut self, call: &ToolCall, scope: ToolScope) {
        self.send(GuiEvent::ToolStart {
            id: call.id.clone(),
            name: call.name.clone(),
            args: event_args(call),
            scope,
        });
    }

    fn on_tool_result(&mut self, call: &ToolCall, outcome: &ToolOutcome, scope: ToolScope) {
        self.send(GuiEvent::ToolResult {
            id: call.id.clone(),
            name: call.name.clone(),
            is_error: outcome.is_error,
            preview: outcome.content.clone(),
            scope,
        });
    }

    fn on_tool_cancelled(&mut self, call: &ToolCall, scope: ToolScope) {
        self.send(GuiEvent::ToolCancelled {
            id: call.id.clone(),
            name: call.name.clone(),
            scope,
        });
    }

    fn on_approval_closed(&mut self, request_id: &str) {
        self.send(GuiEvent::ApprovalClosed {
            request_id: request_id.to_string(),
        });
    }

    fn on_question_closed(&mut self, request_id: &str) {
        self.send(GuiEvent::QuestionClosed {
            request_id: request_id.to_string(),
        });
    }

    async fn ask_user(&mut self, request: &QuestionRequest) -> Option<QuestionResponse> {
        let (respond, response) = oneshot::channel();
        if self
            .tx
            .send(GuiEvent::Question {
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
        if self.tx.send(GuiEvent::Approval { info, respond }).is_err() {
            return ApprovalDecision::Reject;
        }

        match tokio::time::timeout(self.approval_timeout, response).await {
            Ok(Ok(decision)) => decision,
            Ok(Err(_)) => ApprovalDecision::Reject,
            Err(_) => {
                self.send(GuiEvent::ApprovalClosed {
                    request_id: request.id.clone(),
                });
                ApprovalDecision::Reject
            }
        }
    }
}

/// Keep the full bash command so the view can show it; all other tool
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compact_truncates_on_char_boundaries() {
        assert_eq!(compact("hello", 10), "hello");
        assert_eq!(compact("hello", 3), "hel…");
    }
}
