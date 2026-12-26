//! Adapter for Anthropic's Messages API (`/v1/messages`).
//!
//! Supports both API-key auth (`x-api-key`) and Claude Pro/Max OAuth
//! (Bearer token with the Claude Code beta header and leading identity system
//! prompt that Anthropic requires for OAuth tokens).

use std::collections::HashMap;
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Value, json};

use crate::auth::{AuthManager, ResolvedAuth};
use crate::config::EndpointConfig;
use crate::error::{HiloError, Result};

use super::http;
use super::openai::describe_error_body;
use super::types::{
    ChatRequest, ChatResponse, Message, Provider, ProviderStream, Role, StreamEvent, TokenUsage,
    ToolCall, ToolDefinition, new_call_id,
};

const ANTHROPIC_VERSION: &str = "2023-06-01";
const CLAUDE_CODE_SYSTEM: &str = "You are Claude Code, Anthropic's official CLI for Claude.";
const CLAUDE_CODE_VERSION: &str = "2.1.322";
const CLAUDE_CODE_TOOLS: &[&str] = &[
    "Read",
    "Write",
    "Edit",
    "Bash",
    "Grep",
    "Glob",
    "AskUserQuestion",
    "EnterPlanMode",
    "ExitPlanMode",
    "KillShell",
    "NotebookEdit",
    "Skill",
    "Task",
    "TaskOutput",
    "TodoWrite",
    "WebFetch",
    "WebSearch",
];

pub struct AnthropicProvider {
    name: String,
    model: String,
    base_url: String,
    max_tokens: u32,
    timeout: Duration,
    thinking: bool,
    client: reqwest::Client,
    auth: AuthManager,
    api_key_env: Option<String>,
    /// GitHub Copilot fronts Anthropic models on its own base URL, with
    /// Bearer auth and Copilot editor headers instead of Claude Code OAuth.
    copilot: bool,
    extra_headers: Vec<(&'static str, String)>,
    default_base_url: Option<&'static str>,
}

impl AnthropicProvider {
    pub fn new(endpoint: &EndpointConfig) -> Result<Self> {
        Self::with_auth(endpoint, AuthManager::from_env())
    }

    pub(crate) fn with_auth(endpoint: &EndpointConfig, auth: AuthManager) -> Result<Self> {
        Self::build(endpoint, auth, false, Vec::new(), None)
    }

    pub(crate) fn with_copilot_auth(endpoint: &EndpointConfig, auth: AuthManager) -> Result<Self> {
        Self::build(
            endpoint,
            auth,
            true,
            super::github_copilot::copilot_headers(),
            Some(super::github_copilot::DEFAULT_BASE_URL),
        )
    }

    fn build(
        endpoint: &EndpointConfig,
        auth: AuthManager,
        copilot: bool,
        extra_headers: Vec<(&'static str, String)>,
        default_base_url: Option<&'static str>,
    ) -> Result<Self> {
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
            auth,
            api_key_env: endpoint.api_key_env.clone(),
            copilot,
            extra_headers,
            default_base_url,
        })
    }

    fn messages_url(&self, base_url: &str) -> String {
        if base_url.ends_with("/v1") {
            format!("{base_url}/messages")
        } else {
            format!("{base_url}/v1/messages")
        }
    }

    fn models_url(&self, base_url: &str) -> String {
        if base_url.ends_with("/v1") {
            format!("{base_url}/models")
        } else {
            format!("{base_url}/v1/models")
        }
    }

    fn resolved_base_url(&self, auth: &ResolvedAuth) -> String {
        let endpoint_is_default = self.base_url.is_empty()
            || self
                .default_base_url
                .is_some_and(|default| self.base_url == default);
        let base = if endpoint_is_default {
            auth.base_url
                .as_deref()
                .or(self.default_base_url)
                .unwrap_or(&self.base_url)
        } else {
            &self.base_url
        };
        base.trim_end_matches('/').to_string()
    }

    async fn resolve_auth(&self) -> Result<ResolvedAuth> {
        let provider = if self.copilot {
            "github-copilot"
        } else {
            "anthropic"
        };
        self.auth
            .resolve(provider, self.api_key_env.as_deref())
            .await?
            .ok_or_else(|| {
                if self.copilot {
                    HiloError::Provider(format!(
                        "github-copilot endpoint '{}' has no credentials; run `hilo auth login github-copilot` or set COPILOT_GITHUB_TOKEN",
                        self.name
                    ))
                } else {
                    HiloError::Provider(format!(
                        "anthropic endpoint '{}' has no credentials; run `hilo auth login anthropic` or set ANTHROPIC_API_KEY",
                        self.name
                    ))
                }
            })
    }

    fn apply_auth(
        &self,
        mut builder: reqwest::RequestBuilder,
        auth: &ResolvedAuth,
        has_tools: bool,
        request: &ChatRequest,
    ) -> reqwest::RequestBuilder {
        builder = builder
            .header("anthropic-version", ANTHROPIC_VERSION)
            .header("accept", "application/json");
        if self.copilot {
            builder = builder
                .bearer_auth(&auth.token)
                .header("anthropic-dangerous-direct-browser-access", "true");
            for (name, value) in &self.extra_headers {
                builder = builder.header(*name, value);
            }
            let initiator = super::openai::copilot_initiator(&request.messages);
            return builder
                .header("X-Initiator", initiator)
                .header("Openai-Intent", "conversation-edits")
                .header("X-GitHub-Api-Version", "2026-06-01");
        }

        let mut betas: Vec<&str> = Vec::new();
        if auth.is_oauth() {
            builder = builder
                .bearer_auth(&auth.token)
                .header("anthropic-dangerous-direct-browser-access", "true")
                .header("user-agent", format!("claude-cli/{CLAUDE_CODE_VERSION}"))
                .header("x-app", "cli");
            betas.push("claude-code-20250219");
            betas.push("oauth-2025-04-20");
        } else {
            builder = builder.header("x-api-key", &auth.token);
        }
        if has_tools {
            betas.push("fine-grained-tool-streaming-2025-05-14");
        }
        if self.thinking {
            betas.push("interleaved-thinking-2025-05-14");
        }
        if !betas.is_empty() {
            builder = builder.header("anthropic-beta", betas.join(","));
        }
        builder
    }

    fn body(&self, request: &ChatRequest, stream: bool, claude_oauth: bool) -> Value {
        let (system, messages) = convert_messages(&request.messages, claude_oauth);
        let max_tokens = request.max_tokens.unwrap_or(self.max_tokens);
        let mut body = json!({
            "model": self.model,
            "max_tokens": max_tokens,
            "messages": messages,
            "stream": stream,
        });

        let mut system_blocks = Vec::new();
        if claude_oauth {
            system_blocks.push(json!({ "type": "text", "text": CLAUDE_CODE_SYSTEM }));
        }
        if let Some(system) = system.filter(|system| !system.trim().is_empty()) {
            system_blocks.push(json!({ "type": "text", "text": system }));
        }
        if !system_blocks.is_empty() {
            body["system"] = Value::Array(system_blocks);
        }
        if !request.tools.is_empty() {
            body["tools"] = Value::Array(
                request
                    .tools
                    .iter()
                    .map(|tool| tool_to_anthropic(tool, claude_oauth))
                    .collect(),
            );
        }
        if let Some(temperature) = request.temperature
            && !self.thinking
        {
            body["temperature"] = json!(temperature);
        }
        if self.thinking && max_tokens > 1024 {
            body["thinking"] = json!({ "type": "enabled", "budget_tokens": 1024 });
        }
        body
    }

    async fn send(&self, request: &ChatRequest, stream: bool) -> Result<(reqwest::Response, bool)> {
        let auth = self.resolve_auth().await?;
        let base_url = self.resolved_base_url(&auth);
        let claude_oauth = !self.copilot && auth.is_oauth();
        let body = self.body(request, stream, claude_oauth);
        let builder = self
            .client
            .post(self.messages_url(&base_url))
            .header("content-type", "application/json")
            .json(&body);
        let mut builder = self.apply_auth(builder, &auth, !request.tools.is_empty(), request);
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
                "anthropic endpoint '{}' returned HTTP {status}: {}",
                self.name,
                describe_error_body(&body)
            )));
        }
        Ok((response, claude_oauth))
    }
}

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
                            from_claude_code_name(raw_name, &tool_names)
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
        let usage = value.get("usage").map(usage_from).unwrap_or_default();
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
                                    from_claude_code_name(&builder.name, &tool_names)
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
                                .map(describe_error_value)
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

struct AnthropicToolBuilder {
    id: String,
    name: String,
    initial_input: Option<Value>,
    arguments: String,
}

fn describe_error_value(error: &Value) -> String {
    error
        .get("message")
        .and_then(Value::as_str)
        .map(str::to_string)
        .unwrap_or_else(|| error.to_string())
}

fn usage_from(value: &Value) -> TokenUsage {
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

fn from_claude_code_name(name: &str, tool_names: &[String]) -> String {
    tool_names
        .iter()
        .find(|tool| tool.eq_ignore_ascii_case(name))
        .cloned()
        .unwrap_or_else(|| name.to_string())
}

fn tool_to_anthropic(definition: &ToolDefinition, claude_oauth: bool) -> Value {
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

fn convert_messages(messages: &[Message], claude_oauth: bool) -> (Option<String>, Vec<Value>) {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::AuthStore;
    use futures_util::StreamExt;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    fn endpoint(base_url: String, api_key_env: Option<&str>) -> EndpointConfig {
        EndpointConfig {
            name: "claude".to_string(),
            provider: crate::config::ProviderKind::Anthropic,
            base_url,
            model: "claude-sonnet-4-5".to_string(),
            api_key_env: api_key_env.map(str::to_string),
            timeout_secs: 5,
            max_tokens: 256,
            thinking: false,
            context_window: None,
            input_cost_per_million: None,
            output_cost_per_million: None,
        }
    }

    fn http_response(content_type: &str, body: &str) -> String {
        format!(
            "HTTP/1.1 200 OK\r\ncontent-type: {content_type}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        )
    }

    async fn serve_once(response: String) -> (String, tokio::task::JoinHandle<String>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut buf = Vec::new();
            let mut chunk = [0u8; 2048];
            loop {
                let read = socket.read(&mut chunk).await.unwrap();
                if read == 0 {
                    break;
                }
                buf.extend_from_slice(&chunk[..read]);
                let Some(head) = buf
                    .windows(4)
                    .position(|window| window == b"\r\n\r\n")
                    .map(|pos| pos + 4)
                else {
                    continue;
                };
                let headers = String::from_utf8_lossy(&buf[..head]).to_ascii_lowercase();
                let length = headers
                    .lines()
                    .find_map(|line| line.strip_prefix("content-length:"))
                    .and_then(|value| value.trim().parse::<usize>().ok())
                    .unwrap_or(0);
                if buf.len() >= head + length {
                    break;
                }
            }
            let _ = socket.write_all(response.as_bytes()).await;
            let _ = socket.shutdown().await;
            String::from_utf8_lossy(&buf).to_string()
        });
        (format!("http://{addr}"), handle)
    }

    #[tokio::test]
    async fn sends_api_key_and_parses_messages_response() {
        let body = json!({
            "content": [
                { "type": "text", "text": "done" },
                { "type": "thinking", "thinking": "reasoned" },
                { "type": "tool_use", "id": "call_1", "name": "read", "input": { "path": "a.txt" } }
            ],
            "stop_reason": "tool_use",
            "usage": { "input_tokens": 12, "output_tokens": 4 }
        })
        .to_string();
        let (base_url, server) = serve_once(http_response("application/json", &body)).await;
        let dir = tempfile::tempdir().unwrap();
        let store = AuthStore::new(dir.path().join("auth.json"));
        store
            .set("anthropic", crate::auth::Credential::api_key("sk-ant-test"))
            .unwrap();
        let manager = AuthManager::new(store);
        let provider = AnthropicProvider::with_auth(&endpoint(base_url, None), manager).unwrap();
        let response = provider
            .chat(ChatRequest {
                messages: vec![Message::system("be brief"), Message::user("hi")],
                ..ChatRequest::default()
            })
            .await
            .unwrap();
        assert_eq!(response.content, "done");
        assert_eq!(response.reasoning, "reasoned");
        assert_eq!(response.tool_calls[0].name, "read");
        assert_eq!(response.usage.input_tokens, Some(12));

        let request = server.await.unwrap();
        let lower = request.to_ascii_lowercase();
        assert!(lower.contains("x-api-key: sk-ant-test"));
        assert!(lower.contains("anthropic-version: 2023-06-01"));
        assert!(request.contains("\"system\":[{\"text\":\"be brief\",\"type\":\"text\"}]"));
        assert!(!lower.contains("anthropic-beta"));
    }

    #[tokio::test]
    async fn oauth_adds_claude_code_system_and_beta_header() {
        let body = json!({
            "content": [{ "type": "text", "text": "ok" }],
            "stop_reason": "end_turn",
            "usage": { "input_tokens": 1, "output_tokens": 1 }
        })
        .to_string();
        let (base_url, server) = serve_once(http_response("application/json", &body)).await;
        let dir = tempfile::tempdir().unwrap();
        let store = AuthStore::new(dir.path().join("auth.json"));
        store
            .set(
                "anthropic",
                crate::auth::Credential::oauth("oauth-token", "refresh", u64::MAX),
            )
            .unwrap();
        let manager = AuthManager::new(store);
        let provider = AnthropicProvider::with_auth(&endpoint(base_url, None), manager).unwrap();
        provider
            .chat(ChatRequest {
                messages: vec![Message::user("hi")],
                ..ChatRequest::default()
            })
            .await
            .unwrap();
        let request = server.await.unwrap();
        let lower = request.to_ascii_lowercase();
        assert!(lower.contains("authorization: bearer oauth-token"));
        assert!(lower.contains("anthropic-beta: claude-code-20250219,oauth-2025-04-20"));
        assert!(request.contains("You are Claude Code, Anthropic's official CLI for Claude."));
    }

    #[tokio::test]
    async fn streams_text_thinking_and_tool_calls() {
        let body = concat!(
            "event: message_start\n",
            "data: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":7,\"output_tokens\":0}}}\n\n",
            "event: content_block_start\n",
            "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"thinking\",\"thinking\":\"\"}}\n\n",
            "event: content_block_delta\n",
            "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"thinking_delta\",\"thinking\":\"plan\"}}\n\n",
            "event: content_block_stop\n",
            "data: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
            "event: content_block_start\n",
            "data: {\"type\":\"content_block_start\",\"index\":1,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
            "event: content_block_delta\n",
            "data: {\"type\":\"content_block_delta\",\"index\":1,\"delta\":{\"type\":\"text_delta\",\"text\":\"hello\"}}\n\n",
            "event: content_block_stop\n",
            "data: {\"type\":\"content_block_stop\",\"index\":1}\n\n",
            "event: content_block_start\n",
            "data: {\"type\":\"content_block_start\",\"index\":2,\"content_block\":{\"type\":\"tool_use\",\"id\":\"call_1\",\"name\":\"read\",\"input\":{}}}\n\n",
            "event: content_block_delta\n",
            "data: {\"type\":\"content_block_delta\",\"index\":2,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"{\\\"path\\\":\\\"a.txt\\\"}\"}}\n\n",
            "event: content_block_stop\n",
            "data: {\"type\":\"content_block_stop\",\"index\":2}\n\n",
            "event: message_delta\n",
            "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"tool_use\"},\"usage\":{\"output_tokens\":5}}\n\n",
            "event: message_stop\n",
            "data: {\"type\":\"message_stop\"}\n\n"
        );
        let (base_url, server) = serve_once(http_response("text/event-stream", body)).await;
        let dir = tempfile::tempdir().unwrap();
        let store = AuthStore::new(dir.path().join("auth.json"));
        store
            .set("anthropic", crate::auth::Credential::api_key("sk-ant-test"))
            .unwrap();
        let provider =
            AnthropicProvider::with_auth(&endpoint(base_url, None), AuthManager::new(store))
                .unwrap();
        let mut stream = provider
            .stream_chat(ChatRequest {
                messages: vec![Message::user("hi")],
                ..ChatRequest::default()
            })
            .await
            .unwrap();
        let mut events = Vec::new();
        while let Some(event) = stream.next().await {
            events.push(event.unwrap());
        }
        assert!(
            events
                .iter()
                .any(|event| matches!(event, StreamEvent::Reasoning(text) if text == "plan"))
        );
        assert!(
            events
                .iter()
                .any(|event| matches!(event, StreamEvent::Text(text) if text == "hello"))
        );
        let call = events
            .iter()
            .find_map(|event| match event {
                StreamEvent::ToolCall(call) => Some(call),
                _ => None,
            })
            .unwrap();
        assert_eq!(call.arguments["path"], "a.txt");
        assert!(events.iter().any(|event| matches!(event, StreamEvent::Usage(usage) if usage.input_tokens == Some(7) && usage.output_tokens == Some(5))));
        server.await.unwrap();
    }

    #[tokio::test]
    async fn oauth_maps_claude_code_tools_and_adds_thinking_beta() {
        let body = json!({
            "content": [
                { "type": "text", "text": "done" },
                { "type": "tool_use", "id": "call_1", "name": "Read", "input": { "path": "a.txt" } }
            ],
            "stop_reason": "tool_use",
            "usage": { "input_tokens": 3, "output_tokens": 2 }
        })
        .to_string();
        let (base_url, server) = serve_once(http_response("application/json", &body)).await;
        let dir = tempfile::tempdir().unwrap();
        let store = AuthStore::new(dir.path().join("auth.json"));
        store
            .set(
                "anthropic",
                crate::auth::Credential::oauth("oauth-token", "refresh", u64::MAX),
            )
            .unwrap();
        let mut config = endpoint(base_url, None);
        config.thinking = true;
        config.max_tokens = 2048;
        let provider = AnthropicProvider::with_auth(&config, AuthManager::new(store)).unwrap();
        let response = provider
            .chat(ChatRequest {
                messages: vec![
                    Message::system("be brief"),
                    Message::user("read a.txt"),
                    Message::assistant_with_tools(
                        "",
                        vec![ToolCall {
                            id: "call_0".to_string(),
                            name: "read".to_string(),
                            arguments: json!({ "path": "a.txt" }),
                        }],
                    ),
                    Message::tool("call_0", "read", "contents"),
                ],
                tools: vec![ToolDefinition {
                    name: "read".to_string(),
                    description: "Read a file".to_string(),
                    parameters: json!({
                        "type": "object",
                        "properties": { "path": { "type": "string" } }
                    }),
                }],
                temperature: Some(0.5),
                max_tokens: None,
            })
            .await
            .unwrap();

        assert_eq!(response.tool_calls.len(), 1);
        assert_eq!(response.tool_calls[0].name, "read");

        let request = server.await.unwrap();
        let lower = request.to_ascii_lowercase();
        assert!(lower.contains("anthropic-beta: claude-code-20250219,oauth-2025-04-20,fine-grained-tool-streaming-2025-05-14,interleaved-thinking-2025-05-14"));
        assert!(
            request.contains(&format!(
                "\"system\":[{{\"text\":\"{CLAUDE_CODE_SYSTEM}\",\"type\":\"text\"}},{{\"text\":\"be brief\",\"type\":\"text\"}}]"
            )),
            "{request}"
        );
        assert!(request.contains("\"name\":\"Read\""), "{request}");
        assert!(request.contains("\"tool_use_id\":\"call_0\""), "{request}");
        assert!(request.contains("\"thinking\":{\"budget_tokens\":1024,\"type\":\"enabled\"}"));
        assert!(!request.contains("\"temperature\""));
    }

    #[tokio::test]
    async fn api_key_keeps_original_tool_names() {
        let body = json!({
            "content": [
                { "type": "tool_use", "id": "call_1", "name": "read", "input": {} }
            ],
            "stop_reason": "tool_use",
            "usage": { "input_tokens": 1, "output_tokens": 1 }
        })
        .to_string();
        let (base_url, server) = serve_once(http_response("application/json", &body)).await;
        let dir = tempfile::tempdir().unwrap();
        let store = AuthStore::new(dir.path().join("auth.json"));
        store
            .set("anthropic", crate::auth::Credential::api_key("sk-ant-test"))
            .unwrap();
        let provider =
            AnthropicProvider::with_auth(&endpoint(base_url, None), AuthManager::new(store))
                .unwrap();
        let response = provider
            .chat(ChatRequest {
                messages: vec![Message::user("hi")],
                tools: vec![ToolDefinition {
                    name: "read".to_string(),
                    description: "Read a file".to_string(),
                    parameters: json!({ "type": "object" }),
                }],
                ..ChatRequest::default()
            })
            .await
            .unwrap();
        assert_eq!(response.tool_calls[0].name, "read");
        let request = server.await.unwrap();
        let lower = request.to_ascii_lowercase();
        assert!(lower.contains("anthropic-beta: fine-grained-tool-streaming-2025-05-14"));
        assert!(!lower.contains("claude-code-20250219"));
        assert!(request.contains("\"name\":\"read\""), "{request}");
        assert!(!request.contains(CLAUDE_CODE_SYSTEM));
    }
}
