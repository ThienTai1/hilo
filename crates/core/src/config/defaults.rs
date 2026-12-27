//! Serde defaults shared by configuration sections.

pub(super) fn default_true() -> bool {
    true
}

pub(super) fn default_web_v2_engine() -> String {
    "duckduckgo".to_string()
}

pub(super) fn default_web_v2_timeout() -> u64 {
    30
}

pub(super) fn default_timeout_secs() -> u64 {
    60
}

pub(super) fn default_trace_preview_chars() -> usize {
    160
}

pub(super) fn default_max_tokens() -> u32 {
    4096
}

/// Larger than [`default_max_tokens`] so a compaction retry has room for a
/// reasoning model's thinking plus the summary itself.
pub(super) fn default_compaction_max_tokens() -> u32 {
    8192
}

pub(super) fn default_provider_retry_delay_ms() -> u64 {
    2000
}

/// 0 means no configured cap; the agent loop runs until the model stops.
pub(super) fn default_max_tool_iterations() -> usize {
    0
}

/// 0 means no configured wall-clock cap on a turn.
pub(super) fn default_max_turn_secs() -> u64 {
    0
}

pub(super) fn default_tool_timeout_secs() -> u64 {
    60
}

pub(super) fn default_max_tool_output_bytes() -> usize {
    100_000
}

pub(super) fn default_read_limit_lines() -> usize {
    400
}

pub(super) fn default_approval_timeout_secs() -> u64 {
    300
}

pub(super) fn default_program_timeout_secs() -> u64 {
    120
}

pub(super) fn default_program_max_tool_calls() -> usize {
    64
}

pub(super) fn default_program_max_output_bytes() -> usize {
    20_000
}
