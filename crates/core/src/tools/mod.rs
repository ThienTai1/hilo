pub mod ask;
pub mod bash;
pub mod desktop;
pub mod edit;
pub mod read;
pub mod registry;
pub mod search;
pub mod skill;
pub mod subagent;
pub mod types;
pub mod util;
pub mod web;
pub mod web_v2;
pub mod write;

use std::sync::Arc;

pub use desktop::DesktopUseTool;
pub use registry::ToolRegistry;
pub use types::{Risk, Tool, ToolContext, ToolOutcome};
pub use web::{WebFetchTool, WebSearchTool};
pub use web_v2::{ComputerUseTool, WebSearchV2Tool};

/// Build a bounded unified diff for presentation in the TUI.
pub(crate) fn file_diff(path: &str, before: Option<&str>, after: &str) -> String {
    const MAX_LINES: usize = 240;
    const MAX_BYTES: usize = 16_000;
    let before_lines: Vec<&str> = before.unwrap_or("").lines().collect();
    let after_lines: Vec<&str> = after.lines().collect();
    let mut prefix = 0;
    while prefix < before_lines.len().min(after_lines.len())
        && before_lines[prefix] == after_lines[prefix]
    {
        prefix += 1;
    }
    let mut suffix = 0;
    while suffix < before_lines.len().saturating_sub(prefix)
        && suffix < after_lines.len().saturating_sub(prefix)
        && before_lines[before_lines.len() - suffix - 1]
            == after_lines[after_lines.len() - suffix - 1]
    {
        suffix += 1;
    }
    if prefix == before_lines.len() && prefix == after_lines.len() {
        return format!("{path}: no textual changes");
    }
    let start = prefix.saturating_sub(3);
    let old_end = (before_lines.len() - suffix + 3).min(before_lines.len());
    let new_end = (after_lines.len() - suffix + 3).min(after_lines.len());
    let old_count = old_end - start;
    let new_count = new_end - start;
    let mut lines = vec![
        format!(
            "--- {}",
            if before.is_some() {
                format!("a/{path}")
            } else {
                "/dev/null".into()
            }
        ),
        format!("+++ b/{path}"),
        format!(
            "@@ -{},{} +{},{} @@",
            start + 1,
            old_count,
            start + 1,
            new_count
        ),
    ];
    lines.extend(
        before_lines[start..prefix]
            .iter()
            .map(|line| format!(" {line}")),
    );
    lines.extend(
        before_lines[prefix..before_lines.len() - suffix]
            .iter()
            .map(|line| format!("-{line}")),
    );
    lines.extend(
        after_lines[prefix..after_lines.len() - suffix]
            .iter()
            .map(|line| format!("+{line}")),
    );
    let suffix_context = suffix.min(3);
    lines.extend(
        before_lines[before_lines.len() - suffix_context..]
            .iter()
            .map(|line| format!(" {line}")),
    );
    let mut result = String::new();
    for line in lines.into_iter().take(MAX_LINES) {
        if result.len() + line.len() + 1 > MAX_BYTES {
            result.push_str("\n… diff truncated");
            break;
        }
        result.push_str(&line);
        result.push('\n');
    }
    result
}

/// Register the enabled built-in tools.
pub fn default_registry() -> ToolRegistry {
    let mut registry = ToolRegistry::new();
    registry.register(Arc::new(ask::AskUserTool));
    registry.register(Arc::new(read::ReadTool));
    registry.register(Arc::new(write::WriteTool));
    registry.register(Arc::new(edit::EditTool));
    registry.register(Arc::new(search::GrepTool));
    registry.register(Arc::new(search::GlobTool));
    registry.register(Arc::new(bash::BashTool));
    registry.register(Arc::new(web::WebSearchTool::new()));
    registry.register(Arc::new(web::WebFetchTool));
    registry
}

/// Register tools available to a child subagent (never includes `subagent`
/// itself to prevent unbounded recursion).
pub fn subagent_registry(read_only: bool) -> ToolRegistry {
    let mut registry = ToolRegistry::new();
    registry.register(Arc::new(read::ReadTool));
    registry.register(Arc::new(search::GrepTool));
    registry.register(Arc::new(search::GlobTool));
    registry.register(Arc::new(web::WebSearchTool::new()));
    registry.register(Arc::new(web::WebFetchTool));
    if !read_only {
        registry.register(Arc::new(write::WriteTool));
        registry.register(Arc::new(edit::EditTool));
        registry.register(Arc::new(bash::BashTool));
    }
    registry
}
