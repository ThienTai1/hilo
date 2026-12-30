use std::pin::Pin;

use async_trait::async_trait;
use futures_util::Stream;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::Result;

/// A boxed, sendable stream of provider events.
pub type ProviderStream = Pin<Box<dyn Stream<Item = Result<StreamEvent>> + Send>>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    System,
    User,
    Assistant,
    Tool,
}

impl Role {
    pub fn as_str(self) -> &'static str {
        match self {
            Role::System => "system",
            Role::User => "user",
            Role::Assistant => "assistant",
            Role::Tool => "tool",
        }
    }
}

/// A provider-independent conversation message.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Message {
    pub role: Role,
    #[serde(default)]
    pub content: String,
    #[serde(default)]
    pub tool_calls: Vec<ToolCall>,
    #[serde(default)]
    pub tool_call_id: Option<String>,
    #[serde(default)]
    pub tool_name: Option<String>,
    /// Provider-side reasoning attached to an assistant message. Empty for
    /// every other role and never shown in the transcript; the DeepSeek
    /// adapter replays it as `reasoning_content` when tools are present.
    #[serde(default)]
    pub reasoning: String,
}

impl Message {
    pub fn system(content: impl Into<String>) -> Self {
        Self::plain(Role::System, content)
    }

    pub fn user(content: impl Into<String>) -> Self {
        Self::plain(Role::User, content)
    }

    pub fn assistant(content: impl Into<String>) -> Self {
        Self::plain(Role::Assistant, content)
    }

    pub fn assistant_with_tools(content: impl Into<String>, tool_calls: Vec<ToolCall>) -> Self {
        Self {
            role: Role::Assistant,
            content: content.into(),
            tool_calls,
            tool_call_id: None,
            tool_name: None,
            reasoning: String::new(),
        }
    }

    /// Attach provider-side reasoning to an assistant message (DeepSeek
    /// requires `reasoning_content` back when `tools` is present).
    pub fn with_reasoning(mut self, reasoning: impl Into<String>) -> Self {
        self.reasoning = reasoning.into();
        self
    }

    pub fn tool(
        tool_call_id: impl Into<String>,
        tool_name: impl Into<String>,
        content: impl Into<String>,
    ) -> Self {
        Self {
            role: Role::Tool,
            content: content.into(),
            tool_calls: Vec::new(),
            tool_call_id: Some(tool_call_id.into()),
            tool_name: Some(tool_name.into()),
            reasoning: String::new(),
        }
    }

    fn plain(role: Role, content: impl Into<String>) -> Self {
        Self {
            role,
            content: content.into(),
            tool_calls: Vec::new(),
            tool_call_id: None,
            tool_name: None,
            reasoning: String::new(),
        }
    }
}

/// A tool call requested by the model.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    pub arguments: Value,
}

/// A tool definition advertised to the model.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolDefinition {
    pub name: String,
    pub description: String,
    pub parameters: Value,
}

/// A provider-independent model request.
#[derive(Debug, Clone, Default)]
pub struct ChatRequest {
    pub messages: Vec<Message>,
    pub tools: Vec<ToolDefinition>,
    pub temperature: Option<f32>,
    /// Per-request output-token cap. `None` uses the endpoint's configured
    /// `max_tokens`. Compaction sets a larger budget so reasoning models have
    /// room to think and still emit a summary instead of an empty answer.
    pub max_tokens: Option<u32>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
pub struct TokenUsage {
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
}

impl TokenUsage {
    /// Sum another model call's usage into this one. Missing counts stay
    /// missing only when both sides are missing.
    pub fn accumulate(&mut self, other: &Self) {
        let sum = |left: Option<u64>, right: Option<u64>| match (left, right) {
            (Some(left), Some(right)) => Some(left.saturating_add(right)),
            (Some(value), None) | (None, Some(value)) => Some(value),
            (None, None) => None,
        };
        self.input_tokens = sum(self.input_tokens, other.input_tokens);
        self.output_tokens = sum(self.output_tokens, other.output_tokens);
    }
}

/// A fully assembled, non-streamed model response.
#[derive(Debug, Clone, Default)]
pub struct ChatResponse {
    pub content: String,
    /// Optional model reasoning/thinking text, kept separate from the answer.
    pub reasoning: String,
    pub tool_calls: Vec<ToolCall>,
    pub usage: TokenUsage,
    pub finish_reason: Option<String>,
}

/// Incremental events produced while streaming a response.
#[derive(Debug, Clone)]
pub enum StreamEvent {
    /// A fragment of model reasoning/thinking. Presentation-only: it is never
    /// fed back to the model as assistant content.
    Reasoning(String),
    Text(String),
    ToolCall(ToolCall),
    Usage(TokenUsage),
    /// The provider stream ended. `finish_reason` carries the provider's raw
    /// stop reason (for example `"stop"`, `"length"`, or `"tool_calls"`) when
    /// the protocol reports one.
    Done {
        finish_reason: Option<String>,
    },
}

/// The provider-independent request/streaming contract.
#[async_trait]
pub trait Provider: Send + Sync {
    /// Configured endpoint name.
    fn name(&self) -> &str;

    /// Configured model identifier.
    fn model(&self) -> &str;

    /// Provider protocol, e.g. `"ollama"`, `"openai"`, or `"openrouter"`.
    fn kind(&self) -> &'static str;

    /// Endpoint's configured default output-token cap, when known. Callers use
    /// this to keep retry budgets from shrinking below the endpoint default.
    fn default_max_tokens(&self) -> Option<u32> {
        None
    }

    /// Send a request and wait for a complete response.
    async fn chat(&self, request: ChatRequest) -> Result<ChatResponse>;

    /// Send a request and receive incremental events.
    async fn stream_chat(&self, request: ChatRequest) -> Result<ProviderStream>;

    /// List model identifiers available to this endpoint's credential.
    async fn list_models(&self) -> Result<Vec<String>> {
        Ok(vec![self.model().to_string()])
    }

    /// Report the model's maximum context window when the provider exposes it.
    async fn context_window(&self) -> Result<Option<usize>> {
        Ok(None)
    }
}

pub(crate) fn new_call_id() -> String {
    format!("call_{}", uuid::Uuid::new_v4().simple())
}
