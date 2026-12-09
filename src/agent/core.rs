use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use futures_util::StreamExt;

use crate::config::Config;
use crate::context::ContextBuilder;
use crate::error::{HiloError, Result};
use crate::permission::{ApprovalRequest, Decision, PermissionLayer};
use crate::provider::{ChatRequest, Provider, StreamEvent, TokenUsage, ToolCall};
use crate::session::{EntryKind, Session, SessionStore};
use crate::tools::{ToolContext, ToolOutcome, ToolRegistry, default_registry};

use super::ui::AgentUi;

#[derive(Debug, Clone, Default)]
pub struct TurnOutcome {
    pub text: String,
    pub tool_calls: usize,
    pub usage: TokenUsage,
}

struct StreamedResponse {
    text: String,
    reasoning: String,
    tool_calls: Vec<ToolCall>,
    usage: TokenUsage,
}

/// The model/tool loop. It owns no terminal behaviour: all presentation and
/// approval goes through [`AgentUi`].
pub struct Agent {
    provider: Arc<dyn Provider>,
    tools: Arc<ToolRegistry>,
    permissions: PermissionLayer,
    context: ContextBuilder,
    runtime: crate::config::RuntimeConfig,
    tool_context: ToolContext,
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

    pub fn tools(&self) -> &ToolRegistry {
        &self.tools
    }

    /// Run one user turn to completion: prompt, tool loop, final answer.
    pub async fn run_turn<U: AgentUi>(
        &self,
        store: &SessionStore,
        session: &mut Session,
        input: &str,
        project_instructions: Option<&str>,
        ui: &mut U,
    ) -> Result<TurnOutcome> {
        if input.trim().is_empty() {
            return Err(HiloError::Config("empty user message".to_string()));
        }

        store.append(
            session,
            EntryKind::User {
                content: input.to_string(),
            },
        )?;

        let started = Instant::now();
        let definitions = self.tools.definitions();
        let mut total_tool_calls = 0usize;

        for _ in 0..self.runtime.max_tool_iterations {
            if started.elapsed() > Duration::from_secs(self.runtime.max_turn_secs) {
                return Err(HiloError::Timeout(self.runtime.max_turn_secs));
            }

            let messages = self
                .context
                .build(session, project_instructions, &definitions);
            let request = ChatRequest {
                messages,
                tools: definitions.clone(),
                temperature: None,
            };

            let response = self.stream_response(request, ui).await?;

            if !response.reasoning.trim().is_empty() {
                store.append(
                    session,
                    EntryKind::Reasoning {
                        content: response.reasoning.clone(),
                    },
                )?;
            }
            store.append(
                session,
                EntryKind::Assistant {
                    content: response.text.clone(),
                    tool_calls: response.tool_calls.clone(),
                },
            )?;

            if response.tool_calls.is_empty() {
                return Ok(TurnOutcome {
                    text: response.text,
                    tool_calls: total_tool_calls,
                    usage: response.usage,
                });
            }

            for call in response.tool_calls {
                total_tool_calls += 1;
                let outcome = self.execute_call(&call, ui).await;
                store.append(
                    session,
                    EntryKind::ToolResult {
                        tool_call_id: call.id.clone(),
                        tool_name: call.name.clone(),
                        content: outcome.content.clone(),
                        is_error: outcome.is_error,
                    },
                )?;
            }
        }

        Err(HiloError::IterationLimit(self.runtime.max_tool_iterations))
    }

    async fn stream_response<U: AgentUi>(
        &self,
        request: ChatRequest,
        ui: &mut U,
    ) -> Result<StreamedResponse> {
        let mut stream = self.provider.stream_chat(request).await?;
        let mut text = String::new();
        let mut reasoning = String::new();
        let mut tool_calls = Vec::new();
        let mut usage = TokenUsage::default();

        while let Some(event) = stream.next().await {
            match event? {
                StreamEvent::Reasoning(delta) => {
                    reasoning.push_str(&delta);
                    ui.on_reasoning(&delta);
                }
                StreamEvent::Text(delta) => {
                    text.push_str(&delta);
                    ui.on_text(&delta);
                }
                StreamEvent::ToolCall(call) => tool_calls.push(call),
                StreamEvent::Usage(token_usage) => usage = token_usage,
                StreamEvent::Done => {}
            }
        }

        Ok(StreamedResponse {
            text,
            reasoning,
            tool_calls,
            usage,
        })
    }

    async fn execute_call<U: AgentUi>(&self, call: &ToolCall, ui: &mut U) -> ToolOutcome {
        let Some(tool) = self.tools.get(&call.name) else {
            let outcome = ToolOutcome::error(format!(
                "unknown tool '{}'; available tools: {}",
                call.name,
                self.tools.names().join(", ")
            ));
            ui.on_tool_result(call, &outcome);
            return outcome;
        };

        let risk = tool.risk(&call.arguments);
        match self.permissions.decide(risk) {
            Decision::Allow => {}
            Decision::Ask => {
                let request = ApprovalRequest::new(call.name.clone(), risk, &call.arguments);
                if !ui.approve(&request).await {
                    let outcome = ToolOutcome::error(format!(
                        "permission denied by user for tool '{}'",
                        call.name
                    ));
                    ui.on_tool_result(call, &outcome);
                    return outcome;
                }
            }
            Decision::Deny => {
                let outcome =
                    ToolOutcome::error(format!("permission policy denied tool '{}'", call.name));
                ui.on_tool_result(call, &outcome);
                return outcome;
            }
        }

        ui.on_tool_start(call);
        let timeout = self.tool_context.timeout + Duration::from_secs(5);
        let outcome = match tokio::time::timeout(
            timeout,
            tool.execute(&self.tool_context, call.arguments.clone()),
        )
        .await
        {
            Ok(outcome) => outcome,
            Err(_) => ToolOutcome::error(format!(
                "tool '{}' exceeded its {} second execution budget",
                call.name,
                timeout.as_secs()
            )),
        };

        ui.on_tool_result(call, &outcome);
        outcome
    }
}
