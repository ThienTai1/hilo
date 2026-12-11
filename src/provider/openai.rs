use async_trait::async_trait;
use futures_util::StreamExt;
use serde_json::{Value, json};

use crate::config::EndpointConfig;
use crate::error::{HiloError, Result};

use super::types::{
    ChatRequest, ChatResponse, Message, Provider, ProviderStream, Role, StreamEvent, TokenUsage,
    ToolCall, new_call_id,
};

/// Adapter for OpenAI-compatible `/chat/completions` endpoints.
pub struct OpenAiProvider {
    name: String,
    model: String,
    base_url: String,
    api_key: Option<String>,
    max_tokens: u32,
    client: reqwest::Client,
}

impl OpenAiProvider {
    pub fn new(endpoint: &EndpointConfig) -> Result<Self> {
        let client = reqwest::Client::builder()
            .timeout(endpoint.timeout())
            .build()?;
        Ok(Self {
            name: endpoint.name.clone(),
            model: endpoint.model.clone(),
            base_url: endpoint.base_url.trim_end_matches('/').to_string(),
            api_key: endpoint.api_key(),
            max_tokens: endpoint.max_tokens,
            client,
        })
    }

    fn body(&self, request: &ChatRequest, stream: bool) -> Value {
        let messages: Vec<Value> = request.messages.iter().map(message_to_openai).collect();
        let mut body = json!({
            "model": self.model,
            "messages": messages,
            "stream": stream,
            "max_tokens": self.max_tokens,
        });

        if !request.tools.is_empty() {
            body["tools"] = Value::Array(request.tools.iter().map(tool_to_openai).collect());
        }
        if let Some(temperature) = request.temperature {
            body["temperature"] = json!(temperature);
        }
        // Note: optional fields such as `stream_options` are intentionally not
        // sent, because some OpenAI-compatible servers reject unknown fields.
        body
    }

    async fn send(&self, request: &ChatRequest, stream: bool) -> Result<reqwest::Response> {
        let url = format!("{}/chat/completions", self.base_url);
        let mut builder = self.client.post(&url).json(&self.body(request, stream));
        if let Some(key) = &self.api_key {
            builder = builder.bearer_auth(key);
        }

        let response = builder.send().await?;
        if !response.status().is_success() {
            let status = response.status().as_u16();
            let body = response.text().await.unwrap_or_default();
            return Err(HiloError::Provider(format!(
                "openai-compatible endpoint '{}' returned HTTP {status}: {body}",
                self.name
            )));
        }
        Ok(response)
    }
}

#[async_trait]
impl Provider for OpenAiProvider {
    fn name(&self) -> &str {
        &self.name
    }

    fn model(&self) -> &str {
        &self.model
    }

    fn kind(&self) -> &'static str {
        "openai"
    }

    async fn chat(&self, request: ChatRequest) -> Result<ChatResponse> {
        let response = self.send(&request, false).await?;
        let value: Value = response.json().await?;

        let choice = value
            .get("choices")
            .and_then(|choices| choices.get(0))
            .ok_or_else(|| HiloError::Provider("response contained no choices".to_string()))?;

        let message = choice.get("message").cloned().unwrap_or(Value::Null);
        let content = message
            .get("content")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let reasoning = reasoning_from(&message);
        let tool_calls = parse_tool_calls(message.get("tool_calls"));
        let usage = value.get("usage").map(usage_from).unwrap_or_default();

        Ok(ChatResponse {
            content,
            reasoning,
            tool_calls,
            usage,
            finish_reason: choice
                .get("finish_reason")
                .and_then(Value::as_str)
                .map(str::to_string),
        })
    }

    async fn stream_chat(&self, request: ChatRequest) -> Result<ProviderStream> {
        let response = self.send(&request, true).await?;
        let mut bytes = response.bytes_stream();

        let stream: ProviderStream = Box::pin(async_stream::try_stream! {
            let mut buffer = String::new();
            let mut builders: Vec<ToolCallBuilder> = Vec::new();
            let mut finished = false;

            loop {
                let chunk = match bytes.next().await {
                    Some(chunk) => chunk?,
                    None => break,
                };
                buffer.push_str(&String::from_utf8_lossy(&chunk));

                while let Some(newline) = buffer.find('\n') {
                    let line = buffer[..newline].trim().to_string();
                    buffer.drain(..=newline);

                    let Some(data) = line.strip_prefix("data:") else {
                        continue;
                    };
                    let data = data.trim();
                    if data.is_empty() {
                        continue;
                    }
                    if data == "[DONE]" {
                        finished = true;
                        break;
                    }

                    let value: Value = serde_json::from_str(data)?;
                    if let Some(usage) = value.get("usage").filter(|value| !value.is_null()) {
                        yield StreamEvent::Usage(usage_from(usage));
                    }

                    let Some(choice) = value.get("choices").and_then(|c| c.get(0)) else {
                        continue;
                    };
                    if let Some(delta) = choice.get("delta") {
                        let reasoning = reasoning_from(delta);
                        if !reasoning.is_empty() {
                            yield StreamEvent::Reasoning(reasoning);
                        }
                        if let Some(content) = delta.get("content").and_then(Value::as_str)
                            && !content.is_empty()
                        {
                            yield StreamEvent::Text(content.to_string());
                        }
                        if let Some(calls) = delta.get("tool_calls").and_then(Value::as_array) {
                            for call in calls {
                                let index = call.get("index").and_then(Value::as_u64).unwrap_or(0) as usize;
                                while builders.len() <= index {
                                    builders.push(ToolCallBuilder::default());
                                }
                                let builder = &mut builders[index];
                                if let Some(id) = call.get("id").and_then(Value::as_str) {
                                    builder.id = id.to_string();
                                }
                                if let Some(function) = call.get("function") {
                                    if let Some(name) = function.get("name").and_then(Value::as_str) {
                                        builder.name.push_str(name);
                                    }
                                    if let Some(args) = function.get("arguments").and_then(Value::as_str) {
                                        builder.arguments.push_str(args);
                                    }
                                }
                            }
                        }
                    }
                }

                if finished {
                    break;
                }
            }

            for call in build_tool_calls(builders) {
                yield StreamEvent::ToolCall(call);
            }
            yield StreamEvent::Done;
        });

        Ok(stream)
    }
}

#[derive(Default)]
struct ToolCallBuilder {
    id: String,
    name: String,
    arguments: String,
}

fn build_tool_calls(builders: Vec<ToolCallBuilder>) -> Vec<ToolCall> {
    builders
        .into_iter()
        .filter(|builder| !builder.name.is_empty())
        .map(|builder| {
            let arguments = serde_json::from_str(&builder.arguments).unwrap_or_else(|_| json!({}));
            ToolCall {
                id: if builder.id.is_empty() {
                    new_call_id()
                } else {
                    builder.id
                },
                name: builder.name,
                arguments,
            }
        })
        .collect()
}

/// DeepSeek-style servers stream reasoning in `reasoning_content`; some emit
/// `reasoning` or `thinking` instead.
fn reasoning_from(value: &Value) -> String {
    ["reasoning_content", "reasoning", "thinking"]
        .iter()
        .find_map(|key| value.get(*key).and_then(Value::as_str))
        .filter(|reasoning| !reasoning.is_empty())
        .unwrap_or_default()
        .to_string()
}

fn usage_from(value: &Value) -> TokenUsage {
    TokenUsage {
        input_tokens: value.get("prompt_tokens").and_then(Value::as_u64),
        output_tokens: value.get("completion_tokens").and_then(Value::as_u64),
    }
}

fn message_to_openai(message: &Message) -> Value {
    match message.role {
        Role::Tool => json!({
            "role": "tool",
            "tool_call_id": message.tool_call_id,
            "content": message.content,
        }),
        Role::Assistant if !message.tool_calls.is_empty() => json!({
            "role": "assistant",
            "content": message.content,
            "tool_calls": message.tool_calls.iter().map(|call| json!({
                "id": call.id,
                "type": "function",
                "function": {
                    "name": call.name,
                    "arguments": call.arguments.to_string(),
                }
            })).collect::<Vec<_>>(),
        }),
        role => json!({ "role": role.as_str(), "content": message.content }),
    }
}

fn tool_to_openai(definition: &super::types::ToolDefinition) -> Value {
    json!({
        "type": "function",
        "function": {
            "name": definition.name,
            "description": definition.description,
            "parameters": definition.parameters,
        }
    })
}

fn parse_tool_calls(value: Option<&Value>) -> Vec<ToolCall> {
    let Some(Value::Array(items)) = value else {
        return Vec::new();
    };

    items
        .iter()
        .filter_map(|item| {
            let function = item.get("function")?;
            let name = function.get("name")?.as_str()?.to_string();
            let arguments = function
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            let arguments = if let Some(raw) = arguments.as_str() {
                serde_json::from_str(raw).unwrap_or_else(|_| json!({}))
            } else {
                arguments
            };
            let id = item
                .get("id")
                .and_then(Value::as_str)
                .map(str::to_string)
                .unwrap_or_else(new_call_id);
            Some(ToolCall {
                id,
                name,
                arguments,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn assembles_streamed_tool_call_fragments() {
        let builders = vec![ToolCallBuilder {
            id: "call_1".to_string(),
            name: "read".to_string(),
            arguments: "{\"path\":\"Cargo.toml\"}".to_string(),
        }];
        let calls = build_tool_calls(builders);
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].id, "call_1");
        assert_eq!(calls[0].arguments["path"], "Cargo.toml");
    }

    #[test]
    fn reads_reasoning_content() {
        let delta = json!({ "reasoning_content": "step one", "content": "" });
        assert_eq!(reasoning_from(&delta), "step one");
        let response = json!({ "message": { "content": "ok", "reasoning_content": "why" } });
        assert_eq!(
            reasoning_from(&response["message"]),
            "why",
            "non-streamed responses use the same key"
        );
    }

    #[test]
    fn maps_assistant_tool_call_to_openai_shape() {
        let message = Message::assistant_with_tools(
            "",
            vec![ToolCall {
                id: "call_1".to_string(),
                name: "ls".to_string(),
                arguments: json!({ "path": "." }),
            }],
        );
        let value = message_to_openai(&message);
        assert_eq!(value["tool_calls"][0]["type"], "function");
        assert_eq!(
            value["tool_calls"][0]["function"]["arguments"],
            "{\"path\":\".\"}"
        );
    }
}
