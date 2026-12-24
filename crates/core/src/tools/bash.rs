use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Value, json};

use super::{
    types::{Risk, Tool, ToolContext, ToolOutcome},
    util::run_process_with_sandbox,
};

const DANGEROUS: &[&str] = &[
    "rm -rf",
    "rm -fr",
    "sudo",
    "mkfs",
    "dd if=",
    "git reset --hard",
    "git clean -f",
    "git push --force",
    "git push -f",
    ":(){",
    "shutdown",
    "reboot",
    "chmod -r 777",
    "> /dev/sda",
];

/// Execute a shell command under the approval policy.
pub struct BashTool;

#[async_trait]
impl Tool for BashTool {
    fn name(&self) -> &str {
        "bash"
    }

    fn description(&self) -> &str {
        "Execute a shell command with `sh -c` in the repository root. Returns stdout and stderr combined, truncated to the configured output limit. Optionally provide a timeout in seconds."
    }

    fn parameters(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "command": { "type": "string", "description": "Shell command to run with `sh -c`" },
                "timeout_secs": { "type": "integer", "description": "Optional timeout in seconds (capped by the configured tool timeout)", "minimum": 1 }
            },
            "required": ["command"]
        })
    }

    fn risk(&self, args: &Value) -> Risk {
        let command = args
            .get("command")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_lowercase();
        if DANGEROUS.iter().any(|needle| command.contains(needle)) {
            Risk::Destructive
        } else {
            Risk::Shell
        }
    }

    async fn execute(&self, ctx: &ToolContext, args: Value) -> ToolOutcome {
        let Some(command) = args.get("command").and_then(Value::as_str) else {
            return ToolOutcome::error("bash: missing required 'command' argument");
        };
        if command.trim().is_empty() {
            return ToolOutcome::error("bash: 'command' must not be empty");
        }

        let requested = args
            .get("timeout_secs")
            .and_then(Value::as_u64)
            .map(Duration::from_secs)
            .unwrap_or(ctx.timeout);
        let timeout = requested.min(ctx.timeout);

        let plan = match crate::sandbox::prepare_shell(&ctx.working_dir, command, ctx.shell_sandbox)
        {
            Ok(plan) => plan,
            Err(error) => return ToolOutcome::error(error),
        };

        match run_process_with_sandbox(
            &ctx.working_dir,
            &plan.program,
            &plan.args,
            timeout,
            ctx.max_output_bytes,
            plan.sandbox,
        )
        .await
        {
            Ok(result) => {
                let mut output = format!("$ {command}\n");
                if ctx.shell_sandbox.is_repo() {
                    output.push_str("[sandbox: repo-only]\n");
                }
                match result.code {
                    Some(code) => output.push_str(&format!("[exit {code}]\n")),
                    None => output.push_str("[terminated by signal]\n"),
                }
                if result.output.is_empty() {
                    output.push_str("(no output)");
                } else {
                    output.push_str(&result.output);
                }
                if result.success {
                    ToolOutcome::ok(output)
                } else {
                    ToolOutcome {
                        content: output,
                        is_error: true,
                        ui_detail: None,
                    }
                }
            }
            Err(error) => ToolOutcome::error(error),
        }
    }
}
