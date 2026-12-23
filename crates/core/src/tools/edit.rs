use async_trait::async_trait;
use serde_json::{Value, json};

use super::types::{Risk, Tool, ToolContext, ToolOutcome};

/// Replace an exact snippet in an existing file.
pub struct EditTool;

#[async_trait]
impl Tool for EditTool {
    fn name(&self) -> &str {
        "edit"
    }

    fn description(&self) -> &str {
        "Apply a bounded edit to an existing file by replacing an exact string. Fails unless old_string occurs exactly once, unless replace_all is true."
    }

    fn parameters(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "path": { "type": "string", "description": "Repository-relative file path" },
                "old_string": { "type": "string", "description": "Exact text to replace" },
                "new_string": { "type": "string", "description": "Replacement text" },
                "replace_all": { "type": "boolean", "description": "Replace every occurrence instead of exactly one", "default": false }
            },
            "required": ["path", "old_string", "new_string"]
        })
    }

    fn risk(&self, _args: &Value) -> Risk {
        Risk::RepositoryWrite
    }

    fn approval_preview(&self, ctx: &ToolContext, args: &Value) -> Option<String> {
        let raw_path = args.get("path")?.as_str()?;
        let old_string = args.get("old_string")?.as_str()?;
        let new_string = args.get("new_string")?.as_str()?;
        if old_string.is_empty() {
            return None;
        }
        let replace_all = args
            .get("replace_all")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let path = ctx.resolve_existing(raw_path).ok()?;
        let content = std::fs::read_to_string(&path).ok()?;
        let occurrences = content.matches(old_string).count();
        if occurrences == 0 || (occurrences > 1 && !replace_all) {
            return None;
        }
        let updated = if replace_all {
            content.replace(old_string, new_string)
        } else {
            content.replacen(old_string, new_string, 1)
        };
        Some(super::file_diff(raw_path, Some(&content), &updated))
    }

    async fn execute(&self, ctx: &ToolContext, args: Value) -> ToolOutcome {
        let Some(raw_path) = args.get("path").and_then(Value::as_str) else {
            return ToolOutcome::error("edit: missing required 'path' argument");
        };
        let Some(old_string) = args.get("old_string").and_then(Value::as_str) else {
            return ToolOutcome::error("edit: missing required 'old_string' argument");
        };
        let Some(new_string) = args.get("new_string").and_then(Value::as_str) else {
            return ToolOutcome::error("edit: missing required 'new_string' argument");
        };
        let replace_all = args
            .get("replace_all")
            .and_then(Value::as_bool)
            .unwrap_or(false);

        if old_string.is_empty() {
            return ToolOutcome::error("edit: 'old_string' must not be empty");
        }

        let path = match ctx.resolve_existing(raw_path) {
            Ok(path) => path,
            Err(error) => return ToolOutcome::error(error),
        };

        let content = match std::fs::read_to_string(&path) {
            Ok(content) => content,
            Err(error) => {
                return ToolOutcome::error(format!("cannot read '{}': {error}", path.display()));
            }
        };

        let occurrences = content.matches(old_string).count();
        if occurrences == 0 {
            return ToolOutcome::error(format!("edit: old_string was not found in '{}'", raw_path));
        }
        if occurrences > 1 && !replace_all {
            return ToolOutcome::error(format!(
                "edit: old_string occurs {occurrences} times in '{raw_path}'; provide more context or set replace_all=true"
            ));
        }

        let updated = if replace_all {
            content.replace(old_string, new_string)
        } else {
            content.replacen(old_string, new_string, 1)
        };

        if let Some(checkpoint) = &ctx.checkpoint
            && let Err(error) = checkpoint.record(&path)
        {
            return ToolOutcome::error(format!("edit: {error}"));
        }

        match std::fs::write(&path, &updated) {
            Ok(()) => ToolOutcome::ok(format!(
                "Replaced {occurrences} occurrence(s) in {raw_path}"
            ))
            .with_ui_detail(super::file_diff(raw_path, Some(&content), &updated)),
            Err(error) => ToolOutcome::error(format!("cannot write '{}': {error}", path.display())),
        }
    }
}
