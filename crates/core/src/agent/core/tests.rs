//! Compaction helper tests.

use super::helpers::{compaction_prompt, empty_summary_message, reasoning_duplicates_text};
use super::*;

#[test]
fn duplicate_reasoning_detection_requires_a_nonempty_exact_match() {
    assert!(reasoning_duplicates_text("answer\n", " answer "));
    assert!(!reasoning_duplicates_text("", ""));
    assert!(!reasoning_duplicates_text("reasoning", "answer"));
    assert!(!reasoning_duplicates_text("reasoning", ""));
}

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

#[test]
fn empty_summary_message_is_diagnostic() {
    // A length-truncated response with reasoning points at the budget.
    let truncated = ChatResponse {
        content: String::new(),
        reasoning: "thinking hard".to_string(),
        finish_reason: Some("length".to_string()),
        ..ChatResponse::default()
    };
    let message = empty_summary_message(&truncated);
    assert!(message.contains("empty summary"));
    assert!(message.contains("finish_reason: length"));
    assert!(message.contains("compaction_max_tokens"));

    // A truly empty response gives no misleading budget hint.
    let message = empty_summary_message(&ChatResponse::default());
    assert_eq!(message, "compaction returned an empty summary");
}
