use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use futures_util::StreamExt;

use crate::config::{Config, ToolMode};
use crate::context::ContextBuilder;
use crate::error::{HiloError, Result};
use crate::interaction::QuestionRequest;
use crate::permission::{ApprovalDecision, ApprovalRequest, Decision, PermissionLayer};
use crate::program;
use crate::provider::{ChatRequest, Provider, StreamEvent, TokenUsage, ToolCall, ToolDefinition};
use crate::session::{EntryKind, Session, SessionStore};
use crate::tools::{ToolContext, ToolOutcome, ToolRegistry, default_registry};

use super::{AgentUi, Cancellation, ToolScope};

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

/// Total tokens a request occupied in the context window, or `None` when the
/// provider omitted usage. Output tokens are included because they become
/// part of the next request's context.
fn usage_total(usage: &TokenUsage) -> Option<u64> {
    (usage.input_tokens.is_some() || usage.output_tokens.is_some()).then(|| {
        usage
            .input_tokens
            .unwrap_or(0)
            .saturating_add(usage.output_tokens.unwrap_or(0))
    })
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

    fn should_auto_compact(&self, used_tokens: Option<u64>) -> bool {
        let Some(window) = self.context_window else {
            return false;
        };
        let Some(used) = used_tokens else {
            return false;
        };
        let threshold = (window as u64).saturating_mul(AUTO_COMPACT_THRESHOLD_PERCENT) / 100;
        threshold > 0 && used >= threshold
    }

    /// Compact automatically without aborting the user's turn on a recoverable
    /// summarization failure. Cancellation is still fatal so Ctrl+C always stops.
    async fn try_auto_compact<U: AgentUi>(
        &self,
        store: &SessionStore,
        session: &mut Session,
        ui: &mut U,
        cancellation: &Cancellation,
    ) -> Result<bool> {
        ui.on_compaction_started();
        match self
            .compact_with_cancel(store, session, None, cancellation)
            .await
        {
            Ok(outcome) => {
                ui.on_compaction_finished(&outcome);
                Ok(true)
            }
            Err(HiloError::Cancelled) => Err(HiloError::Cancelled),
            Err(error) => {
                ui.on_compaction_failed(&error.to_string());
                Ok(false)
            }
        }
    }

    /// Tools advertised to the model for the active tool mode.
    fn tool_definitions(&self) -> Vec<ToolDefinition> {
        match self.runtime.tool_mode {
            ToolMode::Direct => self.tools.definitions(),
            ToolMode::Code => vec![program::definition(&self.tools)],
        }
    }

    /// Summarize the session's active context and append the summary as a
    /// [`EntryKind::Note`]. Older entries remain on disk (append-only); the
    /// context builder stops replaying them after the new note.
    pub async fn compact(
        &self,
        store: &SessionStore,
        session: &mut Session,
        instructions: Option<&str>,
    ) -> Result<CompactionOutcome> {
        self.compact_with_cancel(store, session, instructions, &Cancellation::new())
            .await
    }

    /// Compact the session with cooperative cancellation.
    pub async fn compact_with_cancel(
        &self,
        store: &SessionStore,
        session: &mut Session,
        instructions: Option<&str>,
        cancellation: &Cancellation,
    ) -> Result<CompactionOutcome> {
        if cancellation.is_cancelled() {
            return Err(HiloError::Cancelled);
        }
        let last_note = session
            .entries
            .iter()
            .rposition(|entry| matches!(entry.kind, EntryKind::Note { .. }));
        let new_start = last_note.map_or(0, |index| index + 1);
        let has_new_context = session.entries[new_start..]
            .iter()
            .any(|entry| !matches!(entry.kind, EntryKind::Reasoning { .. }));
        if !has_new_context {
            return Err(HiloError::Session(
                "nothing new to compact since the last summary".to_string(),
            ));
        }
        let context_start = last_note.unwrap_or(0);
        let entries_summarized = session.entries.len() - context_start;

        let summarizer = ContextBuilder::with_system_prompt(compaction_prompt(instructions));
        let messages = summarizer.build(session, None, &[]);
        let timeout = Duration::from_secs(self.runtime.max_turn_secs);
        let response = tokio::select! {
            _ = cancellation.cancelled() => return Err(HiloError::Cancelled),
            result = tokio::time::timeout(
                timeout,
                self.provider.chat(ChatRequest {
                    messages,
                    tools: Vec::new(),
                    temperature: None,
                }),
            ) => match result {
                Ok(response) => response?,
                Err(_) => return Err(HiloError::Timeout(self.runtime.max_turn_secs)),
            },
        };
        if cancellation.is_cancelled() {
            return Err(HiloError::Cancelled);
        }
        let summary = response.content.trim().to_string();
        if summary.is_empty() {
            return Err(HiloError::Provider(
                "compaction returned an empty summary".to_string(),
            ));
        }
        store.append(
            session,
            EntryKind::Note {
                content: summary.clone(),
            },
        )?;
        session.meta.last_context_tokens = None;
        store.save_meta(&mut session.meta)?;
        Ok(CompactionOutcome {
            summary,
            entries_summarized,
            usage: response.usage,
        })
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
        self.run_turn_with_cancel(
            store,
            session,
            input,
            project_instructions,
            ui,
            &Cancellation::new(),
        )
        .await
    }

    /// Run one user turn with cooperative cancellation.
    pub async fn run_turn_with_cancel<U: AgentUi>(
        &self,
        store: &SessionStore,
        session: &mut Session,
        input: &str,
        project_instructions: Option<&str>,
        ui: &mut U,
        cancellation: &Cancellation,
    ) -> Result<TurnOutcome> {
        if input.trim().is_empty() {
            return Err(HiloError::Config("empty user message".to_string()));
        }
        if cancellation.is_cancelled() {
            return Err(HiloError::Cancelled);
        }

        store.append(
            session,
            EntryKind::User {
                content: input.to_string(),
            },
        )?;

        let started = Instant::now();
        let definitions = self.tool_definitions();
        let mut total_tool_calls = 0usize;
        let mut total_usage = TokenUsage::default();
        let mut context_tokens = None;
        let mut last_context_tokens = session.meta.last_context_tokens;

        for _ in 0..self.runtime.max_tool_iterations {
            if cancellation.is_cancelled() {
                return Err(HiloError::Cancelled);
            }
            if started.elapsed() > Duration::from_secs(self.runtime.max_turn_secs) {
                return Err(HiloError::Timeout(self.runtime.max_turn_secs));
            }

            // A previous round reported near-full usage and has now finished
            // all of its tool calls, so it is safe to summarize before the next
            // model request. This keeps call/result pairs intact in history.
            if self.should_auto_compact(last_context_tokens) {
                let compacted = self
                    .try_auto_compact(store, session, ui, cancellation)
                    .await?;
                if compacted {
                    context_tokens = None;
                }
            }

            let messages = self
                .context
                .build(session, project_instructions, &definitions);
            let request = ChatRequest {
                messages,
                tools: definitions.clone(),
                temperature: None,
            };

            let response = self.stream_response(request, ui, cancellation).await?;
            ui.on_usage(&response.usage);
            total_usage.accumulate(&response.usage);
            if let Some(input) = response.usage.input_tokens {
                context_tokens = Some(input);
            }
            let response_usage = response.usage.clone();
            let response_tokens = usage_total(&response_usage);
            session.meta.last_context_tokens = response_tokens;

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
                if self.should_auto_compact(response_tokens) {
                    let compacted = self
                        .try_auto_compact(store, session, ui, cancellation)
                        .await?;
                    if compacted {
                        context_tokens = None;
                    }
                }
                return Ok(TurnOutcome {
                    text: response.text,
                    tool_calls: total_tool_calls,
                    usage: response.usage,
                    total_usage,
                    context_tokens,
                    elapsed: started.elapsed(),
                });
            }
            last_context_tokens = response_tokens;

            let calls = response.tool_calls;
            for (index, call) in calls.iter().enumerate() {
                total_tool_calls += 1;
                if cancellation.is_cancelled() {
                    self.persist_cancelled_calls(store, session, ui, &calls[index..])?;
                    return Err(HiloError::Cancelled);
                }

                match self
                    .execute_call(call, ui, cancellation, ToolScope::root())
                    .await
                {
                    Ok(outcome) => {
                        store.append(
                            session,
                            EntryKind::ToolResult {
                                tool_call_id: call.id.clone(),
                                tool_name: call.name.clone(),
                                content: outcome.content,
                                is_error: outcome.is_error,
                            },
                        )?;
                    }
                    Err(error) if matches!(error, HiloError::Cancelled) => {
                        self.persist_cancelled_calls(store, session, ui, &calls[index..])?;
                        return Err(error);
                    }
                    Err(error) => return Err(error),
                }
            }
        }

        Err(HiloError::IterationLimit(self.runtime.max_tool_iterations))
    }

    /// Persist cancelled tool results so the append-only history stays a valid
    /// conversation: every assistant tool call still has a matching result.
    fn persist_cancelled_calls<U: AgentUi>(
        &self,
        store: &SessionStore,
        session: &mut Session,
        ui: &mut U,
        calls: &[ToolCall],
    ) -> Result<()> {
        for call in calls {
            ui.on_tool_cancelled(call, ToolScope::root());
            store.append(
                session,
                EntryKind::ToolResult {
                    tool_call_id: call.id.clone(),
                    tool_name: call.name.clone(),
                    content: TOOL_CANCELLED_RESULT.to_string(),
                    is_error: true,
                },
            )?;
        }
        Ok(())
    }

    /// Stream one model response, forwarding text and reasoning to the UI.
    async fn stream_response<U: AgentUi>(
        &self,
        request: ChatRequest,
        ui: &mut U,
        cancellation: &Cancellation,
    ) -> Result<StreamedResponse> {
        if cancellation.is_cancelled() {
            return Err(HiloError::Cancelled);
        }

        let mut stream = self.provider.stream_chat(request).await?;
        let mut text = String::new();
        let mut reasoning = String::new();
        let mut tool_calls = Vec::new();
        let mut usage = TokenUsage::default();
        let mut cancel_rx = cancellation.subscribe();

        loop {
            let next = tokio::select! {
                changed = cancel_rx.changed() => {
                    let _ = changed;
                    if *cancel_rx.borrow() {
                        return Err(HiloError::Cancelled);
                    }
                    continue;
                }
                next = stream.next() => next,
            };

            let Some(event) = next else {
                break;
            };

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

    /// Resolve, approve, and execute a single tool call.
    async fn execute_call<U: AgentUi>(
        &self,
        call: &ToolCall,
        ui: &mut U,
        cancellation: &Cancellation,
        scope: ToolScope,
    ) -> Result<ToolOutcome> {
        if cancellation.is_cancelled() {
            return Err(HiloError::Cancelled);
        }
        let tool_generation = cancellation.tool_generation();

        // Code Mode: one tool replaces the list, and its nested calls come back
        // through this same method so permissions and presentation match.
        let is_program =
            self.runtime.tool_mode == ToolMode::Code && call.name == program::TOOL_NAME;
        let tool = self.tools.get(&call.name);

        if tool.is_none() && !is_program {
            let outcome = ToolOutcome::error(format!(
                "unknown tool '{}'; available tools: {}",
                call.name,
                self.tools.names().join(", ")
            ));
            ui.on_tool_result(call, &outcome, scope.clone());
            return Ok(outcome);
        }

        // The script tool has no side effects of its own, so it is classified
        // read-only; every nested call is classified and approved separately.
        let risk = match &tool {
            Some(tool) => tool.risk(&call.arguments),
            None => program::risk(),
        };
        ui.on_tool_pending(call, scope.clone());

        match self.permissions.decide_for(&call.name, risk) {
            Decision::Allow => {}
            Decision::Ask => {
                let mut request = ApprovalRequest::new(call.name.clone(), risk, &call.arguments)
                    .with_working_dir(self.tool_context.working_dir.clone());
                if let Some(tool) = &tool
                    && let Some(detail) = tool.approval_preview(&self.tool_context, &call.arguments)
                {
                    request = request.with_ui_detail(detail);
                }
                let decision = tokio::select! {
                    _ = cancellation.cancelled() => {
                        ui.on_approval_closed(&request.id);
                        return Err(HiloError::Cancelled);
                    }
                    _ = cancellation.tool_cancelled(tool_generation) => {
                        ui.on_approval_closed(&request.id);
                        let outcome = ToolOutcome::error(TOOL_CANCELLED_RESULT);
                        ui.on_tool_result(call, &outcome, scope.clone());
                        return Ok(outcome);
                    }
                    result = tokio::time::timeout(
                        Duration::from_secs(self.runtime.approval_timeout_secs),
                        ui.approve(&request),
                    ) => {
                        match result {
                            Ok(decision) => decision,
                            Err(_) => {
                                ui.on_approval_closed(&request.id);
                                ApprovalDecision::Reject
                            }
                        }
                    }
                };

                if cancellation.is_cancelled() {
                    return Err(HiloError::Cancelled);
                }

                match decision {
                    ApprovalDecision::Allow => {}
                    ApprovalDecision::AlwaysAllow => self.permissions.grant(&call.name, risk),
                    ApprovalDecision::AlwaysAllowPersistent => {
                        self.permissions.grant_persistent(&call.name, risk)
                    }
                    ApprovalDecision::Reject => {
                        let outcome = ToolOutcome::error(format!(
                            "permission denied by user for tool '{}'",
                            call.name
                        ));
                        ui.on_tool_result(call, &outcome, scope.clone());
                        return Ok(outcome);
                    }
                }
            }
            Decision::Deny => {
                let outcome =
                    ToolOutcome::error(format!("permission policy denied tool '{}'", call.name));
                ui.on_tool_result(call, &outcome, scope.clone());
                return Ok(outcome);
            }
        }

        if cancellation.is_cancelled() {
            return Err(HiloError::Cancelled);
        }
        if cancellation.tool_generation() != tool_generation {
            let outcome = ToolOutcome::error(TOOL_CANCELLED_RESULT);
            ui.on_tool_result(call, &outcome, scope.clone());
            return Ok(outcome);
        }

        ui.on_tool_start(call, scope.clone());
        let outcome = match tool {
            Some(tool) => {
                if let Some(question) = tool.question(&call.arguments) {
                    match question {
                        Ok(request) => self.ask_user(&request, ui, cancellation).await?,
                        Err(message) => {
                            ToolOutcome::error(format!("invalid ask_user arguments: {message}"))
                        }
                    }
                } else {
                    let timeout = self.tool_context.timeout + Duration::from_secs(5);
                    tokio::select! {
                        _ = cancellation.cancelled() => {
                            return Err(HiloError::Cancelled);
                        }
                        _ = cancellation.tool_cancelled(tool_generation) => {
                            ToolOutcome::error(TOOL_CANCELLED_RESULT)
                        }
                        result = tokio::time::timeout(
                            timeout,
                            tool.execute(&self.tool_context, call.arguments.clone()),
                        ) => {
                            match result {
                                Ok(outcome) => outcome,
                                Err(_) => ToolOutcome::error(format!(
                                    "tool '{}' exceeded its {} second execution budget",
                                    call.name,
                                    timeout.as_secs()
                                )),
                            }
                        }
                    }
                }
            }
            None => {
                self.run_program(call, ui, cancellation, tool_generation, scope.clone())
                    .await?
            }
        };

        ui.on_tool_result(call, &outcome, scope.clone());
        Ok(outcome)
    }

    /// Show interactive questions through the UI and turn the answers into a
    /// structured tool result. Prompt time uses the approval timeout; dismissal
    /// is a recoverable error result while turn cancellation stays fatal.
    async fn ask_user<U: AgentUi>(
        &self,
        request: &QuestionRequest,
        ui: &mut U,
        cancellation: &Cancellation,
    ) -> Result<ToolOutcome> {
        let seconds = self.runtime.approval_timeout_secs;
        let response = tokio::select! {
            _ = cancellation.cancelled() => {
                ui.on_question_closed(&request.id);
                return Err(HiloError::Cancelled);
            }
            result = tokio::time::timeout(
                Duration::from_secs(seconds),
                ui.ask_user(request),
            ) => result,
        };
        if cancellation.is_cancelled() {
            ui.on_question_closed(&request.id);
            return Err(HiloError::Cancelled);
        }
        match response {
            Ok(Some(response)) => match serde_json::to_string_pretty(&response) {
                Ok(text) => Ok(ToolOutcome::ok(text)),
                Err(error) => Ok(ToolOutcome::error(format!(
                    "failed to encode user answers: {error}"
                ))),
            },
            Ok(None) => Ok(ToolOutcome::error(
                "the user dismissed the questions; no answers were provided",
            )),
            Err(_) => {
                ui.on_question_closed(&request.id);
                Ok(ToolOutcome::error(format!(
                    "the user did not answer within {seconds} seconds"
                )))
            }
        }
    }

    /// Run one Code Mode script. The interpreter runs on a blocking thread; it
    /// posts host calls here, and this task approves and executes each one with
    /// [`Agent::execute_call`], so nothing bypasses the permission layer.
    ///
    /// Presentation of this call itself (pending, start, result) is handled by
    /// the caller, exactly like a leaf tool.
    async fn run_program<U: AgentUi>(
        &self,
        call: &ToolCall,
        ui: &mut U,
        cancellation: &Cancellation,
        tool_generation: u64,
        scope: ToolScope,
    ) -> Result<ToolOutcome> {
        let Some(code) = call
            .arguments
            .get("code")
            .and_then(serde_json::Value::as_str)
        else {
            return Ok(ToolOutcome::error(
                "execute: missing required 'code' argument",
            ));
        };
        let code = code.to_string();

        let limits = program::limits(&self.runtime);
        let names = self.tools.names();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<program::HostCall>();
        // The interpreter only understands one cancellation flag, so bridge
        // both turn abort and cancel-current-tool requests into a script-local
        // signal. That keeps the outer turn alive when only the tool is
        // cancelled.
        let script_cancel = Cancellation::new();
        let bridge = {
            let turn_cancel = cancellation.clone();
            let script_cancel = script_cancel.clone();
            tokio::spawn(async move {
                tokio::select! {
                    _ = turn_cancel.cancelled() => script_cancel.cancel(),
                    _ = turn_cancel.tool_cancelled(tool_generation) => script_cancel.cancel(),
                }
            })
        };
        let mut handle = tokio::task::spawn_blocking(move || {
            let name_refs: Vec<&str> = names.iter().map(String::as_str).collect();
            program::run(&code, &name_refs, tx, limits, script_cancel)
        });

        let finished = loop {
            tokio::select! {
                Some(host) = rx.recv() => {
                    if cancellation.is_cancelled() || host.name == program::TOOL_NAME {
                        let message = if host.name == program::TOOL_NAME {
                            "a script cannot call 'execute'"
                        } else {
                            "turn cancelled"
                        };
                        let _ = host.reply.send(program::HostReply::error(message));
                        continue;
                    }

                    let nested = ToolCall {
                        id: crate::provider::types::new_call_id(),
                        name: host.name,
                        arguments: host.arguments,
                    };
                    let nested_scope = scope.nested(&call.id);
                    // Boxed to break the async recursion between this method and
                    // the nested call it performs.
                    let reply = match Box::pin(self.execute_call(
                        &nested,
                        ui,
                        cancellation,
                        nested_scope,
                    ))
                    .await
                    {
                        Ok(outcome) if outcome.is_error => program::HostReply::error(outcome.content),
                        Ok(outcome) => program::HostReply {
                            content: outcome.content,
                            is_error: false,
                        },
                        Err(HiloError::Cancelled) => program::HostReply::error("turn cancelled"),
                        Err(error) => return Err(error),
                    };
                    let _ = host.reply.send(reply);
                }
                done = &mut handle => {
                    break done;
                }
            }
        };

        bridge.abort();
        if cancellation.is_cancelled() {
            ui.on_tool_cancelled(call, scope.clone());
            return Err(HiloError::Cancelled);
        }
        if cancellation.tool_generation() != tool_generation {
            return Ok(ToolOutcome::error(TOOL_CANCELLED_RESULT));
        }

        let outcome = match finished {
            Ok(Ok(output)) => ToolOutcome::ok(output.text),
            Ok(Err(program::ProgramError::Cancelled)) => {
                ui.on_tool_cancelled(call, scope.clone());
                return Err(HiloError::Cancelled);
            }
            Ok(Err(program::ProgramError::Failed(message))) => {
                ToolOutcome::error(format!("execute failed: {message}"))
            }
            Err(error) => ToolOutcome::error(format!("execute task failed: {error}")),
        };

        Ok(outcome)
    }
}

fn compaction_prompt(instructions: Option<&str>) -> String {
    let mut prompt = String::from(
        "You are compacting a coding-agent session to free context space. \
         Write a concise but complete handoff summary so another model can \
         continue the work without seeing the original messages.\n\n\
         Structure the summary with these sections when relevant:\n\
         - Goal and constraints: the user's request, requirements, preferences, \
         and settled decisions (including rejected approaches and why).\n\
         - Progress: what has been completed and the current state.\n\
         - Changed files: exact repository paths and what changed in each.\n\
         - Checks: commands run, their outcomes, and tests that still fail.\n\
         - Open work: remaining TODOs, next steps, and unresolved questions.\n\n\
         Preserve exact file paths, symbol names, error messages, numbers, and \
         user-provided identifiers. Omit raw tool output unless essential. Do \
         not invent facts or claim work that did not happen.\n\n\
         Return only the summary text, with no preamble or markdown fence.",
    );
    if let Some(instructions) = instructions
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        prompt.push_str("\n\nAdditional instructions for this compaction:\n");
        prompt.push_str(instructions);
    }
    prompt
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compaction_prompt_requests_structured_handoff() {
        let prompt = compaction_prompt(Some("Keep API names."));
        for expected in [
            "Goal and constraints",
            "Changed files",
            "Checks",
            "Open work",
            "Keep API names.",
        ] {
            assert!(prompt.contains(expected), "missing {expected}");
        }
    }
}
