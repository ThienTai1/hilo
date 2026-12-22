use async_trait::async_trait;

use super::core::CompactionOutcome;
use crate::interaction::{QuestionRequest, QuestionResponse};
use crate::permission::{ApprovalDecision, ApprovalRequest};
use crate::provider::{TokenUsage, ToolCall};
use crate::tools::ToolOutcome;

/// Where a tool call sits in the call tree. Top-level calls have `depth == 0`
/// and no parent; Code Mode nested calls carry the parent call id and depth.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ToolScope {
    pub parent_id: Option<String>,
    pub depth: usize,
}

impl ToolScope {
    pub fn root() -> Self {
        Self::default()
    }

    pub fn nested(&self, parent_id: &str) -> Self {
        Self {
            parent_id: Some(parent_id.to_string()),
            depth: self.depth.saturating_add(1),
        }
    }
}

/// The presentation boundary used by the agent loop. The core never knows
/// whether it is talking to a terminal, a test, or another client.
#[async_trait]
pub trait AgentUi: Send {
    /// A streamed fragment of model reasoning/thinking, separate from the
    /// final answer. Clients may display it dimmed or hide it entirely.
    fn on_reasoning(&mut self, _text: &str) {}

    /// A streamed fragment of assistant text.
    fn on_text(&mut self, text: &str);

    /// Token usage reported for one model request. Clients can use this to
    /// show context-window usage and live token counts.
    fn on_usage(&mut self, _usage: &TokenUsage) {}

    /// A tool call has been proposed and is waiting for a policy decision or
    /// user approval. Clients can show it as Pending.
    fn on_tool_pending(&mut self, _call: &ToolCall, _scope: ToolScope) {}

    /// A tool call is about to be executed.
    fn on_tool_start(&mut self, call: &ToolCall, scope: ToolScope);

    /// A tool call finished.
    fn on_tool_result(&mut self, call: &ToolCall, outcome: &ToolOutcome, scope: ToolScope);

    /// Automatic or manual context compaction started; clients can show a
    /// progress status while the summarization request runs.
    fn on_compaction_started(&mut self) {}

    /// Context compaction finished and appended a summary note.
    fn on_compaction_finished(&mut self, _outcome: &CompactionOutcome) {}

    /// Automatic compaction failed; the turn continues with the existing
    /// context instead of aborting.
    fn on_compaction_failed(&mut self, _message: &str) {}

    /// A tool call was cancelled before or during execution.
    fn on_tool_cancelled(&mut self, call: &ToolCall, scope: ToolScope) {
        let outcome = ToolOutcome::error("tool call cancelled by user");
        self.on_tool_result(call, &outcome, scope);
    }

    /// An approval prompt is no longer active (timed out or was cancelled).
    fn on_approval_closed(&mut self, _request_id: &str) {}

    /// Ask the user to approve a risky operation.
    async fn approve(&mut self, request: &ApprovalRequest) -> ApprovalDecision;

    /// An interactive question prompt is no longer active (timed out or was
    /// cancelled). Clients should close the matching modal.
    fn on_question_closed(&mut self, _request_id: &str) {}

    /// Show structured choice/follow-up questions. Returning `None` means the
    /// user dismissed the prompt; the model receives an error tool result.
    /// The default is suitable for non-interactive clients.
    async fn ask_user(&mut self, _request: &QuestionRequest) -> Option<QuestionResponse> {
        None
    }
}

/// A UI for non-interactive runs: streams text, auto-denies approvals.
#[derive(Default)]
pub struct NonInteractiveUi {
    pub denied: usize,
}

#[async_trait]
impl AgentUi for NonInteractiveUi {
    fn on_reasoning(&mut self, text: &str) {
        // Keep stdout clean for the answer; reasoning goes to stderr, dimmed.
        eprint!("\x1b[2m{text}\x1b[0m");
    }

    fn on_text(&mut self, text: &str) {
        print!("{text}");
        use std::io::Write;
        let _ = std::io::stdout().flush();
    }

    fn on_tool_start(&mut self, call: &ToolCall, _scope: ToolScope) {
        eprintln!("[tool] {}", call.name);
    }

    fn on_tool_result(&mut self, call: &ToolCall, outcome: &ToolOutcome, _scope: ToolScope) {
        let status = if outcome.is_error { "error" } else { "ok" };
        eprintln!("[tool] {} -> {}", call.name, status);
    }

    async fn approve(&mut self, request: &ApprovalRequest) -> ApprovalDecision {
        self.denied += 1;
        eprintln!(
            "[denied] non-interactive run cannot approve: {}",
            request.summary
        );
        ApprovalDecision::Reject
    }
}
