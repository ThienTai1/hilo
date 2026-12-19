use async_trait::async_trait;
use serde_json::{Value, json};

use super::{
    types::{Tool, ToolContext, ToolOutcome},
    util::{collect_files, relative_display},
};

/// Find files by glob pattern.
pub struct FindTool;

#[async_trait]
impl Tool for FindTool {
    fn name(&self) -> &'static str {
        "find"
    }

    fn description(&self) -> &'static str {
        "Find files using a glob pattern, for example '**/*.rs' or 'src/*.toml'."
    }

    fn parameters(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "pattern": { "type": "string", "description": "Glob pattern matched against repository-relative paths and file names" },
                "path": { "type": "string", "description": "Repository-relative directory to search (default '.')" },
                "max_results": { "type": "integer", "description": "Maximum files to return", "minimum": 1 }
            },
            "required": ["pattern"]
        })
    }

    async fn execute(&self, ctx: &ToolContext, args: Value) -> ToolOutcome {
        let Some(raw_pattern) = args.get("pattern").and_then(Value::as_str) else {
            return ToolOutcome::error("find: missing required 'pattern' argument");
        };
        let pattern = match glob::Pattern::new(raw_pattern) {
            Ok(pattern) => pattern,
            Err(error) => return ToolOutcome::error(format!("find: invalid glob: {error}")),
        };

        let raw_path = args.get("path").and_then(Value::as_str).unwrap_or(".");
        let root = match ctx.resolve_existing(raw_path) {
            Ok(path) => path,
            Err(error) => return ToolOutcome::error(error),
        };
        if !root.is_dir() {
            return ToolOutcome::error(format!("'{raw_path}' is not a directory"));
        }

        let max_results = args
            .get("max_results")
            .and_then(Value::as_u64)
            .map(|value| value.max(1) as usize)
            .unwrap_or(200);

        let mut output = String::new();
        let mut count = 0usize;
        for file in collect_files(&root, 20_000) {
            let relative = relative_display(&ctx.working_dir, &file);
            let name = file
                .file_name()
                .map(|name| name.to_string_lossy())
                .unwrap_or_default();
            if pattern.matches_path(&file) || pattern.matches(&relative) || pattern.matches(&name) {
                output.push_str(&relative);
                output.push('\n');
                count += 1;
                if count >= max_results {
                    output.push_str("...[hit max_results]\n");
                    break;
                }
            }
        }

        if count == 0 {
            ToolOutcome::ok(format!(
                "No files matching '{raw_pattern}' under {raw_path}"
            ))
        } else {
            ToolOutcome::ok(ctx.truncate(&output))
        }
    }
}
