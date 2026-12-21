//! Adapter between `hilo-core` and the standalone `hilo-program` interpreter
//! crate.
//!
//! The interpreter knows nothing about Hilo's runtime configuration, provider
//! types, tool registry, or permission layer. This module owns those
//! conversions so the dependency points from core to the program crate, not
//! the other way around.

use std::sync::Arc;

use hilo_program::{Cancellation as ProgramCancellation, Definition};
pub use hilo_program::{HostCall, HostReply, Limits, Output, ProgramError, TOOL_NAME};
use tokio::sync::mpsc::UnboundedSender;

use crate::agent::Cancellation;
use crate::config::RuntimeConfig;
use crate::provider::ToolDefinition;
use crate::tools::{Risk, ToolRegistry};

/// QuickJS heap budget for one script. Generous enough for normal string and
/// JSON work, small enough that a runaway allocation fails the script rather
/// than the host process.
const PROGRAM_MEMORY_BYTES: usize = 64 * 1024 * 1024;

impl ProgramCancellation for Cancellation {
    fn is_cancelled(&self) -> bool {
        Cancellation::is_cancelled(self)
    }
}

/// The script has no side effects of its own: every effect is a nested tool
/// call, so this tool is classified as read-only and each nested call carries
/// its own risk.
pub fn risk() -> Risk {
    Risk::ReadOnly
}

/// Build the `execute` tool definition for the registered tools.
pub fn definition(tools: &ToolRegistry) -> ToolDefinition {
    let names = tools.names();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let Definition {
        name,
        description,
        parameters,
    } = hilo_program::definition(&names);
    ToolDefinition {
        name,
        description,
        parameters,
    }
}

/// Derive script budgets from the runtime configuration.
pub fn limits(runtime: &RuntimeConfig) -> Limits {
    Limits {
        timeout: std::time::Duration::from_secs(runtime.program_timeout_secs.max(1)),
        reply_timeout: std::time::Duration::from_secs(
            runtime.approval_timeout_secs + runtime.tool_timeout_secs + 60,
        ),
        max_tool_calls: runtime.program_max_tool_calls.max(1),
        max_output_bytes: runtime.program_max_output_bytes.max(1),
        max_memory_bytes: PROGRAM_MEMORY_BYTES,
    }
}

/// Run one script on the current blocking thread.
pub fn run(
    code: &str,
    tools: &[&str],
    sender: UnboundedSender<HostCall>,
    limits: Limits,
    cancellation: Cancellation,
) -> Result<Output, ProgramError> {
    let cancellation: Arc<dyn ProgramCancellation> = Arc::new(cancellation);
    hilo_program::run(code, tools, sender, limits, cancellation)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::default_registry;

    #[test]
    fn definition_documents_every_registered_tool() {
        let registry = default_registry();
        let definition = definition(&registry);
        for name in registry.names() {
            assert!(
                definition.description.contains(name.as_str()),
                "tool '{name}' has no documented script function"
            );
        }
        assert!(definition.description.contains("read(path)"));
        assert!(definition.description.contains("JavaScript"));
        assert_eq!(definition.name, TOOL_NAME);
    }
}
