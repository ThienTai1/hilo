use async_trait::async_trait;
use tokio::sync::{mpsc, oneshot};

use crate::agent::{AgentUi, TurnOutcome};
use crate::error::Result;
use crate::permission::ApprovalRequest;
use crate::provider::ToolCall;
use crate::session::Session;
use crate::tools::ToolOutcome;

/// Approval details rendered in the TUI modal.
pub struct ApprovalInfo {
    pub tool_name: String,
    pub risk: String,
    pub summary: String,
}

/// Events flowing from the agent task to the TUI event loop.
pub enum UiEvent {
    Reasoning(String),
    Text(String),
    ToolStart {
        name: String,
        args: String,
    },
    ToolResult {
        name: String,
        is_error: bool,
        preview: String,
    },
    Approval {
        info: ApprovalInfo,
        respond: oneshot::Sender<bool>,
    },
    Finished {
        session: Box<Session>,
        result: Result<TurnOutcome>,
    },
}

/// `AgentUi` implementation that forwards presentation to the TUI over a
/// channel. Approval is answered by a oneshot from the TUI event loop.
pub struct ChannelUi {
    tx: mpsc::UnboundedSender<UiEvent>,
}

impl ChannelUi {
    pub fn new(tx: mpsc::UnboundedSender<UiEvent>) -> Self {
        Self { tx }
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

    fn on_tool_start(&mut self, call: &ToolCall) {
        self.send(UiEvent::ToolStart {
            name: call.name.clone(),
            args: compact(&call.arguments.to_string(), 120),
        });
    }

    fn on_tool_result(&mut self, call: &ToolCall, outcome: &ToolOutcome) {
        self.send(UiEvent::ToolResult {
            name: call.name.clone(),
            is_error: outcome.is_error,
            preview: preview(&outcome.content),
        });
    }

    async fn approve(&mut self, request: &ApprovalRequest) -> bool {
        let (respond, response) = oneshot::channel();
        let info = ApprovalInfo {
            tool_name: request.tool_name.clone(),
            risk: format!("{:?}", request.risk),
            summary: request.summary.clone(),
        };
        if self.tx.send(UiEvent::Approval { info, respond }).is_err() {
            return false;
        }
        response.await.unwrap_or(false)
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
    let line = text.lines().next().unwrap_or_default();
    compact(line, 160)
}
