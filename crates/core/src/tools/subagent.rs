use std::sync::Arc;

use async_trait::async_trait;
use futures_util::future::join_all;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::tools::types::{Risk, SubagentRequest, Tool, ToolContext, ToolOutcome};

/// Delegate a focused subtask to an isolated child agent turn. Multiple tasks
/// supplied in one call run concurrently.
pub struct SubagentTool;

#[derive(Debug, Deserialize)]
struct SubagentTaskArgs {
    prompt: String,
    #[serde(default)]
    endpoint: Option<String>,
    #[serde(default)]
    model: Option<String>,
    #[serde(default = "default_read_only")]
    read_only: bool,
    #[serde(default = "default_max_iterations")]
    max_iterations: usize,
}

impl SubagentTaskArgs {
    fn into_request(self) -> Result<SubagentRequest, String> {
        let prompt = self.prompt.trim().to_string();
        if prompt.is_empty() {
            return Err("subagent prompt cannot be empty".to_string());
        }
        Ok(SubagentRequest {
            prompt,
            endpoint: clean(self.endpoint),
            model: clean(self.model),
            read_only: self.read_only,
            max_iterations: self.max_iterations.clamp(1, 24),
            progress: None,
        })
    }
}

#[derive(Debug, Deserialize)]
struct SubagentArgs {
    #[serde(default)]
    prompt: Option<String>,
    #[serde(default)]
    endpoint: Option<String>,
    #[serde(default)]
    model: Option<String>,
    #[serde(default = "default_read_only")]
    read_only: bool,
    #[serde(default = "default_max_iterations")]
    max_iterations: usize,
    #[serde(default)]
    tasks: Vec<SubagentTaskArgs>,
}

fn clean(value: Option<String>) -> Option<String> {
    value
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

fn default_read_only() -> bool {
    true
}

fn default_max_iterations() -> usize {
    8
}

#[async_trait]
impl Tool for SubagentTool {
    fn name(&self) -> &str {
        "subagent"
    }

    fn description(&self) -> &str {
        "Run one or more focused subtasks in isolated child agent sessions and return their final answers. Provide `prompt` for one task or `tasks` to run several concurrently. Optionally target a configured endpoint and model override (e.g. a remote Ollama server)."
    }

    fn parameters(&self) -> Value {
        let task_schema = json!({
            "type": "object",
            "properties": {
                "prompt": {
                    "type": "string",
                    "description": "Clear, self-contained instructions for the subagent."
                },
                "endpoint": {
                    "type": "string",
                    "description": "Optional configured endpoint name (defaults to the active endpoint)."
                },
                "model": {
                    "type": "string",
                    "description": "Optional model override on the selected endpoint."
                },
                "read_only": {
                    "type": "boolean",
                    "description": "Restrict this subagent to read-only tools (default: true)."
                },
                "max_iterations": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": 24,
                    "description": "Maximum tool-use iterations for this subagent (default: 8)."
                }
            },
            "required": ["prompt"],
            "additionalProperties": false
        });
        json!({
            "type": "object",
            "properties": {
                "prompt": {
                    "type": "string",
                    "description": "Clear, self-contained instructions for a single subagent."
                },
                "endpoint": {
                    "type": "string",
                    "description": "Optional configured endpoint name to run on (defaults to the active endpoint)."
                },
                "model": {
                    "type": "string",
                    "description": "Optional model override on the selected endpoint."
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
                },
                "tasks": {
                    "type": "array",
                    "description": "Multiple independent subtasks to run concurrently.",
                    "items": task_schema
                }
            },
            "additionalProperties": false
        })
    }

    fn risk(&self, args: &Value) -> Risk {
        let parses_tasks = args
            .get("tasks")
            .and_then(Value::as_array)
            .filter(|tasks| !tasks.is_empty());
        if let Some(tasks) = parses_tasks {
            if tasks.iter().any(|task| {
                !task
                    .get("read_only")
                    .and_then(Value::as_bool)
                    .unwrap_or(true)
            }) {
                Risk::Shell
            } else {
                Risk::ReadOnly
            }
        } else if args
            .get("read_only")
            .and_then(Value::as_bool)
            .unwrap_or(true)
        {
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
        let requests = if parsed.tasks.is_empty() {
            let Some(prompt) = parsed.prompt else {
                return ToolOutcome::error(
                    "subagent: provide `prompt` or a non-empty `tasks` array",
                );
            };
            let task = SubagentTaskArgs {
                prompt,
                endpoint: parsed.endpoint,
                model: parsed.model,
                read_only: parsed.read_only,
                max_iterations: parsed.max_iterations,
            };
            match task.into_request() {
                Ok(request) => vec![request],
                Err(error) => return ToolOutcome::error(error),
            }
        } else {
            let mut requests = Vec::with_capacity(parsed.tasks.len());
            for task in parsed.tasks {
                match task.into_request() {
                    Ok(request) => requests.push(request),
                    Err(error) => return ToolOutcome::error(error),
                }
            }
            requests
        };

        let Some(runner) = &ctx.subagent_runner else {
            return ToolOutcome::error("subagent runner is not available in this context");
        };

        if requests.len() == 1 {
            let request = requests.into_iter().next().expect("one request");
            return match runner.run(request).await {
                Ok(output) => ToolOutcome::ok(ctx.truncate(&output)),
                Err(error) => ToolOutcome::error(error),
            };
        }

        let results = join_all(requests.into_iter().map(|request| {
            let runner = Arc::clone(runner);
            let label = request
                .prompt
                .lines()
                .next()
                .unwrap_or("task")
                .trim()
                .to_string();
            async move { (label, runner.run(request).await) }
        }))
        .await;

        let mut output = String::new();
        let mut all_ok = true;
        for (index, (label, result)) in results.into_iter().enumerate() {
            if index > 0 {
                output.push_str("\n\n");
            }
            output.push_str(&format!("[task {}: {label}]\n", index + 1));
            match result {
                Ok(text) => output.push_str(&text),
                Err(error) => {
                    all_ok = false;
                    output.push_str(&format!("error: {error}"));
                }
            }
        }
        let output = ctx.truncate(&output);
        if all_ok {
            ToolOutcome::ok(output)
        } else {
            ToolOutcome::error(output)
        }
    }
}
