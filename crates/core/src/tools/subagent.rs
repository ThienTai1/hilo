use async_trait::async_trait;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::tools::types::{Risk, SubagentRequest, Tool, ToolContext, ToolOutcome};

/// Delegate a focused subtask to an isolated child agent turn.
pub struct SubagentTool;

#[derive(Debug, Deserialize)]
struct SubagentArgs {
    prompt: String,
    #[serde(default)]
    endpoint: Option<String>,
    #[serde(default = "default_read_only")]
    read_only: bool,
    #[serde(default = "default_max_iterations")]
    max_iterations: usize,
}

fn default_read_only() -> bool {
    true
}

fn default_max_iterations() -> usize {
    8
}

#[async_trait]
impl Tool for SubagentTool {
    fn name(&self) -> &'static str {
        "subagent"
    }

    fn description(&self) -> &'static str {
        "Run a focused subtask in an isolated child agent session and return its final answer. Optionally target a specific configured endpoint (e.g. a remote Ollama server)."
    }

    fn parameters(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "prompt": {
                    "type": "string",
                    "description": "Clear, self-contained instructions for the subagent."
                },
                "endpoint": {
                    "type": "string",
                    "description": "Optional configured endpoint name to run on (defaults to the active endpoint)."
                },
                "read_only": {
                    "type": "boolean",
                    "description": "Restrict the subagent to read-only tools (default: true)."
                },
                "max_iterations": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": 24,
                    "description": "Maximum tool-use iterations for the subagent (default: 8)."
                }
            },
            "required": ["prompt"],
            "additionalProperties": false
        })
    }

    fn risk(&self, args: &Value) -> Risk {
        let read_only = args
            .get("read_only")
            .and_then(Value::as_bool)
            .unwrap_or(true);
        if read_only {
            Risk::ReadOnly
        } else {
            Risk::Shell
        }
    }

    async fn execute(&self, ctx: &ToolContext, args: Value) -> ToolOutcome {
        let parsed: SubagentArgs = match serde_json::from_value(args) {
            Ok(parsed) => parsed,
            Err(error) => {
                return ToolOutcome::error(format!("invalid subagent arguments: {error}"));
            }
        };
        let prompt = parsed.prompt.trim().to_string();
        if prompt.is_empty() {
            return ToolOutcome::error("subagent prompt cannot be empty");
        }
        let Some(runner) = &ctx.subagent_runner else {
            return ToolOutcome::error("subagent runner is not available in this context");
        };

        let request = SubagentRequest {
            prompt,
            endpoint: parsed
                .endpoint
                .map(|e| e.trim().to_string())
                .filter(|e| !e.is_empty()),
            read_only: parsed.read_only,
            max_iterations: parsed.max_iterations.clamp(1, 24),
        };

        match runner.run(request).await {
            Ok(output) => ToolOutcome::ok(ctx.truncate(&output)),
            Err(error) => ToolOutcome::error(error),
        }
    }
}
