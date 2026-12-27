use std::env;
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Value, json};

use crate::config::EndpointConfig;
use crate::error::{HiloError, Result};

use super::http;
use super::types::{
    ChatRequest, ChatResponse, Message, Provider, ProviderStream, Role, StreamEvent, TokenUsage,
    ToolCall, new_call_id,
};

/// Adapter for Ollama's `/api/chat` endpoint (local or remote).
///
/// Remote servers on other devices use the same `/api/*` protocol and are
/// reached through their configured `base_url`. When `api_key_env` is set, its
/// value is sent as a bearer token so a LAN server behind an authenticating
/// reverse proxy can also be used.
pub struct OllamaProvider {
    name: String,
    model: String,
    base_url: String,
    max_tokens: u32,
    timeout: Duration,
    thinking: bool,
    client: reqwest::Client,
    api_key: Option<String>,
}

impl OllamaProvider {
    pub async fn installed_models(endpoint: &EndpointConfig) -> Result<Vec<String>> {
        let timeout = endpoint.timeout();
        let client = http::client(timeout)?;
        let mut request = client
            .get(format!(
                "{}/api/tags",
                endpoint.base_url.trim_end_matches('/')
            ))
            .timeout(timeout);
        if let Some(key) = resolve_api_key(&endpoint.name, endpoint.api_key_env.as_deref())? {
            request = request.bearer_auth(key);
        }
        let response = request.send().await?;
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
        let timeout = endpoint.timeout();
        let client = http::client(timeout)?;
        Ok(Self {
            name: endpoint.name.clone(),
            model: endpoint.model.clone(),
            base_url: endpoint.base_url.trim_end_matches('/').to_string(),
            max_tokens: endpoint.max_tokens,
            timeout,
            thinking: endpoint.thinking,
            client,
            api_key: resolve_api_key(&endpoint.name, endpoint.api_key_env.as_deref())?,
        })
    }

    fn request(&self, method: reqwest::Method, url: String) -> reqwest::RequestBuilder {
        let builder = self.client.request(method, url);
        match &self.api_key {
            Some(key) => builder.bearer_auth(key),
            None => builder,
        }
    }

    fn body(&self, request: &ChatRequest, stream: bool) -> Value {
        let messages: Vec<Value> = request.messages.iter().map(message_to_ollama).collect();
        let mut body = json!({
            "model": self.model,
            "messages": messages,
            "stream": stream,
        });

        // Send the explicit flag in both directions: models like Gemma 4
        // default to thinking when `think` is omitted, even if the endpoint
        // has thinking disabled.
        body["think"] = json!(self.thinking);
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
        let mut builder = self
            .request(reqwest::Method::POST, url)
            .json(&self.body(request, stream));
        if !stream {
            builder = builder.timeout(self.timeout);
        }
        let response = if stream {
            http::send_stream_request(builder, self.timeout).await?
        } else {
            builder.send().await?
        };

        if !response.status().is_success() {
            let status = response.status().as_u16();
            let body = http::read_error_body(response, self.timeout).await;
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

    fn default_max_tokens(&self) -> Option<u32> {
        Some(self.max_tokens)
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
            .request(reqwest::Method::POST, format!("{}/api/show", self.base_url))
            .json(&json!({ "model": self.model }))
            .timeout(self.timeout)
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
            .request(reqwest::Method::GET, format!("{}/api/tags", self.base_url))
            .timeout(self.timeout)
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
        let timeout = self.timeout;

        let stream: ProviderStream = Box::pin(async_stream::try_stream! {
            let mut buffer = String::new();
            let mut finish_reason: Option<String> = None;

            loop {
                match http::next_chunk(&mut bytes, timeout).await? {
                    Some(chunk) => {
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
                                finish_reason = value
                                    .get("done_reason")
                                    .and_then(Value::as_str)
                                    .map(str::to_string);
                                yield StreamEvent::Usage(usage_from(&value));
                                yield StreamEvent::Done {
                                    finish_reason: finish_reason.clone(),
                                };
                                return;
                            }
                        }
                    }
                    None => {
                        yield StreamEvent::Done { finish_reason };
                        return;
                    }
                }
            }
        });

        Ok(stream)
    }
}

/// Resolve an optional bearer token from the endpoint's `api_key_env`.
/// Unauthenticated Ollama uses `None`; a configured but missing/empty
/// variable is reported before making a request.
fn resolve_api_key(endpoint: &str, api_key_env: Option<&str>) -> Result<Option<String>> {
    let Some(variable) = api_key_env.map(str::trim).filter(|name| !name.is_empty()) else {
        return Ok(None);
    };
    let value = env::var(variable).map_err(|_| {
        HiloError::Auth(format!(
            "ollama endpoint '{endpoint}' sets api_key_env = \"{variable}\", but that environment variable is not set"
        ))
    })?;
    let value = value.trim();
    if value.is_empty() {
        return Err(HiloError::Auth(format!(
            "ollama endpoint '{endpoint}' sets api_key_env = \"{variable}\", but that environment variable is empty"
        )));
    }
    Ok(Some(value.to_string()))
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
mod tests;
