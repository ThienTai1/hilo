//! Session compaction, retry policy, and compaction requests.

use super::helpers::{compaction_prompt, empty_summary_message, validate_finish_reason};
use serde_json::json;

use super::*;

impl Agent {
    pub(super) fn should_auto_compact(&self, used_tokens: Option<u64>) -> bool {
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
    pub(super) async fn try_auto_compact<U: AgentUi>(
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
    pub(super) fn tool_definitions(&self) -> Vec<ToolDefinition> {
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
        let started = Instant::now();
        if trace::enabled() {
            trace::event(
                "compaction.start",
                json!({
                    "session": session.meta.id,
                    "entries": session.entries.len(),
                    "instructions": instructions.map(trace::preview),
                }),
            );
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

        // First pass uses the endpoint's default output budget. Reasoning
        // models can spend that whole budget on thinking and return an empty
        // summary, so on an empty result we retry once with a larger,
        // configurable budget before giving up.
        let mut response = self.compaction_chat(&messages, None, cancellation).await?;
        let mut summary = response.content.trim().to_string();
        if summary.is_empty() {
            if trace::enabled() {
                trace::warn(
                    "compaction.empty",
                    json!({
                        "session": session.meta.id,
                        "attempt": 1,
                        "finish_reason": response.finish_reason,
                        "reasoning": trace::preview(&response.reasoning),
                        "usage": response.usage,
                    }),
                );
            }
            let retry_budget = self.compaction_retry_budget();
            if let Some(retry_budget) = retry_budget {
                match self
                    .compaction_chat(&messages, Some(retry_budget), cancellation)
                    .await
                {
                    Ok(retry) => {
                        response = retry;
                        summary = response.content.trim().to_string();
                    }
                    Err(error @ HiloError::Cancelled) => return Err(error),
                    Err(error) => {
                        if trace::enabled() {
                            trace::warn(
                                "compaction.retry_error",
                                json!({
                                    "session": session.meta.id,
                                    "retry_budget": retry_budget,
                                    "error": error.to_string(),
                                }),
                            );
                        }
                        return Err(error);
                    }
                }
            }
            if summary.is_empty() {
                if trace::enabled() {
                    trace::warn(
                        "compaction.empty",
                        json!({
                            "session": session.meta.id,
                            "attempt": 2,
                            "finish_reason": response.finish_reason,
                            "reasoning": trace::preview(&response.reasoning),
                            "usage": response.usage,
                            "retry_budget": retry_budget,
                        }),
                    );
                }
                return Err(HiloError::Provider(empty_summary_message(&response)));
            }
        }
        store.append(
            session,
            EntryKind::Note {
                content: summary.clone(),
            },
        )?;
        session.meta.last_context_tokens = None;
        store.save_meta(&mut session.meta)?;
        if trace::enabled() {
            trace::event(
                "compaction.end",
                json!({
                    "session": session.meta.id,
                    "entries_summarized": entries_summarized,
                    "summary": trace::preview(&summary),
                    "finish_reason": response.finish_reason,
                    "usage": response.usage,
                    "elapsed_ms": started.elapsed().as_millis() as u64,
                }),
            );
        }
        Ok(CompactionOutcome {
            summary,
            entries_summarized,
            usage: response.usage,
        })
    }

    /// Retry budget for a compaction summary that came back empty. It is the
    /// larger of the runtime setting and the endpoint's default output cap, so
    /// compaction never retries with a smaller budget than the first attempt.
    pub(super) fn compaction_retry_budget(&self) -> Option<u32> {
        if self.runtime.compaction_max_tokens == 0 {
            return None;
        }
        let endpoint_default = self.provider.default_max_tokens().unwrap_or(0);
        Some(self.runtime.compaction_max_tokens.max(endpoint_default))
    }

    /// Delay before retry number `retry` (1-based), exponential from the
    /// configured base delay.
    pub(super) fn retry_delay(&self, retry: usize) -> Duration {
        let exponent = retry.saturating_sub(1).min(20) as u32;
        let multiplier = 1u64.checked_shl(exponent).unwrap_or(u64::MAX);
        Duration::from_millis(
            self.runtime
                .provider_retry_delay_ms
                .saturating_mul(multiplier),
        )
    }

    pub(super) async fn wait_before_retry(
        &self,
        retry: usize,
        cancellation: &Cancellation,
    ) -> Result<()> {
        if cancellation.is_cancelled() {
            return Err(HiloError::Cancelled);
        }
        let delay = self.retry_delay(retry);
        if delay.is_zero() {
            return Ok(());
        }
        tokio::select! {
            _ = cancellation.cancelled() => Err(HiloError::Cancelled),
            _ = tokio::time::sleep(delay) => Ok(()),
        }
    }

    /// Send the compaction summarization request with an optional per-request
    /// output-token cap. `max_tokens` of `None` uses the endpoint default.
    pub(super) async fn compaction_chat(
        &self,
        messages: &[Message],
        max_tokens: Option<u32>,
        cancellation: &Cancellation,
    ) -> Result<ChatResponse> {
        let mut retry_count = 0usize;
        loop {
            if cancellation.is_cancelled() {
                return Err(HiloError::Cancelled);
            }
            let started = Instant::now();
            if trace::enabled() {
                trace::event(
                    "compaction.request",
                    json!({
                        "messages": messages.len(),
                        "max_tokens": max_tokens,
                        "attempt": retry_count + 1,
                    }),
                );
            }
            let max_turn_secs = self.runtime.max_turn_secs;
            let result = tokio::select! {
                _ = cancellation.cancelled() => return Err(HiloError::Cancelled),
                result = async {
                    let chat = self.provider.chat(ChatRequest {
                        messages: messages.to_vec(),
                        tools: Vec::new(),
                        temperature: None,
                        max_tokens,
                    });
                    if max_turn_secs == 0 {
                        chat.await
                    } else {
                        match tokio::time::timeout(Duration::from_secs(max_turn_secs), chat).await {
                            Ok(response) => response,
                            Err(_) => Err(HiloError::Timeout(max_turn_secs)),
                        }
                    }
                } => result,
            };
            if cancellation.is_cancelled() {
                return Err(HiloError::Cancelled);
            }
            let result = result.and_then(|response| {
                validate_finish_reason(response.finish_reason.as_deref())?;
                Ok(response)
            });
            match result {
                Ok(response) => {
                    if trace::enabled() {
                        trace::event(
                            "compaction.response",
                            json!({
                                "elapsed_ms": started.elapsed().as_millis() as u64,
                                "attempt": retry_count + 1,
                                "finish_reason": response.finish_reason,
                                "text": trace::preview(&response.content),
                                "reasoning": trace::preview(&response.reasoning),
                                "usage": response.usage,
                            }),
                        );
                    }
                    return Ok(response);
                }
                Err(error) => {
                    let retryable =
                        !matches!(error, HiloError::Cancelled) && retry::is_retryable(&error);
                    if !retryable || retry_count >= retry::MAX_PROVIDER_RETRIES {
                        if retry_count > 0 && trace::enabled() {
                            trace::warn(
                                "provider.retry.exhausted",
                                json!({
                                    "operation": "compaction",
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
                                "operation": "compaction",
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
        }
    }
}
