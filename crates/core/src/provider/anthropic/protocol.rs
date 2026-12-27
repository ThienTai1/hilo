//! Message, tool, and usage conversion for the Anthropic wire format.

use serde_json::{Value, json};

use super::super::types::{Message, Role, TokenUsage, ToolDefinition};
use super::CLAUDE_CODE_TOOLS;

pub(super) struct AnthropicToolBuilder {
    pub(super) id: String,
    pub(super) name: String,
    pub(super) initial_input: Option<Value>,
    pub(super) arguments: String,
}

pub(super) fn describe_error_value(error: &Value) -> String {
    error
        .get("message")
        .and_then(Value::as_str)
        .map(str::to_string)
        .unwrap_or_else(|| error.to_string())
}

pub(super) fn usage_from(value: &Value) -> TokenUsage {
    TokenUsage {
        input_tokens: value.get("input_tokens").and_then(Value::as_u64),
        output_tokens: value.get("output_tokens").and_then(Value::as_u64),
    }
}

fn to_claude_code_name(name: &str) -> String {
    CLAUDE_CODE_TOOLS
        .iter()
        .find(|tool| tool.eq_ignore_ascii_case(name))
        .map(|tool| (*tool).to_string())
        .unwrap_or_else(|| name.to_string())
}

pub(super) fn from_claude_code_name(name: &str, tool_names: &[String]) -> String {
    tool_names
        .iter()
        .find(|tool| tool.eq_ignore_ascii_case(name))
        .cloned()
        .unwrap_or_else(|| name.to_string())
}

pub(super) fn tool_to_anthropic(definition: &ToolDefinition, claude_oauth: bool) -> Value {
    let name = if claude_oauth {
        to_claude_code_name(&definition.name)
    } else {
        definition.name.clone()
    };
    json!({
        "name": name,
        "description": definition.description,
        "input_schema": definition.parameters,
    })
}

struct Entry {
    role: &'static str,
    blocks: Vec<Value>,
}

pub(super) fn convert_messages(
    messages: &[Message],
    claude_oauth: bool,
) -> (Option<String>, Vec<Value>) {
    let mut system_parts = Vec::new();
    let mut entries: Vec<Entry> = Vec::new();
    let push_block = |entries: &mut Vec<Entry>, role: &'static str, block: Value| {
        if let Some(last) = entries.last_mut()
            && last.role == role
        {
            last.blocks.push(block);
            return;
        }
        entries.push(Entry {
            role,
            blocks: vec![block],
        });
    };

    for message in messages {
        match message.role {
            Role::System => {
                if !message.content.trim().is_empty() {
                    system_parts.push(message.content.clone());
                }
            }
            Role::User => {
                push_block(
                    &mut entries,
                    "user",
                    json!({ "type": "text", "text": message.content }),
                );
            }
            Role::Assistant => {
                if !message.content.is_empty() || message.tool_calls.is_empty() {
                    push_block(
                        &mut entries,
                        "assistant",
                        json!({ "type": "text", "text": message.content }),
                    );
                }
                for call in &message.tool_calls {
                    let name = if claude_oauth {
                        to_claude_code_name(&call.name)
                    } else {
                        call.name.clone()
                    };
                    push_block(
                        &mut entries,
                        "assistant",
                        json!({
                            "type": "tool_use",
                            "id": call.id,
                            "name": name,
                            "input": call.arguments,
                        }),
                    );
                }
            }
            Role::Tool => {
                push_block(
                    &mut entries,
                    "user",
                    json!({
                        "type": "tool_result",
                        "tool_use_id": message.tool_call_id.clone().unwrap_or_default(),
                        "content": message.content,
                    }),
                );
            }
        }
    }

    let system = if system_parts.is_empty() {
        None
    } else {
        Some(system_parts.join("\n\n"))
    };
    let messages = entries
        .into_iter()
        .map(|entry| json!({ "role": entry.role, "content": entry.blocks }))
        .collect();
    (system, messages)
}
