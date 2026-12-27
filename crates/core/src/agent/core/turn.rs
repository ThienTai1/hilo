//! Turn execution, tool loop, and cancelled tool-result persistence.

use super::helpers::usage_total;
use serde_json::json;

use super::*;

impl Agent {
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
        let steering = Steering::new();
        self.run_turn_with_steering(
            store,
            session,
            input,
            project_instructions,
            ui,
            cancellation,
            &steering,
        )
        .await
    }

    /// Run one user turn with cooperative cancellation and mid-turn steering.
    ///
    /// A steering message is injected as a user entry after the current
    /// assistant response and all of its tool calls finish, before the next
    /// model request. Messages that arrive when the model would otherwise stop
    /// keep the same turn running so the model can respond to them.
    #[allow(clippy::too_many_arguments)]
    pub async fn run_turn_with_steering<U: AgentUi>(
        &self,
        store: &SessionStore,
        session: &mut Session,
        input: &str,
        project_instructions: Option<&str>,
        ui: &mut U,
        cancellation: &Cancellation,
        steering: &Steering,
    ) -> Result<TurnOutcome> {
        let started = Instant::now();
        let session_id = session.meta.id.clone();
        if trace::enabled() {
            trace::event(
                "turn.start",
                json!({
                    "session": session_id,
                    "endpoint": self.provider.name(),
                    "provider": self.provider.kind(),
                    "model": self.provider.model(),
                    "prompt": trace::preview(input),
                    "max_tool_iterations": self.runtime.max_tool_iterations,
                    "compaction_max_tokens": self.runtime.compaction_max_tokens,
                }),
            );
        }
        let result = self
            .run_turn_inner(
                store,
                session,
                input,
                project_instructions,
                ui,
                cancellation,
                steering,
            )
            .await;
        if trace::enabled() {
            let elapsed_ms = started.elapsed().as_millis() as u64;
            match &result {
                Ok(outcome) => trace::event(
                    "turn.end",
                    json!({
                        "session": session_id,
                        "outcome": "ok",
                        "text_chars": outcome.text.chars().count(),
                        "empty": outcome.text.trim().is_empty(),
                        "tool_calls": outcome.tool_calls,
                        "input_tokens": outcome.total_usage.input_tokens,
                        "output_tokens": outcome.total_usage.output_tokens,
                        "elapsed_ms": elapsed_ms,
                    }),
                ),
                Err(error) => trace::error(
                    "turn.error",
                    json!({
                        "session": session_id,
                        "outcome": "error",
                        "error": error.to_string(),
                        "elapsed_ms": elapsed_ms,
                    }),
                ),
            }
        }
        result
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) async fn run_turn_inner<U: AgentUi>(
        &self,
        store: &SessionStore,
        session: &mut Session,
        input: &str,
        project_instructions: Option<&str>,
        ui: &mut U,
        cancellation: &Cancellation,
        steering: &Steering,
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
        let mut request_index = 0usize;

        let mut iterations = 0usize;
        loop {
            if self.runtime.max_tool_iterations > 0
                && iterations >= self.runtime.max_tool_iterations
            {
                return Err(HiloError::IterationLimit(self.runtime.max_tool_iterations));
            }
            iterations += 1;
            if cancellation.is_cancelled() {
                return Err(HiloError::Cancelled);
            }
            if self.runtime.max_turn_secs > 0
                && started.elapsed() > Duration::from_secs(self.runtime.max_turn_secs)
            {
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

            // A steering message waits for the previous assistant response and
            // every tool call from it. Inject one message per request, matching
            // Pi's default one-at-a-time steering mode.
            self.inject_steering(store, session, ui, steering)?;

            let messages = self
                .context
                .build(session, project_instructions, &definitions);
            let request = ChatRequest {
                messages,
                tools: definitions.clone(),
                temperature: None,
                max_tokens: None,
            };

            request_index += 1;
            let response = self
                .stream_response(request, ui, cancellation, &session.meta.id, request_index)
                .await?;
            ui.on_response_accepted();
            ui.on_usage(&response.usage);
            total_usage.accumulate(&response.usage);
            if let Some(input) = response.usage.input_tokens {
                context_tokens = Some(input);
            }
            let response_usage = response.usage.clone();
            let response_tokens = usage_total(&response_usage);
            session.meta.last_context_tokens = response_tokens;

            if trace::enabled() && response.text.trim().is_empty() && response.tool_calls.is_empty()
            {
                trace::warn(
                    "assistant.empty",
                    json!({
                        "session": session.meta.id,
                        "request": request_index,
                        "finish_reason": response.finish_reason,
                        "reasoning": trace::preview(&response.reasoning),
                        "input_tokens": response.usage.input_tokens,
                        "output_tokens": response.usage.output_tokens,
                    }),
                );
            }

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
                let mut compacted = false;
                if self.should_auto_compact(response_tokens) {
                    compacted = self
                        .try_auto_compact(store, session, ui, cancellation)
                        .await?;
                    if compacted {
                        context_tokens = None;
                    }
                }
                if !steering.is_empty() {
                    // The next request continues this turn. Do not let the
                    // next loop iteration auto-compact the stale pre-steering
                    // usage again, or re-compact right after summarizing.
                    last_context_tokens = (!compacted).then_some(response_tokens).flatten();
                    continue;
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
    }

    /// Append one steering message to the session and notify the UI. Called
    /// only at request boundaries so tool call/result pairs stay intact.
    fn inject_steering<U: AgentUi>(
        &self,
        store: &SessionStore,
        session: &mut Session,
        ui: &mut U,
        steering: &Steering,
    ) -> Result<()> {
        let Some(message) = steering.pop() else {
            return Ok(());
        };
        if trace::enabled() {
            trace::event(
                "turn.steer",
                json!({
                    "session": session.meta.id,
                    "prompt": trace::preview(&message),
                }),
            );
        }
        store.append(
            session,
            EntryKind::User {
                content: message.clone(),
            },
        )?;
        ui.on_steering(&message);
        Ok(())
    }

    /// Persist cancelled tool results so the append-only history stays a valid
    /// conversation: every assistant tool call still has a matching result.
    pub(super) fn persist_cancelled_calls<U: AgentUi>(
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
}
