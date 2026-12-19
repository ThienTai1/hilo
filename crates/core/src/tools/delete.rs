use async_trait::async_trait;
use serde_json::{Value, json};

use super::types::{Risk, Tool, ToolContext, ToolOutcome};

/// Delete a file inside the repository.
pub struct DeleteTool;

#[async_trait]
impl Tool for DeleteTool {
    fn name(&self) -> &'static str {
        "delete"
    }

    fn description(&self) -> &'static str {
        "Delete a file inside the repository. This removes the file itself; use this tool when a file should no longer exist. Directories cannot be deleted."
    }

    fn parameters(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "path": { "type": "string", "description": "Repository-relative path of the file to delete" }
            },
            "required": ["path"]
        })
    }

    fn risk(&self, _args: &Value) -> Risk {
        Risk::RepositoryWrite
    }

    async fn execute(&self, ctx: &ToolContext, args: Value) -> ToolOutcome {
        let Some(raw_path) = args.get("path").and_then(Value::as_str) else {
            return ToolOutcome::error("delete: missing required 'path' argument");
        };
        let path = match ctx.resolve_existing(raw_path) {
            Ok(path) => path,
            Err(error) => return ToolOutcome::error(error),
        };
        if path.is_dir() {
            return ToolOutcome::error(format!(
                "'{raw_path}' is a directory; delete only removes files"
            ));
        }
        match std::fs::remove_file(&path) {
            Ok(()) => ToolOutcome::ok(format!(
                "Deleted {}",
                path.strip_prefix(&ctx.working_dir)
                    .unwrap_or(&path)
                    .display()
            ))
            .with_ui_detail(format!("--- a/{raw_path}\n+++ /dev/null\n file deleted")),
            Err(error) => {
                ToolOutcome::error(format!("cannot delete '{}': {error}", path.display()))
            }
        }
    }
}
