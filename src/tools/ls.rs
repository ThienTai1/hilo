use async_trait::async_trait;
use serde_json::{Value, json};

use super::{
    types::{Tool, ToolContext, ToolOutcome},
    util::relative_display,
};

/// List a directory (non-recursive).
pub struct LsTool;

#[async_trait]
impl Tool for LsTool {
    fn name(&self) -> &'static str {
        "ls"
    }

    fn description(&self) -> &'static str {
        "List the entries of a repository directory. Directories are shown with a trailing slash."
    }

    fn parameters(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "path": { "type": "string", "description": "Repository-relative directory path (default '.')" }
            }
        })
    }

    async fn execute(&self, ctx: &ToolContext, args: Value) -> ToolOutcome {
        let raw_path = args.get("path").and_then(Value::as_str).unwrap_or(".");
        let path = match ctx.resolve_existing(raw_path) {
            Ok(path) => path,
            Err(error) => return ToolOutcome::error(error),
        };

        if !path.is_dir() {
            return ToolOutcome::error(format!("'{raw_path}' is not a directory"));
        }

        let entries = match std::fs::read_dir(&path) {
            Ok(entries) => entries,
            Err(error) => {
                return ToolOutcome::error(format!("cannot list '{}': {error}", path.display()));
            }
        };

        let mut names: Vec<String> = Vec::new();
        for entry in entries.flatten() {
            let file_type = entry.file_type().ok();
            let name = entry.file_name().to_string_lossy().to_string();
            let suffix = if file_type.map(|t| t.is_dir()).unwrap_or(false) {
                "/"
            } else {
                ""
            };
            names.push(format!("{name}{suffix}"));
        }
        names.sort();

        if names.is_empty() {
            return ToolOutcome::ok(format!("{raw_path} is empty"));
        }

        let mut output = format!("{}:\n", relative_display(&ctx.working_dir, &path));
        for name in names {
            output.push_str(&format!("  {name}\n"));
        }
        ToolOutcome::ok(ctx.truncate(&output))
    }
}
