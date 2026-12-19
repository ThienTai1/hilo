use async_trait::async_trait;
use regex::Regex;
use serde_json::{Value, json};

use super::{
    types::{Tool, ToolContext, ToolOutcome},
    util::{collect_files, relative_display},
};

/// Search text across repository files.
pub struct GrepTool;

#[async_trait]
impl Tool for GrepTool {
    fn name(&self) -> &'static str {
        "grep"
    }

    fn description(&self) -> &'static str {
        "Search repository files with a regular expression. Returns path, line number, and matching line."
    }

    fn parameters(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "pattern": { "type": "string", "description": "Regular expression to search for" },
                "path": { "type": "string", "description": "Repository-relative directory to search (default '.')" },
                "include": { "type": "string", "description": "Optional glob filter for file names, e.g. '*.rs'" },
                "max_results": { "type": "integer", "description": "Maximum matches to return", "minimum": 1 }
            },
            "required": ["pattern"]
        })
    }

    async fn execute(&self, ctx: &ToolContext, args: Value) -> ToolOutcome {
        let Some(pattern) = args.get("pattern").and_then(Value::as_str) else {
            return ToolOutcome::error("grep: missing required 'pattern' argument");
        };
        let regex = match Regex::new(pattern) {
            Ok(regex) => regex,
            Err(error) => return ToolOutcome::error(format!("grep: invalid regex: {error}")),
        };

        let raw_path = args.get("path").and_then(Value::as_str).unwrap_or(".");
        let root = match ctx.resolve_existing(raw_path) {
            Ok(path) => path,
            Err(error) => return ToolOutcome::error(error),
        };

        let include = match args.get("include").and_then(Value::as_str) {
            Some(glob) => match glob::Pattern::new(glob) {
                Ok(pattern) => Some(pattern),
                Err(error) => {
                    return ToolOutcome::error(format!("grep: invalid include glob: {error}"));
                }
            },
            None => None,
        };
        let max_results = args
            .get("max_results")
            .and_then(Value::as_u64)
            .map(|value| value.max(1) as usize)
            .unwrap_or(200);

        let mut output = String::new();
        let mut matches = 0usize;

        'files: for file in collect_files(&root, 5000) {
            let relative = relative_display(&ctx.working_dir, &file);
            if let Some(pattern) = &include {
                let name = file
                    .file_name()
                    .map(|name| name.to_string_lossy())
                    .unwrap_or_default();
                if !pattern.matches(&relative) && !pattern.matches(&name) {
                    continue;
                }
            }

            let Ok(metadata) = file.metadata() else {
                continue;
            };
            if metadata.len() > 1_000_000 {
                continue;
            }
            let Ok(content) = std::fs::read_to_string(&file) else {
                continue;
            };

            for (index, line) in content.lines().enumerate() {
                if regex.is_match(line) {
                    let line = line.trim_end();
                    let line = if line.chars().count() > 300 {
                        let short: String = line.chars().take(300).collect();
                        format!("{short}…")
                    } else {
                        line.to_string()
                    };
                    output.push_str(&format!("{relative}:{}: {line}\n", index + 1));
                    matches += 1;
                    if matches >= max_results {
                        output.push_str("...[hit max_results]\n");
                        break 'files;
                    }
                }
            }
        }

        if matches == 0 {
            ToolOutcome::ok(format!("No matches for /{pattern}/ under {raw_path}"))
        } else {
            ToolOutcome::ok(ctx.truncate(&output))
        }
    }
}
