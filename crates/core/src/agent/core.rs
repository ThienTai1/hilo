//! Agent loop core: provider requests, tool approval and execution, and
//! session compaction.
//!
//! Focused method groups live in submodules and implement methods on [`Agent`].

use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use crate::config::{Config, RuntimeConfig, ToolMode};
use crate::context::ContextBuilder;
use crate::error::{HiloError, Result};
use crate::interaction::QuestionRequest;
use crate::permission::{ApprovalDecision, ApprovalRequest, Decision, PermissionLayer};
use crate::program;
use crate::provider::retry;
use crate::provider::{
    ChatRequest, ChatResponse, Message, Provider, StreamEvent, TokenUsage, ToolCall, ToolDefinition,
};
use crate::session::{EntryKind, Session, SessionStore};
use crate::tools::{ToolContext, ToolOutcome, ToolRegistry, default_registry};
use crate::trace;
use futures_util::StreamExt;

use super::{AgentUi, Cancellation, Steering, ToolScope};

mod compaction;
mod helpers;
mod stream;
mod tools;
mod turn;

#[cfg(test)]
mod tests;

/// Auto-compaction triggers once a request is projected to use at least this
/// percentage of the model's context window.
pub const AUTO_COMPACT_THRESHOLD_PERCENT: u64 = 90;

/// Tool result returned to the model when the user cancels a running tool.
const TOOL_CANCELLED_RESULT: &str =
    "tool call cancelled by user; the tool was interrupted and did not complete";

/// Result of compacting a session's active history into an append-only summary.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CompactionOutcome {
    pub summary: String,
    /// Entries replaced in the active model context by this summary.
    pub entries_summarized: usize,
    /// Token usage reported by the summarization request.
    pub usage: TokenUsage,
}

#[derive(Debug, Clone, Default)]
pub struct TurnOutcome {
    pub text: String,
    pub tool_calls: usize,
    /// Usage reported by the final model request.
    pub usage: TokenUsage,
    /// Usage summed across every model request in the turn (tool rounds
    /// included).
    pub total_usage: TokenUsage,
    /// Input tokens of the last model request, i.e. the assembled context size.
    pub context_tokens: Option<u64>,
    /// Wall-clock runtime of the turn.
    pub elapsed: Duration,
}

/// The model/tool loop. It owns no terminal behaviour: all presentation and
/// approval goes through [`AgentUi`].
pub struct Agent {
    provider: Arc<dyn Provider>,
    tools: Arc<ToolRegistry>,
    permissions: PermissionLayer,
    context: ContextBuilder,
    runtime: RuntimeConfig,
    tool_context: ToolContext,
    /// Maximum context window of the active model, when known. Enables
    /// automatic compaction before a request nears the limit.
    context_window: Option<usize>,
}

impl Agent {
    pub fn new(
        provider: Arc<dyn Provider>,
        tools: Arc<ToolRegistry>,
        permissions: PermissionLayer,
        context: ContextBuilder,
        runtime: crate::config::RuntimeConfig,
        tool_context: ToolContext,
    ) -> Self {
        Self {
            provider,
            tools,
            permissions,
            context,
            runtime,
            tool_context,
            context_window: None,
        }
    }

    /// Build an agent with the default tools and context from a configuration.
    pub fn from_config(
        provider: Arc<dyn Provider>,
        config: &Config,
        working_dir: std::path::PathBuf,
    ) -> Self {
        let runtime = config.runtime.clone();
        let tool_context = ToolContext::new(working_dir, &runtime);
        let thinking = config
            .endpoint(provider.name())
            .map(|endpoint| endpoint.thinking)
            .unwrap_or(false);
        Self::new(
            provider,
            Arc::new(default_registry()),
            PermissionLayer::new(config.permissions.clone()),
            ContextBuilder::new().with_thinking(thinking),
            runtime,
            tool_context,
        )
    }

    /// Build an agent that shares session-scoped permission grants with other
    /// turns in the same application session.
    pub fn from_config_with_grants(
        provider: Arc<dyn Provider>,
        config: &Config,
        working_dir: std::path::PathBuf,
        grants: Arc<std::sync::Mutex<crate::permission::PermissionGrants>>,
    ) -> Self {
        let runtime = config.runtime.clone();
        let tool_context = ToolContext::new(working_dir, &runtime);
        let thinking = config
            .endpoint(provider.name())
            .map(|endpoint| endpoint.thinking)
            .unwrap_or(false);
        Self::new(
            provider,
            Arc::new(default_registry()),
            PermissionLayer::with_grants(config.permissions.clone(), grants),
            ContextBuilder::new().with_thinking(thinking),
            runtime,
            tool_context,
        )
    }

    pub fn tools(&self) -> &ToolRegistry {
        &self.tools
    }

    pub fn with_subagent_runner(
        mut self,
        runner: Arc<dyn crate::tools::types::SubagentRunner>,
    ) -> Self {
        self.tool_context = self.tool_context.with_subagent_runner(runner);
        self
    }

    pub fn with_checkpoint(
        mut self,
        checkpoint: Arc<crate::checkpoint::CheckpointRecorder>,
    ) -> Self {
        self.tool_context = self.tool_context.with_checkpoint(checkpoint);
        self
    }

    pub fn with_tools(mut self, tools: ToolRegistry) -> Self {
        self.tools = Arc::new(tools);
        self
    }

    pub fn with_max_iterations(mut self, max_iterations: usize) -> Self {
        self.runtime.max_tool_iterations = max_iterations;
        self
    }

    /// Supply the active model's context window so the agent can compact
    /// automatically when a turn approaches it.
    pub fn with_context_window(mut self, context_window: Option<usize>) -> Self {
        self.context_window = context_window.filter(|window| *window > 0);
        self
    }
}
