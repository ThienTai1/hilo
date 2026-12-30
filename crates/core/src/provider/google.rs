//! Adapter for Google's Gemini Generative Language API (`v1beta`).

use std::collections::HashSet;
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Value, json};

use crate::auth::{AuthManager, ResolvedAuth};
use crate::config::EndpointConfig;
use crate::error::{HiloError, Result};

use super::http;
use super::openai::describe_error_body;
use super::types::{
    ChatRequest, ChatResponse, Provider, ProviderStream, Role, StreamEvent, TokenUsage, ToolCall,
    ToolDefinition, new_call_id,
};

pub struct GoogleProvider {
    name: String,
    model: String,
    base_url: String,
    max_tokens: u32,
    timeout: Duration,
    thinking: bool,
    client: reqwest::Client,
    auth: AuthManager,
    api_key_env: Option<String>,
}

impl GoogleProvider {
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
            api_key_env: endpoint.api_key_env.clone(),
        })
    }

    fn api_base(&self) -> String {
        if self.base_url.ends_with("/v1beta") {
            self.base_url.clone()
        } else {
            format!("{}/v1beta", self.base_url)
        }
    }

    fn model_resource(&self) -> String {
        if self.model.starts_with("models/") {
            self.model.clone()
        } else {
            format!("models/{}", self.model)
        }
    }

    fn requires_tool_call_id(&self) -> bool {
        let model = self
            .model
            .trim_start_matches("models/")
            .to_ascii_lowercase();
        if model.starts_with("claude-") || model.starts_with("gpt-oss-") {
            return true;
        }
        gemini_major_version(&model).is_some_and(|major| major >= 3)
    }

    async fn resolve_auth(&self) -> Result<ResolvedAuth> {
        self.auth
            .resolve("google", self.api_key_env.as_deref())
            .await?
            .ok_or_else(|| {
                HiloError::Provider(format!(
                    "google endpoint '{}' has no credentials; run `hilo auth login google` or set GEMINI_API_KEY",
                    self.name
                ))
            })
    }

    fn apply_auth(
        &self,
        mut builder: reqwest::RequestBuilder,
        auth: &ResolvedAuth,
    ) -> reqwest::RequestBuilder {
        if auth.is_oauth() {
            builder = builder.bearer_auth(&auth.token);
        } else {
            builder = builder.header("x-goog-api-key", &auth.token);
        }
        builder
    }

    fn body(&self, request: &ChatRequest) -> Value {
        let (system, contents) = convert_messages(request, self.requires_tool_call_id());
        let mut body = json!({ "contents": contents });
        let mut generation_config = serde_json::Map::new();
        let max_tokens = request.max_tokens.unwrap_or(self.max_tokens);
        if max_tokens > 0 {
            generation_config.insert("maxOutputTokens".to_string(), json!(max_tokens));
        }
        if let Some(temperature) = request.temperature {
            generation_config.insert("temperature".to_string(), json!(temperature));
        }
        if self.thinking {
            generation_config.insert(
                "thinkingConfig".to_string(),
                json!({ "includeThoughts": true }),
            );
        }
        if !generation_config.is_empty() {
            body["generationConfig"] = Value::Object(generation_config);
        }
        if let Some(system) = system
            && !system.trim().is_empty()
        {
            body["systemInstruction"] = json!({ "parts": [{ "text": system }] });
        }
        if !request.tools.is_empty() {
            body["tools"] = json!([{
                "functionDeclarations": request.tools.iter().map(tool_to_google).collect::<Vec<_>>()
            }]);
        }
        body
    }

    async fn send(&self, request: &ChatRequest, stream: bool) -> Result<reqwest::Response> {
        let auth = self.resolve_auth().await?;
        let url = if stream {
            format!(
                "{}/{}:streamGenerateContent?alt=sse",
                self.api_base(),
                self.model_resource()
            )
        } else {
            format!(
                "{}/{}:generateContent",
                self.api_base(),
                self.model_resource()
            )
        };
        let mut builder = self
            .client
            .post(url)
            .header("content-type", "application/json")
            .json(&self.body(request));
        builder = self.apply_auth(builder, &auth);
        let response = if stream {
            http::send_stream_request(builder, self.timeout).await?
        } else {
            builder.timeout(self.timeout).send().await?
        };
        if !response.status().is_success() {
            let status = response.status().as_u16();
            let body = http::read_error_body(response, self.timeout).await;
            return Err(HiloError::Provider(format!(
                "google endpoint '{}' returned HTTP {status}: {}",
                self.name,
                describe_error_body(&body)
            )));
        }
        Ok(response)
    }
}

#[async_trait]
impl Provider for GoogleProvider {
    fn name(&self) -> &str {
        &self.name
    }

    fn model(&self) -> &str {
        &self.model
    }

    fn kind(&self) -> &'static str {
        "google"
    }

    fn default_max_tokens(&self) -> Option<u32> {
        Some(self.max_tokens)
    }

    async fn chat(&self, request: ChatRequest) -> Result<ChatResponse> {
        let response = self.send(&request, false).await?;
        let value: Value = response.json().await?;
        if value.get("error").is_some() {
            return Err(HiloError::Provider(format!(
                "google endpoint '{}' reported an error: {}",
                self.name,
                describe_error_body(&value.to_string())
            )));
        }
        let mut content = String::new();
        let mut reasoning = String::new();
        let mut tool_calls = Vec::new();
        let mut seen_ids = HashSet::new();
        let candidate = value
            .get("candidates")
            .and_then(|candidates| candidates.get(0));
        if let Some(parts) = candidate
            .and_then(|candidate| candidate.get("content"))
            .and_then(|content| content.get("parts"))
            .and_then(Value::as_array)
        {
            for part in parts {
                if let Some(text) = part.get("text").and_then(Value::as_str) {
                    if part
                        .get("thought")
                        .and_then(Value::as_bool)
                        .unwrap_or(false)
                    {
                        reasoning.push_str(text);
                    } else {
                        content.push_str(text);
                    }
                }
                if let Some(call) = part.get("functionCall") {
                    tool_calls.push(tool_call_from(call, &mut seen_ids));
                }
            }
        }
        let raw_finish = candidate
            .and_then(|candidate| candidate.get("finishReason"))
            .and_then(Value::as_str);
        if let Some(reason) = raw_finish
            && map_finish_reason(reason) == "error"
        {
            return Err(HiloError::Provider(format!(
                "google endpoint '{}' stopped with finish reason {reason}",
                self.name
            )));
        }
        Ok(ChatResponse {
            content,
            reasoning,
            tool_calls,
            usage: value
                .get("usageMetadata")
                .map(usage_from)
                .unwrap_or_default(),
            finish_reason: raw_finish.map(map_finish_reason),
        })
    }

    async fn stream_chat(&self, request: ChatRequest) -> Result<ProviderStream> {
        let response = self.send(&request, true).await?;
        let mut bytes = response.bytes_stream();
        let endpoint_name = self.name.clone();
        let timeout = self.timeout;

        let stream: ProviderStream = Box::pin(async_stream::try_stream! {
            let mut buffer = String::new();
            let mut usage: Option<TokenUsage> = None;
            let mut finish_reason: Option<String> = None;
            let mut seen_ids = HashSet::new();
            let mut received_chunks = 0usize;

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
                    received_chunks += 1;
                    if value.get("error").is_some() {
                        Err(HiloError::Provider(format!(
                            "google endpoint '{endpoint_name}' reported an error: {}",
                            describe_error_body(&value.to_string())
                        )))?;
                    }
                    if let Some(reason) = value
                        .get("promptFeedback")
                        .and_then(|feedback| feedback.get("blockReason"))
                        .and_then(Value::as_str)
                    {
                        Err(HiloError::Provider(format!(
                            "google endpoint '{endpoint_name}' blocked the prompt: {reason}"
                        )))?;
                    }
                    if let Some(candidate) = value
                        .get("candidates")
                        .and_then(|candidates| candidates.get(0))
                    {
                        if let Some(parts) = candidate
                            .get("content")
                            .and_then(|content| content.get("parts"))
                            .and_then(Value::as_array)
                        {
                            for part in parts {
                                if let Some(text) = part.get("text").and_then(Value::as_str) {
                                    if text.is_empty() {
                                        continue;
                                    }
                                    if part.get("thought").and_then(Value::as_bool).unwrap_or(false) {
                                        yield StreamEvent::Reasoning(text.to_string());
                                    } else {
                                        yield StreamEvent::Text(text.to_string());
                                    }
                                }
                                if let Some(call) = part.get("functionCall") {
                                    yield StreamEvent::ToolCall(tool_call_from(call, &mut seen_ids));
                                }
                            }
                        }
                        if let Some(reason) = candidate.get("finishReason").and_then(Value::as_str) {
                            finish_reason = Some(reason.to_string());
                        }
                    }
                    if let Some(metadata) = value.get("usageMetadata") {
                        usage = Some(usage_from(metadata));
                    }
                }
            }

            let Some(reason) = finish_reason else {
                Err(HiloError::Provider(format!(
                    "google endpoint '{endpoint_name}' stream ended without a finish reason after {received_chunks} chunk(s)"
                )))?;
                unreachable!();
            };
            if map_finish_reason(&reason) == "error" {
                Err(HiloError::Provider(format!(
                    "google endpoint '{endpoint_name}' stopped with finish reason {reason}"
                )))?;
            }
            if let Some(usage) = usage {
                yield StreamEvent::Usage(usage);
            }
            yield StreamEvent::Done {
                finish_reason: Some(reason),
            };
        });

        Ok(stream)
    }

    async fn list_models(&self) -> Result<Vec<String>> {
        let auth = self.resolve_auth().await?;
        let builder = self
            .client
            .get(format!("{}/models", self.api_base()))
            .header("Accept", "application/json");
        let response = self
            .apply_auth(builder, &auth)
            .timeout(self.timeout)
            .send()
            .await?;
        if !response.status().is_success() {
            let status = response.status().as_u16();
            let body = http::read_error_body(response, self.timeout).await;
            return Err(HiloError::Provider(format!(
                "google endpoint '{}' returned HTTP {status} while listing models: {}",
                self.name,
                describe_error_body(&body)
            )));
        }
        let value: Value = response.json().await?;
        let mut models = Vec::new();
        for model in value
            .get("models")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let Some(name) = model.get("name").and_then(Value::as_str) else {
                continue;
            };
            let supports_generate = model
                .get("supportedGenerationMethods")
                .and_then(Value::as_array)
                .map(|methods| {
                    methods
                        .iter()
                        .any(|method| method.as_str() == Some("generateContent"))
                })
                .unwrap_or(true);
            if !supports_generate {
                continue;
            }
            models.push(name.strip_prefix("models/").unwrap_or(name).to_string());
        }
        Ok(models)
    }
}

fn gemini_major_version(model_id: &str) -> Option<u32> {
    let lower = model_id.to_ascii_lowercase();
    let index = lower.find("gemini-")?;
    let rest = &lower[index + "gemini-".len()..];
    let rest = rest.strip_prefix("live-").unwrap_or(rest);
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    digits.parse().ok()
}

fn tool_call_from(call: &Value, seen_ids: &mut HashSet<String>) -> ToolCall {
    let name = call
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let provided = call
        .get("id")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty());
    let id = match provided {
        Some(id) if !seen_ids.contains(id) => id.to_string(),
        _ => new_call_id(),
    };
    seen_ids.insert(id.clone());
    let arguments = call.get("args").cloned().unwrap_or_else(|| json!({}));
    ToolCall {
        id,
        name,
        arguments,
    }
}

fn usage_from(value: &Value) -> TokenUsage {
    let input = value
        .get("promptTokenCount")
        .and_then(Value::as_u64)
        .map(|count| {
            count.saturating_sub(
                value
                    .get("cachedContentTokenCount")
                    .and_then(Value::as_u64)
                    .unwrap_or(0),
            )
        });
    let output = match (
        value.get("candidatesTokenCount").and_then(Value::as_u64),
        value.get("thoughtsTokenCount").and_then(Value::as_u64),
    ) {
        (Some(candidates), Some(thoughts)) => Some(candidates + thoughts),
        (Some(candidates), None) => Some(candidates),
        (None, Some(thoughts)) => Some(thoughts),
        (None, None) => None,
    };
    TokenUsage {
        input_tokens: input,
        output_tokens: output,
    }
}

fn map_finish_reason(reason: &str) -> String {
    match reason {
        "STOP" => "stop",
        "MAX_TOKENS" | "CONTINUATION" => "length",
        "BLOCKLIST"
        | "PROHIBITED_CONTENT"
        | "SPII"
        | "SAFETY"
        | "IMAGE_SAFETY"
        | "IMAGE_PROHIBITED_CONTENT"
        | "IMAGE_RECITATION"
        | "IMAGE_OTHER"
        | "RECITATION"
        | "FINISH_REASON_UNSPECIFIED"
        | "OTHER"
        | "LANGUAGE"
        | "MALFORMED_FUNCTION_CALL"
        | "UNEXPECTED_TOOL_CALL"
        | "TOO_MANY_TOOL_CALLS"
        | "NO_IMAGE"
        | "MISSING_THOUGHT_SIGNATURE"
        | "MALFORMED_RESPONSE"
        | "ESCALATION"
        | "PUP_LIMITED_DISABLED"
        | "MODEL_ARMOR" => "error",
        other => other,
    }
    .to_string()
}

fn tool_to_google(definition: &ToolDefinition) -> Value {
    json!({
        "name": definition.name,
        "description": definition.description,
        "parametersJsonSchema": definition.parameters,
    })
}

fn convert_messages(request: &ChatRequest, include_tool_ids: bool) -> (Option<String>, Vec<Value>) {
    let mut system_parts = Vec::new();
    let mut contents: Vec<Value> = Vec::new();

    for message in &request.messages {
        match message.role {
            Role::System => {
                if !message.content.trim().is_empty() {
                    system_parts.push(message.content.clone());
                }
            }
            Role::User => {
                push_parts(
                    &mut contents,
                    "user",
                    vec![json!({ "text": message.content })],
                );
            }
            Role::Assistant => {
                let mut parts = Vec::new();
                if !message.content.is_empty() {
                    parts.push(json!({ "text": message.content }));
                }
                for call in &message.tool_calls {
                    let mut function_call = json!({
                        "name": call.name,
                        "args": call.arguments,
                    });
                    if include_tool_ids {
                        function_call["id"] = json!(call.id);
                    }
                    parts.push(json!({ "functionCall": function_call }));
                }
                if !parts.is_empty() {
                    push_parts(&mut contents, "model", parts);
                }
            }
            Role::Tool => {
                let mut function_response = json!({
                    "name": message.tool_name.clone().unwrap_or_default(),
                    "response": { "output": message.content },
                });
                if include_tool_ids && let Some(id) = &message.tool_call_id {
                    function_response["id"] = json!(id);
                }
                let part = json!({ "functionResponse": function_response });
                let merge = contents.last_mut().filter(|last| {
                    last.get("role").and_then(Value::as_str) == Some("user")
                        && last
                            .get("parts")
                            .and_then(Value::as_array)
                            .map(|parts| {
                                parts
                                    .iter()
                                    .any(|part| part.get("functionResponse").is_some())
                            })
                            .unwrap_or(false)
                });
                if let Some(last) = merge
                    && let Some(parts) = last.get_mut("parts").and_then(Value::as_array_mut)
                {
                    parts.push(part);
                } else {
                    push_parts(&mut contents, "user", vec![part]);
                }
            }
        }
    }

    let system = if system_parts.is_empty() {
        None
    } else {
        Some(system_parts.join("\n\n"))
    };
    (system, contents)
}

fn push_parts(contents: &mut Vec<Value>, role: &str, parts: Vec<Value>) {
    if let Some(last) = contents.last_mut()
        && last.get("role").and_then(Value::as_str) == Some(role)
        && let Some(existing) = last.get_mut("parts").and_then(Value::as_array_mut)
    {
        existing.extend(parts);
        return;
    }
    contents.push(json!({ "role": role, "parts": parts }));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::AuthStore;
    use crate::provider::types::Message;
    use futures_util::StreamExt;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    fn endpoint(base_url: String) -> EndpointConfig {
        EndpointConfig {
            name: "gemini".to_string(),
            provider: crate::config::ProviderKind::Google,
            base_url,
            model: "gemini-2.5-pro".to_string(),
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
    async fn sends_api_key_and_parses_generate_content() {
        let body = json!({
            "candidates": [{
                "content": { "parts": [
                    { "text": "plan", "thought": true },
                    { "text": "done" },
                    { "functionCall": { "name": "read", "args": { "path": "a.txt" } } }
                ]},
                "finishReason": "STOP"
            }],
            "usageMetadata": { "promptTokenCount": 10, "candidatesTokenCount": 4, "thoughtsTokenCount": 2 }
        })
        .to_string();
        let (base_url, server) = serve_once(http_response("application/json", &body)).await;
        let dir = tempfile::tempdir().unwrap();
        let store = AuthStore::new(dir.path().join("auth.json"));
        store
            .set("google", crate::auth::Credential::api_key("gemini-key"))
            .unwrap();
        let provider =
            GoogleProvider::with_auth(&endpoint(base_url), AuthManager::new(store)).unwrap();
        let response = provider
            .chat(ChatRequest {
                messages: vec![
                    Message::system("be brief"),
                    Message::user("hi"),
                    Message::assistant_with_tools(
                        "",
                        vec![ToolCall {
                            id: "call_1".into(),
                            name: "read".into(),
                            arguments: json!({ "path": "a.txt" }),
                        }],
                    ),
                    Message::tool("call_1", "read", "contents"),
                ],
                ..ChatRequest::default()
            })
            .await
            .unwrap();
        assert_eq!(response.content, "done");
        assert_eq!(response.reasoning, "plan");
        assert_eq!(response.tool_calls[0].name, "read");
        assert_eq!(response.usage.input_tokens, Some(10));
        assert_eq!(response.usage.output_tokens, Some(6));

        let request = server.await.unwrap();
        let lower = request.to_ascii_lowercase();
        assert!(lower.contains("x-goog-api-key: gemini-key"));
        assert!(request.contains("/v1beta/models/gemini-2.5-pro:generateContent"));
        assert!(request.contains("\"systemInstruction\""));
        assert!(request.contains("\"functionResponse\""));
    }

    #[tokio::test]
    async fn streams_sse_parts() {
        let body = concat!(
            "data: {\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"think\",\"thought\":true}]}}]}\n\n",
            "data: {\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"hello\"}]},\"finishReason\":\"STOP\"}],\"usageMetadata\":{\"promptTokenCount\":3,\"candidatesTokenCount\":2}}\n\n"
        );
        let (base_url, server) = serve_once(http_response("text/event-stream", body)).await;
        let dir = tempfile::tempdir().unwrap();
        let store = AuthStore::new(dir.path().join("auth.json"));
        store
            .set("google", crate::auth::Credential::api_key("gemini-key"))
            .unwrap();
        let provider =
            GoogleProvider::with_auth(&endpoint(base_url), AuthManager::new(store)).unwrap();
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
                .any(|event| matches!(event, StreamEvent::Reasoning(text) if text == "think"))
        );
        assert!(
            events
                .iter()
                .any(|event| matches!(event, StreamEvent::Text(text) if text == "hello"))
        );
        assert!(events.iter().any(
            |event| matches!(event, StreamEvent::Usage(usage) if usage.input_tokens == Some(3))
        ));
        let request = server.await.unwrap();
        assert!(request.contains(":streamGenerateContent?alt=sse"));
    }
}
