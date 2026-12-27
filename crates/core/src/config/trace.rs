//! Opt-in diagnostic trace configuration.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use super::defaults::default_trace_preview_chars;

/// Opt-in diagnostic trace written as JSON Lines. Disabled by default because
/// trace files can contain short excerpts of conversation and tool output.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TraceConfig {
    /// Write trace events for turns, model calls, compaction, and tools.
    #[serde(default)]
    pub enabled: bool,
    /// Trace file path. Defaults to `<data_dir>/traces/trace.jsonl`.
    #[serde(default)]
    pub path: Option<PathBuf>,
    /// Maximum characters included in text/reasoning previews. Set to 0 to
    /// record only lengths and metadata.
    #[serde(default = "default_trace_preview_chars")]
    pub preview_chars: usize,
}

impl Default for TraceConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            path: None,
            preview_chars: default_trace_preview_chars(),
        }
    }
}
