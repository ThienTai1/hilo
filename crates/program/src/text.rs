//! UTF-8-safe truncation helpers for script output and prints.

pub(super) fn truncate_prefix(text: &str, max: usize) -> &str {
    if text.len() <= max {
        return text;
    }
    let mut end = max;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

/// Truncate on a UTF-8 boundary and append a marker, matching the caller's
/// tool-output truncation format so Code Mode and direct mode report the same.
pub(super) fn truncate_bytes(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_string();
    }
    let end = truncate_prefix(text, max).len();
    format!(
        "{}\n...[truncated {} bytes]",
        &text[..end],
        text.len().saturating_sub(end)
    )
}
