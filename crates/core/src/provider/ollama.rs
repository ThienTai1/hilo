use async_trait::async_trait;
use futures_util::StreamExt;
use serde_json::{Value, json};

use crate::config::EndpointConfig;
use crate::error::{HiloError, Result};

use super::types::{
    ChatRequest, ChatResponse, Message, Provider, ProviderStream, Role, StreamEvent, TokenUsage,
    ToolCall, new_call_id,
};

/// Adapter for Ollama's `/api/chat` endpoint (local or remote).
pub struct OllamaProvider {
    name: String,
    model: String,
    base_url: String,
    thinking: bool,
    client: reqwest::Client,
}

impl OllamaProvider {
    pub async fn installed_models(endpoint: &EndpointConfig) -> Result<Vec<String>> {
        let client = reqwest::Client::builder()
            .timeout(endpoint.timeout())
            .build()?;
        let response = client
            .get(format!(
                "{}/api/tags",
                endpoint.base_url.trim_end_matches('/')
            ))
            .send()
            .await?;
        if !response.status().is_success() {
            return Err(HiloError::Provider(format!(
                "ollama endpoint '{}' returned HTTP {} while listing models",
                endpoint.name,
                response.status().as_u16()
            )));
        }
        let value: Value = response.json().await?;
        Ok(value
            .get("models")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|model| model.get("name").and_then(Value::as_str))
            .map(str::to_owned)
            .collect())
    }

    pub fn new(endpoint: &EndpointConfig) -> Result<Self> {
        let client = reqwest::Client::builder()
            .timeout(endpoint.timeout())
            .build()?;
        Ok(Self {
            name: endpoint.name.clone(),
            model: endpoint.model.clone(),
            base_url: endpoint.base_url.trim_end_matches('/').to_string(),
            thinking: endpoint.thinking,
            client,
        })
    }

    fn body(&self, request: &ChatRequest, stream: bool) -> Value {
        let messages: Vec<Value> = request.messages.iter().map(message_to_ollama).collect();
        let mut body = json!({
            "model": self.model,
            "messages": messages,
            "stream": stream,
        });

        if self.thinking {
            body["think"] = json!(true);
        }
        if !request.tools.is_empty() {
            body["tools"] = Value::Array(request.tools.iter().map(tool_to_ollama).collect());
        }
        if let Some(temperature) = request.temperature {
            body["options"] = json!({ "temperature": temperature });
        }
        body
    }

    async fn send(&self, request: &ChatRequest, stream: bool) -> Result<reqwest::Response> {
        let url = format!("{}/api/chat", self.base_url);
        let response = self
            .client
            .post(&url)
            .json(&self.body(request, stream))
            .send()
            .await?;

        if !response.status().is_success() {
            let status = response.status().as_u16();
            let body = response.text().await.unwrap_or_default();
            return Err(HiloError::Provider(format!(
                "ollama endpoint '{}' returned HTTP {status}: {body}",
                self.name
            )));
        }
        Ok(response)
    }
}

#[async_trait]
impl Provider for OllamaProvider {
    fn name(&self) -> &str {
        &self.name
    }

    fn model(&self) -> &str {
        &self.model
    }

    fn kind(&self) -> &'static str {
        "ollama"
    }

    async fn chat(&self, request: ChatRequest) -> Result<ChatResponse> {
        let response = self.send(&request, false).await?;
        let value: Value = response.json().await?;

        let message = value.get("message").cloned().unwrap_or(Value::Null);
        let chunk = parse_message(&message);

        Ok(ChatResponse {
            content: chunk.content,
            reasoning: chunk.reasoning,
            tool_calls: chunk.tool_calls,
            usage: usage_from(&value),
            finish_reason: value
                .get("done_reason")
                .and_then(Value::as_str)
                .map(str::to_string),
        })
    }

    async fn context_window(&self) -> Result<Option<usize>> {
        let response = self
            .client
            .post(format!("{}/api/show", self.base_url))
            .json(&json!({ "model": self.model }))
            .send()
            .await?;
        if !response.status().is_success() {
            return Ok(None);
        }
        let value: Value = response.json().await?;
        Ok(parse_context_window(&value))
    }

    async fn list_models(&self) -> Result<Vec<String>> {
        let response = self
            .client
            .get(format!("{}/api/tags", self.base_url))
            .send()
            .await?;
        if !response.status().is_success() {
            return Err(HiloError::Provider(format!(
                "ollama endpoint '{}' returned HTTP {} while listing models",
                self.name,
                response.status().as_u16()
            )));
        }
        let value: Value = response.json().await?;
        Ok(value
            .get("models")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|model| model.get("name").and_then(Value::as_str))
            .map(str::to_owned)
            .collect())
    }

    async fn stream_chat(&self, request: ChatRequest) -> Result<ProviderStream> {
        let response = self.send(&request, true).await?;
        let mut bytes = response.bytes_stream();

        let stream: ProviderStream = Box::pin(async_stream::try_stream! {
            let mut buffer = String::new();

            loop {
                match bytes.next().await {
                    Some(chunk) => {
                        let chunk = chunk?;
                        buffer.push_str(&String::from_utf8_lossy(&chunk));

                        while let Some(newline) = buffer.find('\n') {
                            let line = buffer[..newline].trim().to_string();
                            buffer.drain(..=newline);
                            if line.is_empty() {
                                continue;
                            }

                            let value: Value = serde_json::from_str(&line)?;
                            if let Some(message) = value.get("message") {
                                let chunk = parse_message(message);
                                if !chunk.reasoning.is_empty() {
                                    yield StreamEvent::Reasoning(chunk.reasoning);
                                }
                                if !chunk.content.is_empty() {
                                    yield StreamEvent::Text(chunk.content);
                                }
                                for call in chunk.tool_calls {
                                    yield StreamEvent::ToolCall(call);
                                }
                            }

                            if value.get("done").and_then(Value::as_bool).unwrap_or(false) {
                                yield StreamEvent::Usage(usage_from(&value));
                                yield StreamEvent::Done;
                                return;
                            }
                        }
                    }
                    None => {
                        yield StreamEvent::Done;
                        return;
                    }
                }
            }
        });

        Ok(stream)
    }
}

struct MessageChunk {
    reasoning: String,
    content: String,
    tool_calls: Vec<ToolCall>,
}

fn parse_message(message: &Value) -> MessageChunk {
    MessageChunk {
        reasoning: reasoning_from(message),
        content: message
            .get("content")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
        tool_calls: parse_tool_calls(message.get("tool_calls")),
    }
}

/// Ollama uses `thinking`; some compatible servers reuse the OpenAI-style
/// `reasoning_content`/`reasoning` keys.
fn reasoning_from(message: &Value) -> String {
    ["thinking", "reasoning_content", "reasoning"]
        .iter()
        .find_map(|key| message.get(*key).and_then(Value::as_str))
        .unwrap_or_default()
        .to_string()
}

/// Extract the model's maximum context length from Ollama's `/api/show`
/// `model_info`, for example `gemma4.context_length`.
fn parse_context_window(value: &Value) -> Option<usize> {
    let info = value.get("model_info")?.as_object()?;
    let architecture = info
        .get("general.architecture")
        .and_then(Value::as_str)
        .map(|arch| format!("{arch}.context_length"));
    let length = architecture
        .as_deref()
        .and_then(|key| info.get(key))
        .or_else(|| {
            info.iter()
                .find(|(key, _)| key.ends_with(".context_length"))
                .map(|(_, value)| value)
        })
        .or_else(|| value.get("context_length"))?;
    length
        .as_u64()
        .and_then(|length| usize::try_from(length).ok())
        .filter(|length| *length > 0)
}

fn usage_from(value: &Value) -> TokenUsage {
    TokenUsage {
        input_tokens: value.get("prompt_eval_count").and_then(Value::as_u64),
        output_tokens: value.get("eval_count").and_then(Value::as_u64),
    }
}

fn message_to_ollama(message: &Message) -> Value {
    match message.role {
        Role::Tool => json!({
            "role": "tool",
            "content": message.content,
            "tool_name": message.tool_name,
        }),
        Role::Assistant if !message.tool_calls.is_empty() => json!({
            "role": "assistant",
            "content": message.content,
            "tool_calls": message.tool_calls.iter().map(|call| json!({
                "function": { "name": call.name, "arguments": call.arguments }
            })).collect::<Vec<_>>(),
        }),
        role => json!({ "role": role.as_str(), "content": message.content }),
    }
}

fn tool_to_ollama(definition: &super::types::ToolDefinition) -> Value {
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
    fn parses_tool_call_arguments_object() {
        let value =
            json!([{ "function": { "name": "read", "arguments": { "path": "Cargo.toml" } } }]);
        let calls = parse_tool_calls(Some(&value));
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].name, "read");
        assert_eq!(calls[0].arguments["path"], "Cargo.toml");
    }

    #[test]
    fn parses_stringified_tool_arguments() {
        let value = json!([{ "function": { "name": "read", "arguments": "{\"path\":\"src\"}" } }]);
        let calls = parse_tool_calls(Some(&value));
        assert_eq!(calls[0].arguments["path"], "src");
    }

    #[test]
    fn separates_thinking_from_content() {
        let message = json!({
            "content": "the answer",
            "thinking": "let me reason",
        });
        let chunk = parse_message(&message);
        assert_eq!(chunk.reasoning, "let me reason");
        assert_eq!(chunk.content, "the answer");
    }

    #[test]
    fn parses_context_window_from_model_info() {
        let value = json!({
            "model_info": {
                "general.architecture": "gemma4",
                "gemma4.context_length": 131072,
                "gemma4.embedding_length": 2048,
            }
        });
        assert_eq!(parse_context_window(&value), Some(131_072));

        let fallback = json!({
            "model_info": {
                "general.architecture": "llama",
                "llama.context_length": 8192,
            }
        });
        assert_eq!(parse_context_window(&fallback), Some(8_192));
        assert_eq!(parse_context_window(&json!({})), None);
    }

    #[test]
    fn accepts_openai_style_reasoning_keys() {
        let message = json!({ "content": "", "reasoning_content": "step one" });
        assert_eq!(reasoning_from(&message), "step one");
    }
}
