//! Adapter for [OpenRouter](https://openrouter.ai) endpoints.
//!
//! OpenRouter exposes an OpenAI-compatible `/chat/completions` API, so the
//! wire format lives in [`OpenAiProvider`]. This adapter only wires in what
//! makes OpenRouter different:
//!
//! - a default base URL (`https://openrouter.ai/api/v1`) and an explicit
//!   error when no API key is configured;
//! - the optional `X-Title` app-attribution header;
//! - `stream_options.include_usage` so streamed responses report tokens;
//! - clear messages from its `{"error": ...}` bodies (handled by the shared
//!   adapter for every OpenAI-compatible endpoint).

use async_trait::async_trait;

use crate::auth::AuthManager;
use crate::config::EndpointConfig;
use crate::error::Result;

use super::openai::{CompatOptions, DynamicHeaders, OpenAiProvider};
use super::types::{ChatRequest, ChatResponse, Provider, ProviderStream};

/// OpenRouter's public API root.
pub const DEFAULT_BASE_URL: &str = "https://openrouter.ai/api/v1";

/// Adapter for OpenRouter's OpenAI-compatible API.
pub struct OpenRouterProvider {
    inner: OpenAiProvider,
}

impl OpenRouterProvider {
    pub fn new(endpoint: &EndpointConfig) -> Result<Self> {
        Self::with_auth(endpoint, AuthManager::from_env())
    }

    pub(crate) fn with_auth(endpoint: &EndpointConfig, auth: AuthManager) -> Result<Self> {
        let mut endpoint = endpoint.clone();
        if endpoint.base_url.trim().is_empty() {
            endpoint.base_url = DEFAULT_BASE_URL.to_string();
        }

        let inner = OpenAiProvider::with_options_and_auth(
            &endpoint,
            CompatOptions {
                kind: "openrouter",
                headers: vec![("X-Title", "Hilo".to_string())],
                stream_usage: true,
                require_api_key: true,
                dynamic_headers: DynamicHeaders::None,
                default_base_url: None,
                thinking_control: false,
                deepseek_thinking: false,
            },
            auth,
        )?;
        Ok(Self { inner })
    }
}

#[async_trait]
impl Provider for OpenRouterProvider {
    fn name(&self) -> &str {
        self.inner.name()
    }

    fn model(&self) -> &str {
        self.inner.model()
    }

    fn kind(&self) -> &'static str {
        self.inner.kind()
    }

    fn default_max_tokens(&self) -> Option<u32> {
        self.inner.default_max_tokens()
    }

    async fn chat(&self, request: ChatRequest) -> Result<ChatResponse> {
        self.inner.chat(request).await
    }

    async fn stream_chat(&self, request: ChatRequest) -> Result<ProviderStream> {
        self.inner.stream_chat(request).await
    }

    async fn list_models(&self) -> Result<Vec<String>> {
        self.inner.list_models().await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::ProviderKind;
    use crate::error::HiloError;
    use crate::provider::types::{Message, StreamEvent};
    use futures_util::StreamExt;
    use serde_json::json;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    fn endpoint(base_url: String, api_key_env: Option<&str>) -> EndpointConfig {
        EndpointConfig {
            name: "router".to_string(),
            provider: ProviderKind::OpenRouter,
            base_url,
            model: "anthropic/claude-sonnet-4".to_string(),
            api_key_env: api_key_env.map(str::to_string),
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

    /// Serve one HTTP response and return the raw request text.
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
        (format!("http://{addr}/v1"), handle)
    }

    #[tokio::test]
    async fn sends_auth_and_parses_chat_responses() {
        let body = json!({
            "choices": [{
                "message": {
                    "content": "done",
                    "reasoning": "weighing options",
                    "tool_calls": [{
                        "id": "call_1",
                        "type": "function",
                        "function": { "name": "read", "arguments": "{\"path\":\"a.txt\"}" }
                    }]
                },
                "finish_reason": "tool_calls"
            }],
            "usage": { "prompt_tokens": 10, "completion_tokens": 5 }
        })
        .to_string();
        let (base_url, server) = serve_once(http_response("application/json", &body)).await;
        let endpoint = endpoint(base_url, Some("PATH"));
        let provider = crate::provider::build_provider(&endpoint).unwrap();
        assert_eq!(provider.kind(), "openrouter");
        assert_eq!(provider.name(), "router");
        assert_eq!(provider.model(), "anthropic/claude-sonnet-4");

        let response = provider
            .chat(ChatRequest {
                messages: vec![Message::user("hi")],
                ..ChatRequest::default()
            })
            .await
            .unwrap();

        assert_eq!(response.content, "done");
        assert_eq!(response.reasoning, "weighing options");
        assert_eq!(response.tool_calls.len(), 1);
        assert_eq!(response.tool_calls[0].arguments["path"], "a.txt");
        assert_eq!(response.usage.input_tokens, Some(10));
        assert_eq!(response.usage.output_tokens, Some(5));

        let request = server.await.unwrap();
        let lower = request.to_ascii_lowercase();
        assert!(lower.contains("authorization: bearer "));
        assert!(lower.contains("x-title: hilo"));
        assert!(request.contains("anthropic/claude-sonnet-4"));
    }

    #[tokio::test]
    async fn streaming_requests_usage_and_emits_reasoning() {
        let body = concat!(
            "data: {\"choices\":[{\"delta\":{\"reasoning\":\"plan\"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\"hello\"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_1\",\"function\":{\"name\":\"read\",\"arguments\":\"{\\\"path\\\":\"}}]}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"\\\"a.txt\\\"}\"}}]}}]}\n\n",
            "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":3,\"completion_tokens\":4}}\n\n",
            "data: [DONE]\n\n"
        );
        let (base_url, server) = serve_once(http_response("text/event-stream", body)).await;
        let provider = OpenRouterProvider::new(&endpoint(base_url, Some("PATH"))).unwrap();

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

        assert!(matches!(&events[0], StreamEvent::Reasoning(text) if text == "plan"));
        assert!(matches!(&events[1], StreamEvent::Text(text) if text == "hello"));
        let call = events
            .iter()
            .find_map(|event| match event {
                StreamEvent::ToolCall(call) => Some(call),
                _ => None,
            })
            .expect("assembled tool call");
        assert_eq!(call.name, "read");
        assert_eq!(call.arguments["path"], "a.txt");
        assert!(events.iter().any(
            |event| matches!(event, StreamEvent::Usage(usage) if usage.input_tokens == Some(3))
        ));

        let request = server.await.unwrap();
        assert!(request.contains("\"stream_options\":{\"include_usage\":true}"));
        assert!(request.contains("\"stream\":true"));
    }

    #[tokio::test]
    async fn surfaces_openrouter_error_messages() {
        let body = json!({
            "error": { "message": "No auth credentials found", "code": 401 }
        })
        .to_string();
        let response = format!(
            "HTTP/1.1 401 Unauthorized\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        );
        let (base_url, server) = serve_once(response).await;
        let provider = OpenRouterProvider::new(&endpoint(base_url, Some("PATH"))).unwrap();

        let error = provider
            .chat(ChatRequest {
                messages: vec![Message::user("hi")],
                ..ChatRequest::default()
            })
            .await
            .unwrap_err();
        let HiloError::Provider(message) = error else {
            panic!("expected a provider error, got {error:?}");
        };
        assert!(message.contains("openrouter endpoint 'router' returned HTTP 401"));
        assert!(message.contains("No auth credentials found (code 401)"));
        server.await.unwrap();
    }

    #[tokio::test]
    async fn streaming_error_events_fail_the_stream() {
        let body = "data: {\"error\":{\"message\":\"upstream overloaded\",\"code\":502}}\n\n";
        let (base_url, server) = serve_once(http_response("text/event-stream", body)).await;
        let provider = OpenRouterProvider::new(&endpoint(base_url, Some("PATH"))).unwrap();

        let mut stream = provider
            .stream_chat(ChatRequest {
                messages: vec![Message::user("hi")],
                ..ChatRequest::default()
            })
            .await
            .unwrap();
        let error = stream.next().await.unwrap().unwrap_err();
        assert!(error.to_string().contains("upstream overloaded"));
        server.await.unwrap();
    }

    #[tokio::test]
    async fn missing_api_key_is_reported_before_any_request() {
        let provider = OpenRouterProvider::new(&endpoint(
            "http://127.0.0.1:9/v1".to_string(),
            Some("HILO_TEST_UNSET_OPENROUTER_KEY"),
        ))
        .unwrap();
        let error = provider
            .chat(ChatRequest {
                messages: vec![Message::user("hi")],
                ..ChatRequest::default()
            })
            .await
            .unwrap_err();
        assert!(error.to_string().contains("has no API key"));
    }
}
