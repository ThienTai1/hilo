//! Agent runtime limits and tool execution settings.

use serde::{Deserialize, Serialize};

use super::defaults::{
    default_approval_timeout_secs, default_compaction_max_tokens, default_max_tool_iterations,
    default_max_tool_output_bytes, default_max_turn_secs, default_program_max_output_bytes,
    default_program_max_tool_calls, default_program_timeout_secs, default_provider_retry_delay_ms,
    default_read_limit_lines, default_tool_timeout_secs,
};

/// How the model reaches the tools.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ToolMode {
    /// Advertise every tool and execute one call per turn.
    #[default]
    Direct,
    /// Advertise a single `execute` tool that runs a script calling the other
    /// tools as functions (Code Mode).
    Code,
}

impl ToolMode {
    pub fn as_str(self) -> &'static str {
        match self {
            ToolMode::Direct => "direct",
            ToolMode::Code => "code",
        }
    }

    pub fn next(self) -> Self {
        match self {
            ToolMode::Direct => ToolMode::Code,
            ToolMode::Code => ToolMode::Direct,
        }
    }

    pub fn previous(self) -> Self {
        self.next()
    }
}

/// Optional limits and tool execution settings. A value of 0 for
/// `max_tool_iterations` or `max_turn_secs` leaves that bound disabled.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RuntimeConfig {
    /// Maximum model requests in one turn; 0 means unlimited.
    #[serde(default = "default_max_tool_iterations")]
    pub max_tool_iterations: usize,
    /// Wall-clock budget checked between model rounds; 0 means unlimited.
    #[serde(default = "default_max_turn_secs")]
    pub max_turn_secs: u64,
    #[serde(default = "default_tool_timeout_secs")]
    pub tool_timeout_secs: u64,
    #[serde(default = "default_max_tool_output_bytes")]
    pub max_tool_output_bytes: usize,
    /// Never send the whole repository; cap how much a single read can return.
    #[serde(default = "default_read_limit_lines")]
    pub read_limit_lines: usize,
    /// How long an approval prompt may wait before it is rejected.
    #[serde(default = "default_approval_timeout_secs")]
    pub approval_timeout_secs: u64,
    /// Advertise the tools directly, or behind a single scripted `execute` tool.
    #[serde(default)]
    pub tool_mode: ToolMode,
    /// Wall-clock budget for one script, excluding time spent inside tool calls.
    #[serde(default = "default_program_timeout_secs")]
    pub program_timeout_secs: u64,
    /// Maximum number of tool calls one script may make.
    #[serde(default = "default_program_max_tool_calls")]
    pub program_max_tool_calls: usize,
    /// Cap on the text a script can return to the model.
    #[serde(default = "default_program_max_output_bytes")]
    pub program_max_output_bytes: usize,
    /// Output-token budget for a compaction summary. On an empty-summary
    /// result compaction retries once with the larger of this value and the
    /// endpoint's configured `max_tokens`, so the retry never shrinks the
    /// provider default. Set to 0 to disable the retry override.
    #[serde(default = "default_compaction_max_tokens")]
    pub compaction_max_tokens: u32,
    /// Base delay before retrying a transient provider failure. Doubles on
    /// each retry (2s, 4s, 8s by default; at most 3 retries). Set to 0 in
    /// tests to disable the backoff sleep.
    #[serde(default = "default_provider_retry_delay_ms")]
    pub provider_retry_delay_ms: u64,
    /// Opt-in OS sandbox for `bash`. Defaults to off (commands run with your
    /// normal user permissions).
    #[serde(default)]
    pub shell_sandbox: ShellSandboxMode,
}

/// How shell commands are confined by the optional OS sandbox.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShellSandboxMode {
    /// Run shell commands directly, as before.
    #[default]
    Off,
    /// Restrict shell writes to the repository root and temp directories.
    Repo,
}

impl ShellSandboxMode {
    pub fn as_str(self) -> &'static str {
        match self {
            ShellSandboxMode::Off => "off",
            ShellSandboxMode::Repo => "repo",
        }
    }

    pub fn is_repo(self) -> bool {
        matches!(self, ShellSandboxMode::Repo)
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "off" | "none" | "disabled" | "0" | "false" | "no" => Some(ShellSandboxMode::Off),
            "repo" | "repo-only" | "repo_only" | "on" | "enabled" | "1" | "true" | "yes" => {
                Some(ShellSandboxMode::Repo)
            }
            _ => None,
        }
    }
}

impl Default for RuntimeConfig {
    fn default() -> Self {
        Self {
            max_tool_iterations: default_max_tool_iterations(),
            max_turn_secs: default_max_turn_secs(),
            tool_timeout_secs: default_tool_timeout_secs(),
            max_tool_output_bytes: default_max_tool_output_bytes(),
            read_limit_lines: default_read_limit_lines(),
            approval_timeout_secs: default_approval_timeout_secs(),
            tool_mode: ToolMode::Direct,
            program_timeout_secs: default_program_timeout_secs(),
            program_max_tool_calls: default_program_max_tool_calls(),
            program_max_output_bytes: default_program_max_output_bytes(),
            compaction_max_tokens: default_compaction_max_tokens(),
            provider_retry_delay_ms: default_provider_retry_delay_ms(),
            shell_sandbox: ShellSandboxMode::Off,
        }
    }
}
