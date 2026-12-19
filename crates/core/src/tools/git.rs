use async_trait::async_trait;
use serde_json::{Value, json};

use super::{
    types::{Tool, ToolContext, ToolOutcome},
    util::run_process,
};

/// Inspect `git status`.
pub struct GitStatusTool;

#[async_trait]
impl Tool for GitStatusTool {
    fn name(&self) -> &'static str {
        "git_status"
    }

    fn description(&self) -> &'static str {
        "Show the working tree status, including the current branch, as porcelain output."
    }

    fn parameters(&self) -> Value {
        json!({ "type": "object", "properties": {} })
    }

    async fn execute(&self, ctx: &ToolContext, _args: Value) -> ToolOutcome {
        let args = vec![
            "status".to_string(),
            "--porcelain=v1".to_string(),
            "--branch".to_string(),
        ];
        match run_process(
            &ctx.working_dir,
            "git",
            &args,
            ctx.timeout,
            ctx.max_output_bytes,
        )
        .await
        {
            Ok(result) if result.success => {
                if result.output.trim().is_empty() {
                    ToolOutcome::ok("Working tree clean")
                } else {
                    ToolOutcome::ok(result.output)
                }
            }
            Ok(result) => ToolOutcome {
                content: result.output,
                is_error: true,
                ui_detail: None,
            },
            Err(error) => ToolOutcome::error(error),
        }
    }
}

/// Inspect `git diff`.
pub struct GitDiffTool;

#[async_trait]
impl Tool for GitDiffTool {
    fn name(&self) -> &'static str {
        "git_diff"
    }

    fn description(&self) -> &'static str {
        "Show current unstaged (or staged) changes, optionally limited to a path."
    }

    fn parameters(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "path": { "type": "string", "description": "Optional repository-relative path" },
                "staged": { "type": "boolean", "description": "Show staged changes instead of unstaged", "default": false }
            }
        })
    }

    async fn execute(&self, ctx: &ToolContext, args: Value) -> ToolOutcome {
        let mut command = vec!["diff".to_string(), "--no-color".to_string()];
        if args.get("staged").and_then(Value::as_bool).unwrap_or(false) {
            command.push("--staged".to_string());
        }

        if let Some(raw_path) = args.get("path").and_then(Value::as_str) {
            match ctx.resolve(raw_path) {
                Ok(path) => {
                    command.push("--".to_string());
                    command.push(path.display().to_string());
                }
                Err(error) => return ToolOutcome::error(error),
            }
        }

        match run_process(
            &ctx.working_dir,
            "git",
            &command,
            ctx.timeout,
            ctx.max_output_bytes,
        )
        .await
        {
            Ok(result) if result.success => {
                if result.output.trim().is_empty() {
                    ToolOutcome::ok("No changes")
                } else {
                    ToolOutcome::ok(result.output)
                }
            }
            Ok(result) => ToolOutcome {
                content: result.output,
                is_error: true,
                ui_detail: None,
            },
            Err(error) => ToolOutcome::error(error),
        }
    }
}
