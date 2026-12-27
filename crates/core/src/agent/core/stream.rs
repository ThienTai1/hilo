//! Provider stream collection, retries, and streamed response validation.

use super::helpers::{StreamedResponse, reasoning_duplicates_text, validate_streamed_response};
use serde_json::json;

use super::*;

impl Agent {
    /// Stream one model response, forwarding text and reasoning to the UI.
    /// Transient provider failures, invalid finish reasons, and empty streams
    /// are retried a bounded number of times with exponential backoff.
    pub(super) async fn stream_response<U: AgentUi>(
        &self,
        request: ChatRequest,
        ui: &mut U,
        cancellation: &Cancellation,
        session_id: &str,
        request_index: usize,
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
                )
                .await;
            let error = match attempt_result {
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
            self.wait_before_retry(retry_count, cancellation).await?;
        }
    }

    pub(super) async fn stream_response_attempt<U: AgentUi>(
        &self,
        request: &ChatRequest,
        ui: &mut U,
        cancellation: &Cancellation,
        session_id: &str,
        request_index: usize,
        attempt: usize,
    ) -> Result<StreamedResponse> {
        let started = Instant::now();
        let mut stream = match self.provider.stream_chat(request.clone()).await {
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
                StreamEvent::Done {
                    finish_reason: reason,
                } => finish_reason = reason,
            }
        }

        if reasoning_duplicates_text(&reasoning, &text) {
            reasoning.clear();
            ui.on_reasoning_discarded();
        }
        let response = StreamedResponse {
            text,
            reasoning,
            tool_calls,
            usage,
            finish_reason,
        };
        if trace::enabled() {
            trace::event(
                "assistant.response",
                json!({
                    "session": session_id,
                    "request": request_index,
                    "attempt": attempt,
                    "elapsed_ms": started.elapsed().as_millis() as u64,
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
