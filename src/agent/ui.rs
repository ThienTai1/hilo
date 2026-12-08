use async_trait::async_trait;

use crate::permission::ApprovalRequest;
use crate::provider::ToolCall;
use crate::tools::ToolOutcome;

/// The presentation boundary used by the agent loop. The core never knows
/// whether it is talking to a terminal, a test, or another client.
#[async_trait]
pub trait AgentUi: Send {
    /// A streamed fragment of assistant text.
    fn on_text(&mut self, text: &str);

    /// A tool call is about to be executed.
    fn on_tool_start(&mut self, call: &ToolCall);

    /// A tool call finished.
    fn on_tool_result(&mut self, call: &ToolCall, outcome: &ToolOutcome);

    /// Ask the user to approve a risky operation.
    async fn approve(&mut self, request: &ApprovalRequest) -> bool;
}

/// A UI for non-interactive runs: streams text, auto-denies approvals.
#[derive(Default)]
pub struct NonInteractiveUi {
    pub denied: usize,
}

#[async_trait]
impl AgentUi for NonInteractiveUi {
    fn on_text(&mut self, text: &str) {
        print!("{text}");
        use std::io::Write;
        let _ = std::io::stdout().flush();
    }

    fn on_tool_start(&mut self, call: &ToolCall) {
        eprintln!("[tool] {}", call.name);
    }

    fn on_tool_result(&mut self, call: &ToolCall, outcome: &ToolOutcome) {
        let status = if outcome.is_error { "error" } else { "ok" };
        eprintln!("[tool] {} -> {}", call.name, status);
    }

    async fn approve(&mut self, request: &ApprovalRequest) -> bool {
        self.denied += 1;
        eprintln!(
            "[denied] non-interactive run cannot approve: {}",
            request.summary
        );
        false
    }
}
