use async_trait::async_trait;
use serde_json::{Value, json};

use super::types::{Risk, Tool, ToolContext, ToolOutcome};

/// Create or overwrite a file inside the repository.
pub struct WriteTool;

#[async_trait]
impl Tool for WriteTool {
    fn name(&self) -> &str {
        "write"
    }

    fn description(&self) -> &str {
        "Create a new file or overwrite an existing file inside the repository. Parent directories are created as needed."
    }

    fn parameters(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "path": { "type": "string", "description": "Repository-relative file path" },
                "content": { "type": "string", "description": "Full file content to write" }
            },
            "required": ["path", "content"]
        })
    }

    fn risk(&self, _args: &Value) -> Risk {
        Risk::RepositoryWrite
    }

    fn approval_preview(&self, ctx: &ToolContext, args: &Value) -> Option<String> {
        let raw_path = args.get("path")?.as_str()?;
        let content = args.get("content")?.as_str()?;
        let path = ctx.resolve_for_write(raw_path).ok()?;
        if path.is_dir() {
            return None;
        }
        let before = if path.exists() {
            Some(std::fs::read_to_string(&path).ok()?)
        } else {
            None
        };
        Some(super::file_diff(raw_path, before.as_deref(), content))
    }

    async fn execute(&self, ctx: &ToolContext, args: Value) -> ToolOutcome {
        let Some(raw_path) = args.get("path").and_then(Value::as_str) else {
            return ToolOutcome::error("write: missing required 'path' argument");
        };
        let Some(content) = args.get("content").and_then(Value::as_str) else {
            return ToolOutcome::error("write: missing required 'content' argument");
        };

        let path = match ctx.resolve_for_write(raw_path) {
            Ok(path) => path,
            Err(error) => return ToolOutcome::error(error),
        };

        if path.is_dir() {
            return ToolOutcome::error(format!("'{}' is a directory", raw_path));
        }

        if let Some(parent) = path.parent()
            && let Err(error) = std::fs::create_dir_all(parent)
        {
            return ToolOutcome::error(format!(
                "cannot create parent directory '{}': {error}",
                parent.display()
            ));
        }

        if let Some(checkpoint) = &ctx.checkpoint
            && let Err(error) = checkpoint.record(&path)
        {
            return ToolOutcome::error(format!("write: {error}"));
        }

        let before = std::fs::read_to_string(&path).ok();
        match std::fs::write(&path, content) {
            Ok(()) => ToolOutcome::ok(format!(
                "Wrote {} bytes to {}",
                content.len(),
                path.strip_prefix(&ctx.working_dir)
                    .unwrap_or(&path)
                    .display()
            ))
            .with_ui_detail(super::file_diff(raw_path, before.as_deref(), content)),
            Err(error) => ToolOutcome::error(format!("cannot write '{}': {error}", path.display())),
        }
    }
}
