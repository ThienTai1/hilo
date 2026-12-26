//! Classification of provider failures into retryable transient errors and
//! non-retryable errors such as quota exhaustion, bad credentials, content
//! filters, or invalid requests.

use crate::error::{HiloError, Result};

/// Validate a provider stop reason before accepting a response. Known success
/// reasons pass; content-policy/refusal reasons fail without retrying; error
/// and network reasons are ordinary retryable provider failures. A missing
/// reason is allowed here; streaming callers reject it separately.
pub(crate) fn validate_finish_reason(reason: Option<&str>) -> Result<()> {
    let Some(reason) = reason.map(str::trim).filter(|reason| !reason.is_empty()) else {
        return Ok(());
    };
    let lower = reason.to_ascii_lowercase();
    match lower.as_str() {
        "stop" | "end" | "end_turn" | "length" | "max_tokens" | "max_output_tokens"
        | "tool_calls" | "function_call" | "tool_use" | "stop_sequence" | "completed"
        | "complete" | "pause_turn" => Ok(()),
        "content_filter" | "content-filter" | "refusal" | "safety" | "prohibited_content"
        | "blocklist" | "spii" | "recitation" | "image_safety" | "language" | "blocked" => {
            Err(HiloError::Provider(format!(
                "provider finish_reason: {reason} (content filtered or refused)"
            )))
        }
        _ => Err(HiloError::Provider(format!(
            "provider finish_reason: {reason}"
        ))),
    }
}

/// Upper bound on automatic retries for one provider request.
pub(crate) const MAX_PROVIDER_RETRIES: usize = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RetryClass {
    Retryable,
    NonRetryable,
}

/// Decide whether a failed provider request is likely to succeed on a retry.
pub(crate) fn is_retryable(error: &HiloError) -> bool {
    classify(error) == RetryClass::Retryable
}

pub(crate) fn classify(error: &HiloError) -> RetryClass {
    match error {
        HiloError::Http(error) => {
            if error.is_builder() || error.is_redirect() {
                RetryClass::NonRetryable
            } else {
                RetryClass::Retryable
            }
        }
        HiloError::Io(_) => RetryClass::Retryable,
        HiloError::Provider(message) => classify_message(message),
        HiloError::Cancelled
        | HiloError::Auth(_)
        | HiloError::Config(_)
        | HiloError::Tool(_)
        | HiloError::Session(_)
        | HiloError::Update(_)
        | HiloError::Checkpoint(_)
        | HiloError::PermissionDenied(_)
        | HiloError::IterationLimit(_)
        | HiloError::Timeout(_)
        | HiloError::Json(_)
        | HiloError::TomlDeserialize(_)
        | HiloError::TomlSerialize(_) => RetryClass::NonRetryable,
    }
}

/// Classify provider error text. Quota/billing/credential/content-policy
/// failures fail fast; transient network, gateway, and stream failures retry.
pub(crate) fn classify_message(message: &str) -> RetryClass {
    let lower = message.to_ascii_lowercase();

    const NON_RETRYABLE: &[&str] = &[
        "content_filter",
        "content filter",
        "content-filter",
        "finish_reason: content_filter",
        "refusal",
        "refused",
        "prohibited_content",
        "blocked the prompt",
        "safety",
        "blocklist",
        "spii",
        "insufficient_quota",
        "quota",
        "billing",
        "out of budget",
        "usage limit",
        "available balance",
        "invalid api key",
        "incorrect api key",
        "missing api key",
        "no api key",
        "unauthorized",
        "authentication",
        "forbidden",
        "permission denied",
        "context length",
        "context window",
        "maximum context",
        "too many tokens",
        "prompt is too long",
        "invalid_request",
        "invalid request",
        "bad request",
        "unprocessable",
        "model not found",
        "does not exist",
    ];
    if NON_RETRYABLE.iter().any(|pattern| lower.contains(pattern)) {
        return RetryClass::NonRetryable;
    }

    // Plain 4xx responses are deterministic client errors. Some gateways report
    // rate-limit statuses as 429; those were handled by the retryable pass below.
    for status in [400, 401, 403, 404, 405, 413, 422] {
        if lower.contains(&format!("http {status}")) || lower.contains(&format!("status {status}"))
        {
            return RetryClass::NonRetryable;
        }
    }

    const RETRYABLE: &[&str] = &[
        "rate limit",
        "rate_limit",
        "too many requests",
        "throttl",
        "overloaded",
        "server_busy",
        "temporarily unavailable",
        "service unavailable",
        "at capacity",
        "high demand",
        "timeout",
        "timed out",
        "idle for",
        "connection",
        "network",
        "reset by peer",
        "broken pipe",
        "unexpected eof",
        "connection closed",
        "stream closed",
        "stream ended",
        "without a finish",
        "without finish",
        "before a terminal",
        "before response.completed",
        "before completion",
        "interrupted",
        "disconnected",
        "try again",
        "please retry",
        "empty response",
        "empty stream",
        "no choices",
        "no content",
        "no finish reason",
        "finish_reason: error",
        "finish_reason: network_error",
        "finish reason: error",
        "malformed_response",
        "provider returned an error",
        "upstream",
        "econnreset",
        "econnrefused",
        "etimedout",
        "epipe",
        "eai_again",
    ];
    if RETRYABLE.iter().any(|pattern| lower.contains(pattern)) {
        return RetryClass::Retryable;
    }

    for status in [408, 409, 425, 429, 500, 502, 503, 504, 520, 524, 525] {
        if lower.contains(&format!("http {status}")) || lower.contains(&format!("status {status}"))
        {
            return RetryClass::Retryable;
        }
    }

    RetryClass::NonRetryable
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retries_transient_failures() {
        for message in [
            "openai endpoint 'x' returned HTTP 503: server busy",
            "openai endpoint 'x' returned HTTP 429: rate limit reached",
            "provider stream idle for 120 seconds",
            "provider returned an empty response (finish_reason: length)",
            "provider finish_reason: network_error",
            "connection reset by peer",
            "google endpoint 'x' stream ended without a finish reason",
        ] {
            assert_eq!(
                classify_message(message),
                RetryClass::Retryable,
                "{message}"
            );
        }
    }

    #[test]
    fn finish_reason_validation_classifies_stop_reasons() {
        for reason in [
            "stop",
            "end",
            "length",
            "tool_calls",
            "function_call",
            "stop_sequence",
        ] {
            assert!(validate_finish_reason(Some(reason)).is_ok(), "{reason}");
        }
        for reason in [
            "error",
            "network_error",
            "malformed_response",
            "something_new",
        ] {
            let error = validate_finish_reason(Some(reason)).unwrap_err();
            assert!(
                error
                    .to_string()
                    .contains(&format!("finish_reason: {reason}")),
                "{error}"
            );
        }
        for reason in ["content_filter", "refusal", "safety"] {
            let error = validate_finish_reason(Some(reason)).unwrap_err();
            assert!(
                error.to_string().contains("content filtered or refused"),
                "{error}"
            );
            assert!(!is_retryable(&error), "{reason} should fail fast");
        }
        for reason in ["error", "network_error"] {
            let error = validate_finish_reason(Some(reason)).unwrap_err();
            assert!(is_retryable(&error), "{reason} should retry");
        }
        assert!(validate_finish_reason(None).is_ok());
        assert!(validate_finish_reason(Some("  ")).is_ok());
    }

    #[test]
    fn does_not_retry_quota_auth_or_filter_failures() {
        for message in [
            "openai endpoint 'x' returned HTTP 401: invalid api key",
            "openai endpoint 'x' returned HTTP 429: insufficient_quota",
            "openai endpoint 'x' returned HTTP 400: bad request",
            "provider finish_reason: content_filter",
            "google endpoint 'x' blocked the prompt: SAFETY",
            "compaction returned an empty summary (finish_reason: length)",
        ] {
            assert_eq!(
                classify_message(message),
                RetryClass::NonRetryable,
                "{message}"
            );
        }
    }
}
