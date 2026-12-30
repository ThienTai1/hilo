//! Shared response data, tracing, validation, and compaction prompt helpers.

use serde_json::json;

use super::*;

/// One streamed provider response collected before validation and persistence.
pub(super) struct StreamedResponse {
    pub(super) text: String,
    pub(super) reasoning: String,
    pub(super) tool_calls: Vec<ToolCall>,
    pub(super) usage: TokenUsage,
    pub(super) finish_reason: Option<String>,
    /// The stream was cut short because a new user message arrived. Partial
    /// text/reasoning is kept and the turn immediately resends to the model.
    pub(super) interrupted: bool,
}

pub(super) fn usage_total(usage: &TokenUsage) -> Option<u64> {
    (usage.input_tokens.is_some() || usage.output_tokens.is_some()).then(|| {
        usage
            .input_tokens
            .unwrap_or(0)
            .saturating_add(usage.output_tokens.unwrap_or(0))
    })
}

pub(super) fn trace_tool_outcome(
    call: &ToolCall,
    scope: &ToolScope,
    outcome: &ToolOutcome,
    started: Instant,
) {
    if !trace::enabled() {
        return;
    }
    let fields = json!({
        "tool": call.name,
        "call": call.id,
        "parent": scope.parent_id,
        "depth": scope.depth,
        "is_error": outcome.is_error,
        "elapsed_ms": started.elapsed().as_millis() as u64,
        "output": trace::preview(&outcome.content),
    });
    if outcome.is_error {
        trace::warn("tool.end", fields);
    } else {
        trace::event("tool.end", fields);
    }
}

/// Some servers recover an unclosed reasoning block by re-emitting the same
/// text as the visible answer. Keep the answer and drop the duplicate
/// reasoning stream so it is not shown or persisted twice.
pub(super) fn reasoning_duplicates_text(reasoning: &str, text: &str) -> bool {
    let reasoning = reasoning.trim();
    !reasoning.is_empty() && reasoning == text.trim()
}

pub(super) fn validate_finish_reason(reason: Option<&str>) -> Result<()> {
    retry::validate_finish_reason(reason)
}

pub(super) fn validate_streamed_response(response: &StreamedResponse) -> Result<()> {
    let Some(reason) = response
        .finish_reason
        .as_deref()
        .map(str::trim)
        .filter(|reason| !reason.is_empty())
    else {
        return Err(HiloError::Provider(
            "provider stream ended without a finish reason".to_string(),
        ));
    };
    validate_finish_reason(Some(reason))?;
    if response.text.trim().is_empty() && response.tool_calls.is_empty() {
        let mut message = String::from("provider returned an empty response");
        let mut details = vec![format!("finish_reason: {reason}")];
        let reasoning_chars = response.reasoning.trim().chars().count();
        if reasoning_chars > 0 {
            details.push(format!(
                "{reasoning_chars} chars of reasoning, no visible answer"
            ));
        }
        if !details.is_empty() {
            message.push_str(" (");
            message.push_str(&details.join("; "));
            message.push(')');
        }
        return Err(HiloError::Provider(message));
    }
    Ok(())
}

pub(super) fn compaction_prompt(instructions: Option<&str>) -> String {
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

/// Build a diagnostic message for an empty compaction summary, noting the
/// finish reason and whether the model produced reasoning but no answer, so a
/// reasoning model that exhausted its output budget is distinguishable from a
/// model that simply returned nothing.
pub(super) fn empty_summary_message(response: &ChatResponse) -> String {
    let mut message = String::from("compaction returned an empty summary");
    let mut details = Vec::new();
    if let Some(reason) = response.finish_reason.as_deref() {
        details.push(format!("finish_reason: {reason}"));
    }
    let reasoning_len = response.reasoning.trim().len();
    if reasoning_len > 0 {
        details.push(format!("{reasoning_len} chars of reasoning, no answer"));
    }
    if response.finish_reason.as_deref() == Some("length") {
        details.push(
            "output budget exhausted before the summary; raise \
             [runtime].compaction_max_tokens"
                .to_string(),
        );
    }
    if !details.is_empty() {
        message.push_str(" (");
        message.push_str(&details.join("; "));
        message.push(')');
    }
    message
}
