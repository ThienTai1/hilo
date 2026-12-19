use async_trait::async_trait;
use serde_json::{Value, json};

use super::types::{Tool, ToolContext, ToolOutcome};

/// Read a file, optionally a bounded line range, with line numbers.
pub struct ReadTool;

#[async_trait]
impl Tool for ReadTool {
    fn name(&self) -> &'static str {
        "read"
    }

    fn description(&self) -> &'static str {
        "Read a text file in the repository. Returns numbered lines. Use offset and limit to page through large files."
    }

    fn parameters(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "path": { "type": "string", "description": "Repository-relative file path" },
                "offset": { "type": "integer", "description": "1-based first line to read", "minimum": 1 },
                "limit": { "type": "integer", "description": "Maximum number of lines to read", "minimum": 1 }
            },
            "required": ["path"]
        })
    }

    async fn execute(&self, ctx: &ToolContext, args: Value) -> ToolOutcome {
        let Some(raw_path) = args.get("path").and_then(Value::as_str) else {
            return ToolOutcome::error("read: missing required 'path' argument");
        };

        let path = match ctx.resolve_existing(raw_path) {
            Ok(path) => path,
            Err(error) => return ToolOutcome::error(error),
        };

        if path.is_dir() {
            return ToolOutcome::error(format!(
                "'{}' is a directory; use the ls tool instead",
                raw_path
            ));
        }

        let content = match std::fs::read_to_string(&path) {
            Ok(content) => content,
            Err(error) => {
                return ToolOutcome::error(format!("cannot read '{}': {error}", path.display()));
            }
        };

        let offset = args
            .get("offset")
            .and_then(Value::as_u64)
            .unwrap_or(1)
            .max(1) as usize;
        let limit = args
            .get("limit")
            .and_then(Value::as_u64)
            .map(|value| value.max(1) as usize)
            .unwrap_or(ctx.read_limit_lines);

        let total = content.lines().count();
        let mut output = String::new();
        let mut shown = 0usize;
        for (index, line) in content.lines().enumerate().skip(offset - 1).take(limit) {
            output.push_str(&format!("{:>6}\t{}\n", index + 1, line));
            shown += 1;
        }

        if shown == 0 {
            return ToolOutcome::ok(format!(
                "(no lines; file has {total} lines and offset was {offset})"
            ));
        }

        output.push_str(&format!(
            "\n[lines {}-{} of {total}]\n",
            offset,
            offset + shown - 1
        ));
        ToolOutcome::ok(ctx.truncate(&output))
    }
}
