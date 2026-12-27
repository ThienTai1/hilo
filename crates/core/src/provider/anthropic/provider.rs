//! Provider trait implementation for chat, streaming, and model listing.

use std::collections::HashMap;

use async_trait::async_trait;
use serde_json::{Value, json};

use crate::error::{HiloError, Result};

use super::super::http;
use super::super::openai::describe_error_body;
use super::super::types::{
    ChatRequest, ChatResponse, Provider, ProviderStream, StreamEvent, TokenUsage, ToolCall,
    new_call_id,
};
use super::protocol::AnthropicToolBuilder;
use super::{AnthropicProvider, protocol};

#[async_trait]
impl Provider for AnthropicProvider {
    fn name(&self) -> &str {
        &self.name
    }

    fn model(&self) -> &str {
        &self.model
    }

    fn kind(&self) -> &'static str {
        "anthropic"
    }

    fn default_max_tokens(&self) -> Option<u32> {
        Some(self.max_tokens)
    }

    async fn chat(&self, request: ChatRequest) -> Result<ChatResponse> {
        let (response, claude_oauth) = self.send(&request, false).await?;
        let tool_names: Vec<String> = request.tools.iter().map(|tool| tool.name.clone()).collect();
        let value: Value = response.json().await?;
        if value.get("type").and_then(Value::as_str) == Some("error") {
            return Err(HiloError::Provider(format!(
                "anthropic endpoint '{}' reported an error: {}",
                self.name,
                describe_error_body(&value.to_string())
            )));
        }
        let mut content = String::new();
        let mut reasoning = String::new();
        let mut tool_calls = Vec::new();
        if let Some(blocks) = value.get("content").and_then(Value::as_array) {
            for block in blocks {
                match block.get("type").and_then(Value::as_str) {
                    Some("text") => {
                        content.push_str(
                            block
                                .get("text")
                                .and_then(Value::as_str)
                                .unwrap_or_default(),
                        );
                    }
                    Some("thinking") => {
                        reasoning.push_str(
                            block
                                .get("thinking")
                                .and_then(Value::as_str)
                                .unwrap_or_default(),
                        );
                    }
                    Some("tool_use") => {
                        let id = block
                            .get("id")
                            .and_then(Value::as_str)
                            .map(str::to_string)
                            .unwrap_or_else(new_call_id);
                        let raw_name = block
                            .get("name")
                            .and_then(Value::as_str)
                            .unwrap_or_default();
                        let name = if claude_oauth {
                            protocol::from_claude_code_name(raw_name, &tool_names)
                        } else {
                            raw_name.to_string()
                        };
                        let arguments = block.get("input").cloned().unwrap_or_else(|| json!({}));
                        tool_calls.push(ToolCall {
                            id,
                            name,
                            arguments,
                        });
                    }
                    _ => {}
                }
            }
        }
        let usage = value
            .get("usage")
            .map(protocol::usage_from)
            .unwrap_or_default();
        Ok(ChatResponse {
            content,
            reasoning,
            tool_calls,
            usage,
            finish_reason: value
                .get("stop_reason")
                .and_then(Value::as_str)
                .map(str::to_string),
        })
    }

    async fn stream_chat(&self, request: ChatRequest) -> Result<ProviderStream> {
        let (response, claude_oauth) = self.send(&request, true).await?;
        let mut bytes = response.bytes_stream();
        let endpoint_name = self.name.clone();
        let timeout = self.timeout;
        let tool_names: Vec<String> = request.tools.iter().map(|tool| tool.name.clone()).collect();

        let stream: ProviderStream = Box::pin(async_stream::try_stream! {
            let mut buffer = String::new();
            let mut builders: HashMap<u64, AnthropicToolBuilder> = HashMap::new();
            let mut input_tokens: Option<u64> = None;
            let mut output_tokens: Option<u64> = None;
            let mut finish_reason: Option<String> = None;
            let mut finished = false;

            loop {
                let Some(chunk) = http::next_chunk(&mut bytes, timeout).await? else {
                    break;
                };
                buffer.push_str(&String::from_utf8_lossy(&chunk));

                while let Some(newline) = buffer.find('\n') {
                    let line = buffer[..newline].trim().to_string();
                    buffer.drain(..=newline);
                    let Some(data) = line.strip_prefix("data:") else {
                        continue;
                    };
                    let data = data.trim();
                    if data.is_empty() || data == "[DONE]" {
                        continue;
                    }
                    let value: Value = serde_json::from_str(data)?;
                    match value.get("type").and_then(Value::as_str).unwrap_or_default() {
                        "message_start" => {
                            if let Some(usage) = value.get("message").and_then(|m| m.get("usage")) {
                                input_tokens = usage.get("input_tokens").and_then(Value::as_u64);
                                output_tokens = usage.get("output_tokens").and_then(Value::as_u64);
                            }
                        }
                        "content_block_start" => {
                            let index = value.get("index").and_then(Value::as_u64).unwrap_or(0);
                            if let Some(block) = value.get("content_block")
                                && let Some("tool_use") =
                                    block.get("type").and_then(Value::as_str)
                            {
                                let builder = AnthropicToolBuilder {
                                    id: block
                                        .get("id")
                                        .and_then(Value::as_str)
                                        .map(str::to_string)
                                        .unwrap_or_else(new_call_id),
                                    name: block
                                        .get("name")
                                        .and_then(Value::as_str)
                                        .unwrap_or_default()
                                        .to_string(),
                                    initial_input: block.get("input").cloned(),
                                    arguments: String::new(),
                                };
                                builders.insert(index, builder);
                            }
                        }
                        "content_block_delta" => {
                            let index = value.get("index").and_then(Value::as_u64).unwrap_or(0);
                            if let Some(delta) = value.get("delta") {
                                match delta.get("type").and_then(Value::as_str) {
                                    Some("text_delta") => {
                                        if let Some(text) = delta.get("text").and_then(Value::as_str)
                                            && !text.is_empty()
                                        {
                                            yield StreamEvent::Text(text.to_string());
                                        }
                                    }
                                    Some("thinking_delta") => {
                                        if let Some(text) = delta.get("thinking").and_then(Value::as_str)
                                            && !text.is_empty()
                                        {
                                            yield StreamEvent::Reasoning(text.to_string());
                                        }
                                    }
                                    Some("input_json_delta") => {
                                        if let Some(partial) = delta.get("partial_json").and_then(Value::as_str)
                                            && let Some(builder) = builders.get_mut(&index)
                                        {
                                            builder.arguments.push_str(partial);
                                        }
                                    }
                                    _ => {}
                                }
                            }
                        }
                        "content_block_stop" => {
                            let index = value.get("index").and_then(Value::as_u64).unwrap_or(0);
                            if let Some(builder) = builders.remove(&index)
                                && !builder.name.is_empty()
                            {
                                let arguments = if !builder.arguments.trim().is_empty() {
                                    serde_json::from_str(&builder.arguments).unwrap_or_else(|_| json!({}))
                                } else {
                                    builder.initial_input.unwrap_or_else(|| json!({}))
                                };
                                let name = if claude_oauth {
                                    protocol::from_claude_code_name(&builder.name, &tool_names)
                                } else {
                                    builder.name
                                };
                                yield StreamEvent::ToolCall(ToolCall {
                                    id: builder.id,
                                    name,
                                    arguments,
                                });
                            }
                        }
                        "message_delta" => {
                            if let Some(delta) = value.get("delta")
                                && let Some(reason) =
                                    delta.get("stop_reason").and_then(Value::as_str)
                            {
                                finish_reason = Some(reason.to_string());
                            }
                            if let Some(usage) = value.get("usage") {
                                if let Some(output) = usage.get("output_tokens").and_then(Value::as_u64) {
                                    output_tokens = Some(output);
                                }
                                if let Some(input) = usage.get("input_tokens").and_then(Value::as_u64) {
                                    input_tokens = Some(input);
                                }
                            }
                        }
                        "message_stop" => {
                            yield StreamEvent::Usage(TokenUsage { input_tokens, output_tokens });
                            yield StreamEvent::Done {
                                finish_reason: finish_reason.clone(),
                            };
                            finished = true;
                            break;
                        }
                        "error" => {
                            let message = value
                                .get("error")
                                .map(protocol::describe_error_value)
                                .unwrap_or_else(|| value.to_string());
                            Err(HiloError::Provider(format!(
                                "anthropic endpoint '{endpoint_name}' reported an error: {message}"
                            )))?;
                        }
                        _ => {}
                    }
                }
                if finished {
                    break;
                }
            }
            if !finished {
                yield StreamEvent::Usage(TokenUsage { input_tokens, output_tokens });
                yield StreamEvent::Done { finish_reason };
            }
        });

        Ok(stream)
    }

    async fn list_models(&self) -> Result<Vec<String>> {
        let auth = self.resolve_auth().await?;
        let base_url = self.resolved_base_url(&auth);
        let builder = self
            .client
            .get(self.models_url(&base_url))
            .header("Accept", "application/json");
        let response = self
            .apply_auth(builder, &auth, false, &ChatRequest::default())
            .timeout(self.timeout)
            .send()
            .await?;
        if !response.status().is_success() {
            let status = response.status().as_u16();
            let body = http::read_error_body(response, self.timeout).await;
            return Err(HiloError::Provider(format!(
                "anthropic endpoint '{}' returned HTTP {status} while listing models: {}",
                self.name,
                describe_error_body(&body)
            )));
        }
        let value: Value = response.json().await?;
        Ok(value
            .get("data")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|model| model.get("id").and_then(Value::as_str))
            .map(str::to_string)
            .collect())
    }
}
