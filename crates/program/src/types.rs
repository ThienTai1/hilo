//! Public budgets, host-call types, output, and failure modes.

use std::time::Duration;

use serde_json::Value;
use std::sync::mpsc::Sender;

/// Budgets for one script run.
#[derive(Debug, Clone)]
pub struct Limits {
    /// Wall-clock budget, excluding time spent waiting on tool calls.
    pub timeout: Duration,
    /// How long a single nested call may block before the script gives up.
    /// Covers an approval prompt plus the tool's own timeout.
    pub reply_timeout: Duration,
    pub max_tool_calls: usize,
    pub max_output_bytes: usize,
    /// QuickJS heap limit. Exceeding it fails the script instead of letting it
    /// exhaust the host process.
    pub max_memory_bytes: usize,
}

/// A cooperative cancellation signal observed by the interpreter.
pub trait Cancellation: Send + Sync {
    fn is_cancelled(&self) -> bool;
}

/// A nested tool call the script asked for, plus the channel that answers it.
pub struct HostCall {
    pub name: String,
    pub arguments: Value,
    pub reply: Sender<HostReply>,
}

/// The result of one nested tool call, as the script sees it.
pub struct HostReply {
    pub content: String,
    pub is_error: bool,
}

impl HostReply {
    pub fn error(message: impl Into<String>) -> Self {
        Self {
            content: message.into(),
            is_error: true,
        }
    }
}

/// What a finished script produced.
#[derive(Debug, Clone)]
pub struct Output {
    pub text: String,
    pub calls: usize,
}

/// Why a script did not finish.
#[derive(Debug)]
pub enum ProgramError {
    /// The turn was cancelled; the caller reports its own cancelled error.
    Cancelled,
    /// The script failed to compile or run. Recoverable: the model sees this.
    Failed(String),
}

impl ProgramError {
    pub(super) fn failed(message: impl Into<String>) -> Self {
        ProgramError::Failed(message.into())
    }
}
