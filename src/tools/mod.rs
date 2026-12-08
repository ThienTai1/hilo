pub mod bash;
pub mod edit;
pub mod find;
pub mod git;
pub mod grep;
pub mod ls;
pub mod read;
pub mod registry;
pub mod types;
pub mod util;
pub mod write;

use std::sync::Arc;

pub use registry::ToolRegistry;
pub use types::{Risk, Tool, ToolContext, ToolOutcome};

/// Register the built-in coding tools.
pub fn default_registry() -> ToolRegistry {
    let mut registry = ToolRegistry::new();
    registry.register(Arc::new(read::ReadTool));
    registry.register(Arc::new(write::WriteTool));
    registry.register(Arc::new(edit::EditTool));
    registry.register(Arc::new(ls::LsTool));
    registry.register(Arc::new(grep::GrepTool));
    registry.register(Arc::new(find::FindTool));
    registry.register(Arc::new(bash::BashTool));
    registry.register(Arc::new(git::GitStatusTool));
    registry.register(Arc::new(git::GitDiffTool));
    registry
}
