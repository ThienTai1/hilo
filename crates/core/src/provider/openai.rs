use std::time::{Duration, Instant};

use async_trait::async_trait;
use serde_json::{Value, json};

use crate::auth::{AuthManager, ResolvedAuth};
use crate::config::EndpointConfig;
use crate::error::{HiloError, Result};

use super::http;
use super::types::{
    ChatRequest, ChatResponse, Message, Provider, ProviderStream, Role, StreamEvent, TokenUsage,
    ToolCall, new_call_id,
};

/// Copilot expects `X-Initiator` to distinguish user-initiated requests from
/// agent-initiated follow-ups after assistant or tool messages.
pub(crate) fn copilot_initiator(messages: &[Message]) -> &'static str {
    match messages.last().map(|message| message.role) {
        Some(Role::Assistant) | Some(Role::Tool) => "agent",
        _ => "user",
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum DynamicHeaders {
    #[default]
    None,
    Copilot,
}

/// Options that distinguish OpenAI-compatible providers built on this adapter.
#[derive(Debug, Clone)]
pub(crate) struct CompatOptions {
    /// Label reported by [`Provider::kind`] and in error messages.
    pub kind: &'static str,
    /// Extra HTTP headers sent with every request.
    pub headers: Vec<(&'static str, String)>,
    /// Ask for a final usage chunk when streaming.
    pub stream_usage: bool,
    /// Refuse to send without a resolved credential.
    pub require_api_key: bool,
    /// Provider-specific headers computed from the request.
    pub dynamic_headers: DynamicHeaders,
    /// Default base URL for the provider; when the endpoint uses this (or an
    /// empty) base URL, a credential-derived base URL takes precedence.
    pub default_base_url: Option<&'static str>,
    /// Send Qwen/OpenAI-compatible thinking toggles (`enable_thinking` and
    /// `chat_template_kwargs.enable_thinking`) to non-official endpoints.
    pub thinking_control: bool,
    /// Send DeepSeek's thinking toggle (`thinking: {type: enabled|disabled}`)
    /// and optional `reasoning_effort` level instead of the Qwen-style fields.
    pub deepseek_thinking: bool,
}

impl Default for CompatOptions {
    fn default() -> Self {
        Self {
            kind: "openai",
            headers: Vec::new(),
            stream_usage: false,
            require_api_key: false,
            dynamic_headers: DynamicHeaders::None,
            default_base_url: None,
            thinking_control: false,
            deepseek_thinking: false,
        }
    }
}

/// Adapter for OpenAI-compatible `/chat/completions` endpoints.
pub struct OpenAiProvider {
    name: String,
    model: String,
    base_url: String,
    max_tokens: u32,
    timeout: Duration,
    thinking: bool,
    thinking_control: bool,
    deepseek_thinking: bool,
    /// Validated `low`/`high`/`max` effort, when the endpoint set one.
    thinking_effort: Option<&'static str>,
    client: reqwest::Client,
    kind: &'static str,
    headers: Vec<(&'static str, String)>,
    stream_usage: bool,
    require_api_key: bool,
    dynamic_headers: DynamicHeaders,
    default_base_url: Option<&'static str>,
    auth: AuthManager,
    auth_provider: Option<String>,
    api_key_env: Option<String>,
}

impl OpenAiProvider {
    pub fn new(endpoint: &EndpointConfig) -> Result<Self> {
        Self::with_options(endpoint, CompatOptions::default())
    }

    pub(crate) fn with_options(endpoint: &EndpointConfig, options: CompatOptions) -> Result<Self> {
        Self::with_options_and_auth(endpoint, options, AuthManager::from_env())
    }

    pub(crate) fn with_options_and_auth(
        endpoint: &EndpointConfig,
        options: CompatOptions,
        auth: AuthManager,
    ) -> Result<Self> {
        let timeout = endpoint.timeout();
        let client = http::client(timeout)?;
        let base_url = endpoint.base_url.trim_end_matches('/').to_string();
        let official_openai = base_url.to_ascii_lowercase().contains("api.openai.com");
        Ok(Self {
            name: endpoint.name.clone(),
            model: endpoint.model.clone(),
            base_url,
            max_tokens: endpoint.max_tokens,
            timeout,
            thinking: endpoint.thinking,
            thinking_control: options.thinking_control && !official_openai,
            deepseek_thinking: options.deepseek_thinking,
            thinking_effort: endpoint.thinking_effort()?,
            client,
            kind: options.kind,
            headers: options.headers,
            stream_usage: options.stream_usage,
            require_api_key: options.require_api_key,
            dynamic_headers: options.dynamic_headers,
            default_base_url: options.default_base_url,
            auth,
            auth_provider: endpoint.provider.auth_provider_id().map(str::to_string),
            api_key_env: endpoint.api_key_env.clone(),
        })
    }

    pub(crate) fn kind(&self) -> &'static str {
        self.kind
    }

    pub(crate) fn name(&self) -> &str {
        &self.name
    }

    pub(crate) fn model(&self) -> &str {
        &self.model
    }

    async fn resolve_auth(&self) -> Result<Option<ResolvedAuth>> {
        match &self.auth_provider {
            Some(provider) => {
                self.auth
                    .resolve(provider, self.api_key_env.as_deref())
                    .await
            }
            None => Ok(None),
        }
    }

    fn resolved_base_url(&self, auth: Option<&ResolvedAuth>) -> String {
        let endpoint_is_default = self.base_url.is_empty()
            || self
                .default_base_url
                .is_some_and(|default| self.base_url == default);
        let base_url = if endpoint_is_default {
            auth.and_then(|auth| auth.base_url.as_deref())
                .or(self.default_base_url)
                .unwrap_or(&self.base_url)
        } else {
            &self.base_url
        };
        base_url.trim_end_matches('/').to_string()
    }

    fn missing_key_error(&self) -> HiloError {
        let provider = self.auth_provider.as_deref().unwrap_or(self.kind);
        HiloError::Provider(format!(
            "{} endpoint '{}' has no API key; run `hilo auth login {}` or set an environment \
             variable (or api_key_env)",
            self.kind, self.name, provider
        ))
    }

    fn body(&self, request: &ChatRequest, stream: bool) -> Value {
        let messages: Vec<Value> = if self.deepseek_thinking {
            request.messages.iter().map(message_to_deepseek).collect()
        } else {
            request.messages.iter().map(message_to_openai).collect()
        };
        let max_tokens = request.max_tokens.unwrap_or(self.max_tokens);
        let mut body = json!({
            "model": self.model,
            "messages": messages,
            "stream": stream,
            "max_tokens": max_tokens,
        });

        if !request.tools.is_empty() {
            body["tools"] = Value::Array(request.tools.iter().map(tool_to_openai).collect());
        }
        if let Some(temperature) = request.temperature {
            body["temperature"] = json!(temperature);
        }
        // Optional fields are opt-in: some OpenAI-compatible servers reject
        // unknown request fields. Qwen-style servers accept these toggles;
        // official OpenAI endpoints are excluded when building the provider.
        if self.deepseek_thinking {
            // DeepSeek: `thinking: {type: enabled|disabled}` toggles reasoning
            // and `reasoning_effort` selects the level (low/high/max).
            body["thinking"] = json!({
                "type": if self.thinking { "enabled" } else { "disabled" },
            });
            if let Some(effort) = self.thinking_effort {
                body["reasoning_effort"] = json!(effort);
            }
        } else if self.thinking_control {
            body["enable_thinking"] = json!(self.thinking);
            body["chat_template_kwargs"] = json!({
                "enable_thinking": self.thinking,
            });
        }
        // Optional fields are opt-in: some OpenAI-compatible servers reject
        // unknown request fields.
        if stream && self.stream_usage {
            body["stream_options"] = json!({ "include_usage": true });
        }
        body
    }

    async fn send(&self, request: &ChatRequest, stream: bool) -> Result<reqwest::Response> {
        let auth = self.resolve_auth().await?;
        if self.require_api_key && auth.is_none() {
            return Err(self.missing_key_error());
        }

        let base_url = self.resolved_base_url(auth.as_ref());
        let url = format!("{base_url}/chat/completions");
        let mut builder = self.client.post(&url).json(&self.body(request, stream));
        if !stream {
            builder = builder.timeout(self.timeout);
        }
        if let Some(auth) = &auth {
            builder = builder.bearer_auth(&auth.token);
        }
        for (name, value) in &self.headers {
            builder = builder.header(*name, value);
        }
        if self.dynamic_headers == DynamicHeaders::Copilot {
            builder = builder
                .header("X-Initiator", copilot_initiator(&request.messages))
                .header("Openai-Intent", "conversation-edits")
                .header("X-GitHub-Api-Version", "2026-06-01");
        }

        let started = Instant::now();
        if crate::trace::enabled() {
            crate::trace::event(
                "http.request",
                json!({
                    "provider": self.kind,
                    "endpoint": self.name,
                    "model": self.model,
                    "stream": stream,
                    "max_tokens": request.max_tokens.unwrap_or(self.max_tokens),
                    "messages": request.messages.len(),
                    "tools": request.tools.len(),
                }),
            );
        }
        let send_result = if stream {
            http::send_stream_request(builder, self.timeout).await
        } else {
            builder.send().await.map_err(HiloError::from)
        };
        let response = match send_result {
            Ok(response) => response,
            Err(error) => {
                if crate::trace::enabled() {
                    crate::trace::error(
                        "http.error",
                        json!({
                            "provider": self.kind,
                            "endpoint": self.name,
                            "model": self.model,
                            "stream": stream,
                            "elapsed_ms": started.elapsed().as_millis() as u64,
                            "error": error.to_string(),
                        }),
                    );
                }
                return Err(error);
            }
        };
        let response_elapsed_ms = started.elapsed().as_millis() as u64;
        let status = response.status().as_u16();
        if !response.status().is_success() {
            if crate::trace::enabled() {
                crate::trace::error(
                    "http.error",
                    json!({
                        "provider": self.kind,
                        "endpoint": self.name,
                        "model": self.model,
                        "stream": stream,
                        "status": status,
                        "elapsed_ms": started.elapsed().as_millis() as u64,
                    }),
                );
            }
            let body = http::read_error_body(response, self.timeout).await;
            return Err(HiloError::Provider(format!(
                "{} endpoint '{}' returned HTTP {status}: {}",
                self.kind,
                self.name,
                describe_error_body(&body)
            )));
        }
        if crate::trace::enabled() {
            crate::trace::event(
                "http.response",
                json!({
                    "provider": self.kind,
                    "endpoint": self.name,
                    "model": self.model,
                    "stream": stream,
                    "status": status,
                    "max_tokens": request.max_tokens.unwrap_or(self.max_tokens),
                    "messages": request.messages.len(),
                    "tools": request.tools.len(),
                    "elapsed_ms": response_elapsed_ms,
                }),
            );
        }
        Ok(response)
    }

    fn stream_error(&self, error: &Value) -> HiloError {
        HiloError::Provider(format!(
            "{} endpoint '{}' reported an error: {}",
            self.kind,
            self.name,
            describe_error(error)
        ))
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
        self.kind
    }

    fn default_max_tokens(&self) -> Option<u32> {
        Some(self.max_tokens)
    }

    async fn chat(&self, request: ChatRequest) -> Result<ChatResponse> {
        let response = self.send(&request, false).await?;
        let value: Value = response.json().await?;
        if let Some(error) = value.get("error").filter(|error| !error.is_null()) {
            return Err(self.stream_error(error));
        }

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
        let raw_usage = value.get("usage").filter(|value| !value.is_null());
        if crate::trace::enabled()
            && let Some(usage) = raw_usage
        {
            trace_usage(self.kind, &self.name, &self.model, usage, false);
        }
        let usage = raw_usage.map(usage_from).unwrap_or_default();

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
        let kind = self.kind;
        let endpoint_name = self.name.clone();
        let model = self.model.clone();
        let timeout = self.timeout;

        let stream: ProviderStream = Box::pin(async_stream::try_stream! {
            let mut buffer = String::new();
            let mut builders: Vec<ToolCallBuilder> = Vec::new();
            let mut finished = false;
            let mut finish_reason: Option<String> = None;
            let mut seen_choices = 0usize;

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
                    if data.is_empty() {
                        continue;
                    }
                    if data == "[DONE]" {
                        finished = true;
                        break;
                    }

                    let value: Value = serde_json::from_str(data)?;
                    if let Some(error) = value.get("error").filter(|error| !error.is_null()) {
                        let message = describe_error(error);
                        if crate::trace::enabled() {
                            crate::trace::error(
                                "provider.stream_error",
                                json!({
                                    "provider": kind,
                                    "endpoint": endpoint_name,
                                    "error": message,
                                }),
                            );
                        }
                        Err(HiloError::Provider(format!(
                            "{kind} endpoint '{endpoint_name}' reported an error: {message}"
                        )))?;
                    }
                    if let Some(usage) = value.get("usage").filter(|value| !value.is_null()) {
                        if crate::trace::enabled() {
                            trace_usage(kind, &endpoint_name, &model, usage, true);
                        }
                        yield StreamEvent::Usage(usage_from(usage));
                    }

                    let Some(choice) = value.get("choices").and_then(|c| c.get(0)) else {
                        continue;
                    };
                    seen_choices += 1;
                    if let Some(reason) = choice
                        .get("finish_reason")
                        .and_then(Value::as_str)
                        .filter(|reason| !reason.is_empty())
                    {
                        if crate::trace::enabled() && finish_reason.as_deref() != Some(reason) {
                            crate::trace::event(
                                "provider.finish_reason",
                                json!({
                                    "provider": kind,
                                    "endpoint": endpoint_name,
                                    "finish_reason": reason,
                                }),
                            );
                        }
                        finish_reason = Some(reason.to_string());
                    }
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

            if crate::trace::enabled() {
                crate::trace::event(
                    "provider.stream_end",
                    json!({
                        "provider": kind,
                        "endpoint": endpoint_name,
                        "model": model,
                        "saw_done": finished,
                        "finish_reason": finish_reason,
                        "choices": seen_choices,
                        "trailing_bytes": buffer.len(),
                    }),
                );
            }
            for call in build_tool_calls(builders) {
                yield StreamEvent::ToolCall(call);
            }
            yield StreamEvent::Done { finish_reason };
        });

        Ok(stream)
    }

    async fn list_models(&self) -> Result<Vec<String>> {
        let auth = self.resolve_auth().await?;
        if self.require_api_key && auth.is_none() {
            return Err(self.missing_key_error());
        }
        let base_url = self.resolved_base_url(auth.as_ref());
        let url = format!("{base_url}/models");
        let mut builder = self.client.get(&url).header("Accept", "application/json");
        builder = builder.timeout(self.timeout);
        if let Some(auth) = &auth {
            builder = builder.bearer_auth(&auth.token);
        }
        for (name, value) in &self.headers {
            builder = builder.header(*name, value);
        }
        if self.dynamic_headers == DynamicHeaders::Copilot {
            builder = builder
                .header("Openai-Intent", "conversation-edits")
                .header("X-GitHub-Api-Version", "2026-06-01");
        }
        let response = builder.send().await?;
        if !response.status().is_success() {
            let status = response.status().as_u16();
            let body = http::read_error_body(response, self.timeout).await;
            return Err(HiloError::Provider(format!(
                "{} endpoint '{}' returned HTTP {status} while listing models: {}",
                self.kind,
                self.name,
                describe_error_body(&body)
            )));
        }
        let value: Value = response.json().await?;
        Ok(parse_model_ids(
            &value,
            self.dynamic_headers == DynamicHeaders::Copilot,
        ))
    }
}

fn parse_model_ids(value: &Value, copilot: bool) -> Vec<String> {
    let Some(items) = value.get("data").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut ids = Vec::new();
    for item in items {
        let Some(id) = item.get("id").and_then(Value::as_str) else {
            continue;
        };
        if copilot {
            let tool_calls_disabled = item
                .get("capabilities")
                .and_then(|capabilities| capabilities.get("supports"))
                .and_then(|supports| supports.get("tool_calls"))
                .and_then(Value::as_bool)
                == Some(false);
            let policy_disabled = item
                .get("policy")
                .and_then(|policy| policy.get("state"))
                .and_then(Value::as_str)
                == Some("disabled");
            if tool_calls_disabled || policy_disabled {
                continue;
            }
        }
        if !ids.iter().any(|existing| existing == id) {
            ids.push(id.to_string());
        }
    }
    ids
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

/// Pull a useful message out of an error body. Gateways such as OpenRouter
/// return `{"error": {"message": "...", "code": ...}}`; plain servers return
/// text.
pub(crate) fn describe_error_body(body: &str) -> String {
    match serde_json::from_str::<Value>(body) {
        Ok(value) => match value.get("error").filter(|error| !error.is_null()) {
            Some(error) => describe_error(error),
            None => body.to_string(),
        },
        Err(_) => body.to_string(),
    }
}

pub(crate) fn describe_error(error: &Value) -> String {
    if let Some(message) = error.get("message").and_then(Value::as_str) {
        return match error.get("code").filter(|code| !code.is_null()) {
            Some(code) => {
                let code = code
                    .as_str()
                    .map(str::to_string)
                    .unwrap_or_else(|| code.to_string());
                format!("{message} (code {code})")
            }
            None => message.to_string(),
        };
    }
    match error {
        Value::String(message) => message.clone(),
        other => other.to_string(),
    }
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

/// Trace raw usage counters without storing the provider payload. Reasoning
/// token counts are important when a reasoning model exhausts its budget.
fn trace_usage(provider: &str, endpoint: &str, model: &str, usage: &Value, stream: bool) {
    let u64_at = |pointer: &str| usage.pointer(pointer).and_then(Value::as_u64);
    crate::trace::event(
        "provider.usage",
        json!({
            "provider": provider,
            "endpoint": endpoint,
            "model": model,
            "stream": stream,
            "input_tokens": u64_at("/prompt_tokens").or_else(|| u64_at("/input_tokens")),
            "output_tokens": u64_at("/completion_tokens").or_else(|| u64_at("/output_tokens")),
            "reasoning_tokens": u64_at("/completion_tokens_details/reasoning_tokens")
                .or_else(|| u64_at("/output_tokens_details/reasoning_tokens")),
            "cached_tokens": u64_at("/prompt_tokens_details/cached_tokens")
                .or_else(|| u64_at("/input_tokens_details/cached_tokens")),
        }),
    );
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

/// Same as [`message_to_openai`], but also replays the assistant message's
/// `reasoning` as `reasoning_content`. DeepSeek requires this on every
/// assistant turn when `tools` is present, otherwise it returns HTTP 400.
/// Other providers never receive the field.
fn message_to_deepseek(message: &Message) -> Value {
    let mut value = message_to_openai(message);
    if message.role == Role::Assistant && !message.reasoning.is_empty() {
        value["reasoning_content"] = json!(message.reasoning);
    }
    value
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

    #[test]
    fn body_uses_per_request_max_tokens_override() {
        let endpoint = EndpointConfig {
            name: "test".to_string(),
            provider: crate::config::ProviderKind::OpenAi,
            base_url: "http://localhost:1234".to_string(),
            model: "test-model".to_string(),
            api_key_env: None,
            timeout_secs: 5,
            max_tokens: 4096,
            thinking: false,
            thinking_effort: None,
            context_window: None,
            input_cost_per_million: None,
            output_cost_per_million: None,
        };
        let provider = OpenAiProvider::new(&endpoint).unwrap();

        let default_req = ChatRequest {
            messages: vec![Message::user("hi")],
            ..ChatRequest::default()
        };
        assert_eq!(
            provider.body(&default_req, false)["max_tokens"],
            json!(4096),
            "without an override the endpoint default is used"
        );

        let override_req = ChatRequest {
            messages: vec![Message::user("hi")],
            max_tokens: Some(8192),
            ..ChatRequest::default()
        };
        assert_eq!(
            provider.body(&override_req, false)["max_tokens"],
            json!(8192),
            "a per-request budget wins over the endpoint default"
        );
    }
}

#[cfg(test)]
mod deepseek_tests {
    use super::*;
    use crate::config::{EndpointConfig, ProviderKind};

    fn provider(thinking: bool, effort: Option<&str>) -> OpenAiProvider {
        let endpoint = EndpointConfig {
            name: "deepseek".to_string(),
            provider: ProviderKind::DeepSeek,
            base_url: "https://api.deepseek.com/v1".to_string(),
            model: "deepseek-flash".to_string(),
            api_key_env: None,
            timeout_secs: 30,
            max_tokens: 8192,
            thinking,
            thinking_effort: effort.map(str::to_string),
            context_window: None,
            input_cost_per_million: None,
            output_cost_per_million: None,
        };
        OpenAiProvider::with_options_and_auth(
            &endpoint,
            CompatOptions {
                kind: "deepseek",
                stream_usage: true,
                deepseek_thinking: true,
                require_api_key: true,
                ..CompatOptions::default()
            },
            AuthManager::from_env(),
        )
        .unwrap()
    }

    #[test]
    fn deepseek_body_sends_thinking_toggle_and_effort() {
        let request = ChatRequest {
            messages: vec![Message::user("hi")],
            ..ChatRequest::default()
        };
        let body = provider(true, Some("max")).body(&request, false);
        assert_eq!(body["thinking"]["type"], json!("enabled"));
        assert_eq!(body["reasoning_effort"], json!("max"));
        assert!(body.get("enable_thinking").is_none());

        let off = provider(false, None).body(&request, false);
        assert_eq!(off["thinking"]["type"], json!("disabled"));
        assert!(off.get("reasoning_effort").is_none());
    }

    #[test]
    fn deepseek_replays_reasoning_content_on_assistant_turns() {
        let request = ChatRequest {
            messages: vec![
                Message::user("hi"),
                Message::assistant_with_tools("", Vec::new()).with_reasoning("because"),
                Message::user("again"),
            ],
            ..ChatRequest::default()
        };
        let body = provider(true, None).body(&request, false);
        assert_eq!(body["messages"][1]["reasoning_content"], json!("because"));

        // Other providers never receive the non-standard field.
        let qwen = OpenAiProvider::new(&EndpointConfig {
            name: "qwen".to_string(),
            provider: ProviderKind::OpenAi,
            base_url: "http://localhost:8000/v1".to_string(),
            model: "qwen".to_string(),
            api_key_env: None,
            timeout_secs: 30,
            max_tokens: 4096,
            thinking: false,
            thinking_effort: None,
            context_window: None,
            input_cost_per_million: None,
            output_cost_per_million: None,
        })
        .unwrap();
        let body = qwen.body(&request, false);
        assert!(body["messages"][1].get("reasoning_content").is_none());
    }
}
