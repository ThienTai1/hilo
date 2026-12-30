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
    /// A steering message preempts the active model stream or tool as soon as
    /// it arrives. The interrupted work is finalized (with cancelled results
    /// for any unfinished tool calls so history stays valid), the user message
    /// is appended, and the next model request is sent immediately. Messages
    /// that arrive when the model would otherwise stop keep the same turn
    /// running so the model can respond to them.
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
        let turn_suffix = uuid::Uuid::new_v4().simple().to_string();
        let turn_id = format!("t-{}", &turn_suffix[..8]);
        if trace::enabled() {
            trace::event(
                "turn.start",
                json!({
                    "session": session_id,
                    "turn": turn_id,
                    "endpoint": self.provider.name(),
                    "provider": self.provider.kind(),
                    "model": self.provider.model(),
                    "prompt": trace::preview(input),
                    "max_tool_iterations": self.runtime.max_tool_iterations,
                    "compaction_max_tokens": self.runtime.compaction_max_tokens,
                }),
            );
        }
        let result = trace::scope(
            trace::TraceContext::new(&session_id, &turn_id),
            self.run_turn_inner(
                store,
                session,
                input,
                project_instructions,
                ui,
                cancellation,
                steering,
            ),
        )
        .await;
        if trace::enabled() {
            let elapsed_ms = started.elapsed().as_millis() as u64;
            match &result {
                Ok(outcome) => trace::event(
                    "turn.end",
                    json!({
                        "session": session_id,
                        "turn": turn_id,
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
                        "turn": turn_id,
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

            // Any user messages that arrived while the previous request or
            // tool ran are appended now and included in the next request.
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
            if trace::enabled() {
                let context_chars: usize = request
                    .messages
                    .iter()
                    .map(|message| {
                        message.content.chars().count()
                            + message.reasoning.chars().count()
                            + message
                                .tool_calls
                                .iter()
                                .map(|call| {
                                    call.name.chars().count()
                                        + call.arguments.to_string().chars().count()
                                })
                                .sum::<usize>()
                    })
                    .sum();
                trace::event(
                    "context.assembled",
                    json!({
                        "request": request_index,
                        "messages": request.messages.len(),
                        "tools": request.tools.len(),
                        "chars": context_chars,
                    }),
                );
            }
            let response = self
                .stream_response(
                    request,
                    ui,
                    cancellation,
                    &session.meta.id,
                    request_index,
                    steering,
                )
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
            if !(response.interrupted
                && response.text.trim().is_empty()
                && response.tool_calls.is_empty())
            {
                store.append(
                    session,
                    EntryKind::Assistant {
                        content: response.text.clone(),
                        tool_calls: response.tool_calls.clone(),
                    },
                )?;
            }

            if response.interrupted {
                // A new user message cut the stream short. The loop's next
                // iteration appends it and immediately resends to the model.
                last_context_tokens = response_tokens;
                continue;
            }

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
            let mut preempted = false;
            for (index, call) in calls.iter().enumerate() {
                total_tool_calls += 1;
                if cancellation.is_cancelled() {
                    self.persist_cancelled_calls(store, session, ui, &calls[index..])?;
                    return Err(HiloError::Cancelled);
                }
                if !steering.is_empty() {
                    // A new user message arrived before this call started:
                    // cancel the rest of the batch so the conversation stays
                    // valid and immediately resend with the user message.
                    self.persist_cancelled_calls(store, session, ui, &calls[index..])?;
                    preempted = true;
                    break;
                }

                let mut interrupted_by_steering = false;
                let result = {
                    let call_future = self.execute_call(call, ui, cancellation, ToolScope::root());
                    tokio::pin!(call_future);
                    tokio::select! {
                        biased;
                        // Poll the tool first so it captures its cancellation
                        // generation before a steering arrival cancels it.
                        result = &mut call_future => result,
                        _ = steering.wait_nonempty() => {
                            interrupted_by_steering = true;
                            cancellation.cancel_tool();
                            call_future.await
                        }
                    }
                };
                match result {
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
                if interrupted_by_steering {
                    self.persist_cancelled_calls(store, session, ui, &calls[index + 1..])?;
                    preempted = true;
                    break;
                }
            }
            if preempted {
                continue;
            }
        }
    }

    /// Append every pending steering message to the session and notify the UI.
    /// Called only at request boundaries so tool call/result pairs stay intact.
    fn inject_steering<U: AgentUi>(
        &self,
        store: &SessionStore,
        session: &mut Session,
        ui: &mut U,
        steering: &Steering,
    ) -> Result<()> {
        for message in steering.drain() {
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
        }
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
