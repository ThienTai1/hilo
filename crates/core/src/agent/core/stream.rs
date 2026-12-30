//! Provider stream collection, retries, and streamed response validation.

use super::helpers::{StreamedResponse, reasoning_duplicates_text, validate_streamed_response};
use serde_json::json;

use super::*;

fn interrupted_response() -> StreamedResponse {
    StreamedResponse {
        text: String::new(),
        reasoning: String::new(),
        tool_calls: Vec::new(),
        usage: TokenUsage::default(),
        finish_reason: None,
        interrupted: true,
    }
}

impl Agent {
    /// Stream one model response, forwarding text and reasoning to the UI.
    /// Transient provider failures, invalid finish reasons, and empty streams
    /// are retried a bounded number of times with exponential backoff.
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn stream_response<U: AgentUi>(
        &self,
        request: ChatRequest,
        ui: &mut U,
        cancellation: &Cancellation,
        session_id: &str,
        request_index: usize,
        steering: &Steering,
    ) -> Result<StreamedResponse> {
        let mut retry_count = 0usize;
        loop {
            if cancellation.is_cancelled() {
                return Err(HiloError::Cancelled);
            }
            let attempt_result = self
                .stream_response_attempt(
                    &request,
                    ui,
                    cancellation,
                    session_id,
                    request_index,
                    retry_count + 1,
                    steering,
                )
                .await;
            let error = match attempt_result {
                Ok(response) if response.interrupted => return Ok(response),
                Ok(response) => match validate_streamed_response(&response) {
                    Ok(()) => return Ok(response),
                    Err(error) => {
                        if trace::enabled() {
                            if response.text.trim().is_empty() && response.tool_calls.is_empty() {
                                trace::warn(
                                    "assistant.empty",
                                    json!({
                                        "session": session_id,
                                        "request": request_index,
                                        "attempt": retry_count + 1,
                                        "finish_reason": response.finish_reason,
                                        "reasoning": trace::preview(&response.reasoning),
                                        "input_tokens": response.usage.input_tokens,
                                        "output_tokens": response.usage.output_tokens,
                                    }),
                                );
                            }
                            trace::error(
                                "assistant.response.invalid",
                                json!({
                                    "session": session_id,
                                    "request": request_index,
                                    "attempt": retry_count + 1,
                                    "finish_reason": response.finish_reason,
                                    "text_chars": response.text.chars().count(),
                                    "reasoning_chars": response.reasoning.chars().count(),
                                    "tool_calls": response.tool_calls.len(),
                                    "error": error.to_string(),
                                }),
                            );
                        }
                        error
                    }
                },
                Err(error) => error,
            };

            let retryable = !matches!(error, HiloError::Cancelled)
                && !cancellation.is_cancelled()
                && retry::is_retryable(&error);
            // The attempt is not accepted, so any streamed partial output must
            // disappear before a retry begins or the error reaches the user.
            // A user cancellation keeps the partial output they already saw.
            if !matches!(error, HiloError::Cancelled) && !cancellation.is_cancelled() {
                ui.on_response_discarded();
            }
            if !retryable || retry_count >= retry::MAX_PROVIDER_RETRIES {
                if retry_count > 0 && trace::enabled() {
                    trace::warn(
                        "provider.retry.exhausted",
                        json!({
                            "session": session_id,
                            "request": request_index,
                            "operation": "stream",
                            "attempts": retry_count + 1,
                            "error": error.to_string(),
                        }),
                    );
                }
                return Err(error);
            }
            retry_count += 1;
            let delay_ms = self.retry_delay(retry_count).as_millis() as u64;
            if trace::enabled() {
                trace::warn(
                    "provider.retry",
                    json!({
                        "session": session_id,
                        "request": request_index,
                        "operation": "stream",
                        "retry": retry_count,
                        "max_retries": retry::MAX_PROVIDER_RETRIES,
                        "delay_ms": delay_ms,
                        "error": error.to_string(),
                    }),
                );
            }
            tokio::select! {
                _ = steering.wait_nonempty() => {
                    return Ok(interrupted_response());
                }
                _ = cancellation.cancelled() => return Err(HiloError::Cancelled),
                result = self.wait_before_retry(retry_count, cancellation) => result?,
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) async fn stream_response_attempt<U: AgentUi>(
        &self,
        request: &ChatRequest,
        ui: &mut U,
        cancellation: &Cancellation,
        session_id: &str,
        request_index: usize,
        attempt: usize,
        steering: &Steering,
    ) -> Result<StreamedResponse> {
        let started = Instant::now();
        if trace::enabled() {
            trace::event(
                "provider.request",
                json!({
                    "request": request_index,
                    "attempt": attempt,
                    "endpoint": self.provider.name(),
                    "provider": self.provider.kind(),
                    "model": self.provider.model(),
                    "messages": request.messages.len(),
                    "tools": request.tools.len(),
                }),
            );
        }
        // Opening the HTTP stream can block while a remote endpoint loads a
        // model or before it flushes response headers. Race that wait against
        // cancellation and new user messages so either interrupts promptly.
        let stream_result = tokio::select! {
            biased;
            _ = cancellation.cancelled() => return Err(HiloError::Cancelled),
            _ = steering.wait_nonempty() => return Ok(interrupted_response()),
            result = self.provider.stream_chat(request.clone()) => result,
        };
        if cancellation.is_cancelled() {
            return Err(HiloError::Cancelled);
        }
        if !steering.is_empty() {
            return Ok(interrupted_response());
        }
        let mut stream = match stream_result {
            Ok(stream) => stream,
            Err(error) => {
                if trace::enabled() {
                    trace::error(
                        "assistant.request_error",
                        json!({
                            "session": session_id,
                            "request": request_index,
                            "attempt": attempt,
                            "elapsed_ms": started.elapsed().as_millis() as u64,
                            "error": error.to_string(),
                        }),
                    );
                }
                return Err(error);
            }
        };
        let mut text = String::new();
        let mut reasoning = String::new();
        let mut tool_calls = Vec::new();
        let mut usage = TokenUsage::default();
        let mut finish_reason = None;
        let mut interrupted = false;
        let mut first_token_ms: Option<u64> = None;
        let mut last_progress = Instant::now();
        let mut cancel_rx = cancellation.subscribe();
        // A cancellation that landed while `stream_chat` was starting is
        // already marked as seen by `subscribe`, so check the current value
        // instead of relying only on the next change notification.
        if *cancel_rx.borrow() {
            return Err(HiloError::Cancelled);
        }

        loop {
            let next = tokio::select! {
                biased;
                _ = steering.wait_nonempty() => {
                    interrupted = true;
                    break;
                }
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
                    if first_token_ms.is_none() && !delta.is_empty() {
                        let elapsed_ms = started.elapsed().as_millis() as u64;
                        first_token_ms = Some(elapsed_ms);
                        if trace::enabled() {
                            trace::event(
                                "assistant.first_token",
                                json!({
                                    "request": request_index,
                                    "attempt": attempt,
                                    "kind": "reasoning",
                                    "elapsed_ms": elapsed_ms,
                                }),
                            );
                        }
                    }
                    reasoning.push_str(&delta);
                    ui.on_reasoning(&delta);
                }
                StreamEvent::Text(delta) => {
                    if first_token_ms.is_none() && !delta.is_empty() {
                        let elapsed_ms = started.elapsed().as_millis() as u64;
                        first_token_ms = Some(elapsed_ms);
                        if trace::enabled() {
                            trace::event(
                                "assistant.first_token",
                                json!({
                                    "request": request_index,
                                    "attempt": attempt,
                                    "kind": "text",
                                    "elapsed_ms": elapsed_ms,
                                }),
                            );
                        }
                    }
                    text.push_str(&delta);
                    ui.on_text(&delta);
                }
                StreamEvent::ToolCall(call) => {
                    if trace::enabled() {
                        trace::event(
                            "assistant.tool_call",
                            json!({
                                "request": request_index,
                                "attempt": attempt,
                                "call": call.id,
                                "tool": call.name,
                                "arguments": trace::preview(&call.arguments.to_string()),
                            }),
                        );
                    }
                    tool_calls.push(call);
                }
                StreamEvent::Usage(token_usage) => usage = token_usage,
                StreamEvent::Done {
                    finish_reason: reason,
                } => finish_reason = reason,
            }
            if trace::enabled()
                && first_token_ms.is_some()
                && last_progress.elapsed() >= Duration::from_secs(1)
            {
                last_progress = Instant::now();
                trace::event(
                    "assistant.stream",
                    json!({
                        "request": request_index,
                        "attempt": attempt,
                        "elapsed_ms": started.elapsed().as_millis() as u64,
                        "text_chars": text.chars().count(),
                        "reasoning_chars": reasoning.chars().count(),
                    }),
                );
            }
        }

        if interrupted {
            // Never persist an incomplete tool-call batch; partial visible text
            // and reasoning are kept so the interrupted answer still appears in
            // the conversation before the user's new message.
            tool_calls.clear();
        } else if reasoning_duplicates_text(&reasoning, &text) {
            reasoning.clear();
            ui.on_reasoning_discarded();
        }
        let response = StreamedResponse {
            text,
            reasoning,
            tool_calls,
            usage,
            finish_reason,
            interrupted,
        };
        if trace::enabled() {
            trace::event(
                "assistant.response",
                json!({
                    "session": session_id,
                    "request": request_index,
                    "attempt": attempt,
                    "elapsed_ms": started.elapsed().as_millis() as u64,
                    "first_token_ms": first_token_ms,
                    "finish_reason": response.finish_reason,
                    "text": trace::preview(&response.text),
                    "reasoning": trace::preview(&response.reasoning),
                    "tool_calls": response.tool_calls.len(),
                    "input_tokens": response.usage.input_tokens,
                    "output_tokens": response.usage.output_tokens,
                }),
            );
        }
        Ok(response)
    }
}
