//! Adapter for the ChatGPT/Codex Responses backend.
//!
//! Codex OAuth tokens are accepted by `https://chatgpt.com/backend-api/codex`
//! and require the account id from the token's JWT claims. Requests use the
//! OpenAI Responses wire format (`store: false`, streaming only), so [`chat`]
//! is implemented by collecting the stream.

use std::collections::HashMap;
use std::time::Duration;

use async_trait::async_trait;
use futures_util::StreamExt;
use serde_json::{Value, json};

use crate::auth::{AuthManager, ResolvedAuth};
use crate::config::EndpointConfig;
use crate::error::{HiloError, Result};

use super::http;
use super::openai::describe_error_body;
use super::types::{
    ChatRequest, ChatResponse, Message, Provider, ProviderStream, Role, StreamEvent, TokenUsage,
    ToolCall, new_call_id,
};

pub struct OpenAiCodexProvider {
    name: String,
    model: String,
    base_url: String,
    max_tokens: u32,
    timeout: Duration,
    thinking: bool,
    client: reqwest::Client,
    auth: AuthManager,
    session_id: String,
}

impl OpenAiCodexProvider {
    pub fn new(endpoint: &EndpointConfig) -> Result<Self> {
        Self::with_auth(endpoint, AuthManager::from_env())
    }

    pub(crate) fn with_auth(endpoint: &EndpointConfig, auth: AuthManager) -> Result<Self> {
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
            session_id: uuid::Uuid::new_v4().to_string(),
        })
    }

    fn url(&self) -> String {
        if self.base_url.ends_with("/codex/responses") {
            self.base_url.clone()
        } else if self.base_url.ends_with("/codex") {
            format!("{}/responses", self.base_url)
        } else {
            format!("{}/codex/responses", self.base_url)
        }
    }

    async fn resolve_auth(&self) -> Result<ResolvedAuth> {
        let auth = self
            .auth
            .resolve("openai-codex", None)
            .await?
            .ok_or_else(|| {
                HiloError::Provider(format!(
                    "openai-codex endpoint '{}' has no credentials; run `hilo auth login openai-codex`",
                    self.name
                ))
            })?;
        if auth.account_id.is_none() {
            return Err(HiloError::Provider(format!(
                "openai-codex endpoint '{}' has no ChatGPT account id; run `hilo auth login openai-codex` again",
                self.name
            )));
        }
        Ok(auth)
    }

    fn body(&self, request: &ChatRequest) -> Value {
        let input = convert_input(&request.messages);
        let mut body = json!({
            "model": self.model,
            "store": false,
            "stream": true,
            "input": input,
            "text": { "verbosity": "low" },
            "include": ["reasoning.encrypted_content"],
            "prompt_cache_key": self.session_id,
            "tool_choice": "auto",
            "parallel_tool_calls": true,
        });
        let max_tokens = request.max_tokens.unwrap_or(self.max_tokens);
        if max_tokens > 0 {
            body["max_output_tokens"] = json!(max_tokens.max(1024));
        }
        if let Some(temperature) = request.temperature {
            body["temperature"] = json!(temperature);
        }
        if self.thinking {
            body["reasoning"] = json!({ "effort": "medium", "summary": "auto" });
        }
        if !request.tools.is_empty() {
            body["tools"] = Value::Array(
                request
                    .tools
                    .iter()
                    .map(|tool| {
                        json!({
                            "type": "function",
                            "name": tool.name,
                            "description": tool.description,
                            "parameters": tool.parameters,
                        })
                    })
                    .collect(),
            );
        }
        body
    }

    async fn send(&self, request: &ChatRequest) -> Result<reqwest::Response> {
        let auth = self.resolve_auth().await?;
        let account_id = auth.account_id.as_deref().unwrap_or_default();
        let builder = self
            .client
            .post(self.url())
            .header("Authorization", format!("Bearer {}", auth.token))
            .header("chatgpt-account-id", account_id)
            .header("originator", "hilo")
            .header("OpenAI-Beta", "responses=experimental")
            .header("session-id", &self.session_id)
            .header("x-client-request-id", &self.session_id)
            .header("accept", "text/event-stream")
            .header("content-type", "application/json")
            .json(&self.body(request));
        let response = http::send_stream_request(builder, self.timeout).await?;
        if !response.status().is_success() {
            let status = response.status().as_u16();
            let body = http::read_error_body(response, self.timeout).await;
            return Err(HiloError::Provider(format!(
                "openai-codex endpoint '{}' returned HTTP {status}: {}",
                self.name,
                describe_error_body(&body)
            )));
        }
        Ok(response)
    }

    fn make_stream(&self, response: reqwest::Response) -> ProviderStream {
        let mut bytes = response.bytes_stream();
        let endpoint_name = self.name.clone();
        let timeout = self.timeout;

        Box::pin(async_stream::try_stream! {
            let mut buffer = String::new();
            let mut builders: HashMap<u64, CodexToolBuilder> = HashMap::new();
            let mut saw_terminal = false;

            'outer: loop {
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
                    let event_type = value.get("type").and_then(Value::as_str).unwrap_or_default();
                    match event_type {
                        "response.output_item.added" => {
                            let index = value.get("output_index").and_then(Value::as_u64).unwrap_or(0);
                            if let Some(item) = value.get("item")
                                && item.get("type").and_then(Value::as_str) == Some("function_call")
                            {
                                builders.insert(
                                    index,
                                    CodexToolBuilder {
                                        id: item
                                            .get("call_id")
                                            .or_else(|| item.get("id"))
                                            .and_then(Value::as_str)
                                            .map(str::to_string)
                                            .unwrap_or_else(new_call_id),
                                        name: item
                                            .get("name")
                                            .and_then(Value::as_str)
                                            .unwrap_or_default()
                                            .to_string(),
                                        arguments: item
                                            .get("arguments")
                                            .and_then(Value::as_str)
                                            .unwrap_or_default()
                                            .to_string(),
                                    },
                                );
                            }
                        }
                        "response.output_text.delta" | "response.refusal.delta" => {
                            if let Some(delta) = value.get("delta").and_then(Value::as_str)
                                && !delta.is_empty()
                            {
                                yield StreamEvent::Text(delta.to_string());
                            }
                        }
                        "response.reasoning_summary_text.delta" | "response.reasoning_text.delta" => {
                            if let Some(delta) = value.get("delta").and_then(Value::as_str)
                                && !delta.is_empty()
                            {
                                yield StreamEvent::Reasoning(delta.to_string());
                            }
                        }
                        "response.function_call_arguments.delta" => {
                            let index = value.get("output_index").and_then(Value::as_u64).unwrap_or(0);
                            if let Some(delta) = value.get("delta").and_then(Value::as_str)
                                && let Some(builder) = builders.get_mut(&index)
                            {
                                builder.arguments.push_str(delta);
                            }
                        }
                        "response.function_call_arguments.done" => {
                            let index = value.get("output_index").and_then(Value::as_u64).unwrap_or(0);
                            if let Some(arguments) = value.get("arguments").and_then(Value::as_str)
                                && let Some(builder) = builders.get_mut(&index)
                            {
                                builder.arguments = arguments.to_string();
                            }
                        }
                        "response.output_item.done" => {
                            let index = value.get("output_index").and_then(Value::as_u64).unwrap_or(0);
                            if let Some(item) = value.get("item")
                                && item.get("type").and_then(Value::as_str) == Some("function_call")
                            {
                                let builder = builders.remove(&index).unwrap_or_else(|| CodexToolBuilder {
                                    id: item
                                        .get("call_id")
                                        .or_else(|| item.get("id"))
                                        .and_then(Value::as_str)
                                        .map(str::to_string)
                                        .unwrap_or_else(new_call_id),
                                    name: item
                                        .get("name")
                                        .and_then(Value::as_str)
                                        .unwrap_or_default()
                                        .to_string(),
                                    arguments: item
                                        .get("arguments")
                                        .and_then(Value::as_str)
                                        .unwrap_or_default()
                                        .to_string(),
                                });
                                if !builder.name.is_empty() {
                                    let arguments = serde_json::from_str(&builder.arguments)
                                        .unwrap_or_else(|_| json!({}));
                                    yield StreamEvent::ToolCall(ToolCall {
                                        id: builder.id,
                                        name: builder.name,
                                        arguments,
                                    });
                                }
                            }
                        }
                        "response.completed" | "response.done" | "response.incomplete" => {
                            saw_terminal = true;
                            if let Some(response) = value.get("response")
                                && let Some(usage) = response.get("usage")
                            {
                                yield StreamEvent::Usage(usage_from(usage));
                            }
                            let finish_reason = if event_type == "response.incomplete" {
                                value
                                    .get("response")
                                    .and_then(|response| response.get("incomplete_details"))
                                    .and_then(|details| details.get("reason"))
                                    .and_then(Value::as_str)
                                    .map(str::to_string)
                                    .or_else(|| Some("incomplete".to_string()))
                            } else {
                                value
                                    .get("response")
                                    .and_then(|response| response.get("status"))
                                    .and_then(Value::as_str)
                                    .map(str::to_string)
                                    .or_else(|| Some(event_type.to_string()))
                            };
                            yield StreamEvent::Done { finish_reason };
                            break 'outer;
                        }
                        "response.failed" => {
                            let error = value
                                .get("response")
                                .and_then(|response| response.get("error"))
                                .cloned()
                                .unwrap_or_else(|| value.clone());
                            Err(HiloError::Provider(format!(
                                "openai-codex endpoint '{endpoint_name}' reported an error: {}",
                                describe_error_body(&error.to_string())
                            )))?;
                        }
                        "error" => {
                            let message = value
                                .get("message")
                                .and_then(Value::as_str)
                                .map(str::to_string)
                                .unwrap_or_else(|| value.to_string());
                            Err(HiloError::Provider(format!(
                                "openai-codex endpoint '{endpoint_name}' reported an error: {message}"
                            )))?;
                        }
                        _ => {}
                    }
                }
            }

            if !saw_terminal {
                Err(HiloError::Provider(format!(
                    "openai-codex endpoint '{endpoint_name}' stream ended before a terminal response event"
                )))?;
            }
        })
    }
}

struct CodexToolBuilder {
    id: String,
    name: String,
    arguments: String,
}

#[async_trait]
impl Provider for OpenAiCodexProvider {
    fn name(&self) -> &str {
        &self.name
    }

    fn model(&self) -> &str {
        &self.model
    }

    fn kind(&self) -> &'static str {
        "openai-codex"
    }

    fn default_max_tokens(&self) -> Option<u32> {
        Some(self.max_tokens)
    }

    async fn chat(&self, request: ChatRequest) -> Result<ChatResponse> {
        let response = self.send(&request).await?;
        let mut stream = self.make_stream(response);
        let mut content = String::new();
        let mut reasoning = String::new();
        let mut tool_calls = Vec::new();
        let mut usage = TokenUsage::default();
        let mut finish_reason = None;
        while let Some(event) = stream.next().await {
            match event? {
                StreamEvent::Text(text) => content.push_str(&text),
                StreamEvent::Reasoning(text) => reasoning.push_str(&text),
                StreamEvent::ToolCall(call) => tool_calls.push(call),
                StreamEvent::Usage(value) => usage = value,
                StreamEvent::Done {
                    finish_reason: reason,
                } => {
                    finish_reason = reason;
                }
            }
        }
        Ok(ChatResponse {
            content,
            reasoning,
            tool_calls,
            usage,
            finish_reason,
        })
    }

    async fn stream_chat(&self, request: ChatRequest) -> Result<ProviderStream> {
        let response = self.send(&request).await?;
        Ok(self.make_stream(response))
    }

    async fn list_models(&self) -> Result<Vec<String>> {
        Ok(vec![self.model.clone()])
    }
}

fn convert_input(messages: &[Message]) -> Vec<Value> {
    let mut input = Vec::new();
    for message in messages {
        match message.role {
            Role::System => {
                if !message.content.trim().is_empty() {
                    input.push(json!({ "role": "developer", "content": message.content }));
                }
            }
            Role::User => {
                input.push(json!({
                    "role": "user",
                    "content": [{ "type": "input_text", "text": message.content }],
                }));
            }
            Role::Assistant => {
                if !message.content.is_empty() {
                    input.push(json!({
                        "type": "message",
                        "role": "assistant",
                        "content": [{ "type": "output_text", "text": message.content, "annotations": [] }],
                        "status": "completed",
                    }));
                }
                for call in &message.tool_calls {
                    input.push(json!({
                        "type": "function_call",
                        "call_id": call.id,
                        "name": call.name,
                        "status": "completed",
                        "arguments": call.arguments.to_string(),
                    }));
                }
            }
            Role::Tool => {
                input.push(json!({
                    "type": "function_call_output",
                    "call_id": message.tool_call_id.clone().unwrap_or_default(),
                    "output": message.content,
                }));
            }
        }
    }
    input
}

fn usage_from(value: &Value) -> TokenUsage {
    let input_tokens = value.get("input_tokens").and_then(Value::as_u64);
    let output_tokens = value.get("output_tokens").and_then(Value::as_u64);
    TokenUsage {
        input_tokens,
        output_tokens,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::AuthStore;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    fn endpoint(base_url: String) -> EndpointConfig {
        EndpointConfig {
            name: "codex".to_string(),
            provider: crate::config::ProviderKind::OpenAiCodex,
            base_url,
            model: "gpt-5-codex".to_string(),
            api_key_env: None,
            timeout_secs: 5,
            max_tokens: 256,
            thinking: false,
            thinking_effort: None,
            context_window: None,
            input_cost_per_million: None,
            output_cost_per_million: None,
        }
    }

    fn jwt_with_account(account_id: &str) -> String {
        use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
        let header = URL_SAFE_NO_PAD.encode(r#"{"alg":"none"}"#);
        let payload = URL_SAFE_NO_PAD.encode(
            json!({ "https://api.openai.com/auth": { "chatgpt_account_id": account_id } })
                .to_string(),
        );
        format!("{header}.{payload}.sig")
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
    async fn sends_codex_headers_and_parses_streamed_response() {
        let body = concat!(
            "event: response.output_item.added\n",
            "data: {\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{\"type\":\"function_call\",\"call_id\":\"call_1\",\"name\":\"read\",\"arguments\":\"\"}}\n\n",
            "event: response.function_call_arguments.delta\n",
            "data: {\"type\":\"response.function_call_arguments.delta\",\"output_index\":0,\"delta\":\"{\\\"path\\\":\\\"a.txt\\\"}\"}\n\n",
            "event: response.output_text.delta\n",
            "data: {\"type\":\"response.output_text.delta\",\"delta\":\"done\"}\n\n",
            "event: response.reasoning_summary_text.delta\n",
            "data: {\"type\":\"response.reasoning_summary_text.delta\",\"delta\":\"plan\"}\n\n",
            "event: response.output_item.done\n",
            "data: {\"type\":\"response.output_item.done\",\"output_index\":0,\"item\":{\"type\":\"function_call\",\"call_id\":\"call_1\",\"name\":\"read\",\"arguments\":\"{\\\"path\\\":\\\"a.txt\\\"}\"}}\n\n",
            "event: response.completed\n",
            "data: {\"type\":\"response.completed\",\"response\":{\"usage\":{\"input_tokens\":8,\"output_tokens\":3}}}\n\n"
        );
        let (base_url, server) = serve_once(http_response("text/event-stream", body)).await;
        let dir = tempfile::tempdir().unwrap();
        let store = AuthStore::new(dir.path().join("auth.json"));
        let token = jwt_with_account("acct-123");
        store
            .set(
                "openai-codex",
                crate::auth::Credential::oauth(token.clone(), "refresh", u64::MAX),
            )
            .unwrap();
        let provider =
            OpenAiCodexProvider::with_auth(&endpoint(base_url), AuthManager::new(store)).unwrap();
        let response = provider
            .chat(ChatRequest {
                messages: vec![
                    Message::system("be brief"),
                    Message::user("hi"),
                    Message::assistant_with_tools(
                        "",
                        vec![ToolCall {
                            id: "call_0".into(),
                            name: "ls".into(),
                            arguments: json!({}),
                        }],
                    ),
                    Message::tool("call_0", "ls", "file"),
                ],
                ..ChatRequest::default()
            })
            .await
            .unwrap();
        assert_eq!(response.content, "done");
        assert_eq!(response.reasoning, "plan");
        assert_eq!(response.tool_calls[0].arguments["path"], "a.txt");
        assert_eq!(response.usage.input_tokens, Some(8));
        assert_eq!(response.usage.output_tokens, Some(3));

        let request = server.await.unwrap();
        assert!(request.starts_with("POST /codex/responses HTTP/1.1"));
        let lower = request.to_ascii_lowercase();
        assert!(lower.contains(&format!("authorization: bearer {}", token.to_lowercase())));
        assert!(lower.contains("chatgpt-account-id: acct-123"));
        assert!(lower.contains("openai-beta: responses=experimental"));
        assert!(lower.contains("originator: hilo"));
        assert!(request.contains("\"store\":false"));
        assert!(request.contains("\"role\":\"developer\""));
        assert!(request.contains("\"type\":\"function_call_output\""));
    }
}
