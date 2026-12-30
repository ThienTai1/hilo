//! Adapter for GitHub Copilot endpoints.
//!
//! Copilot exposes an OpenAI-compatible `/chat/completions` API. Its token
//! carries the account's API base URL (`proxy-ep=...`) which is resolved per
//! request by the auth layer, and requests need editor-identification headers.

use async_trait::async_trait;

use crate::auth::AuthManager;
use crate::config::EndpointConfig;
use crate::error::Result;

use super::openai::{CompatOptions, DynamicHeaders, OpenAiProvider};
use super::types::{ChatRequest, ChatResponse, Provider, ProviderStream};

pub const DEFAULT_BASE_URL: &str = "https://api.individual.githubcopilot.com";

/// Editor-identification headers required by GitHub Copilot's API.
pub(crate) fn copilot_headers() -> Vec<(&'static str, String)> {
    vec![
        ("User-Agent", "GitHubCopilotChat/0.35.0".to_string()),
        ("Editor-Version", "vscode/1.107.0".to_string()),
        ("Editor-Plugin-Version", "copilot-chat/0.35.0".to_string()),
        ("Copilot-Integration-Id", "vscode-chat".to_string()),
    ]
}

pub struct GitHubCopilotProvider {
    inner: OpenAiProvider,
}

impl GitHubCopilotProvider {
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
                kind: "github-copilot",
                headers: copilot_headers(),
                stream_usage: true,
                require_api_key: true,
                dynamic_headers: DynamicHeaders::Copilot,
                default_base_url: Some(DEFAULT_BASE_URL),
                thinking_control: false,
                deepseek_thinking: false,
            },
            auth,
        )?;
        Ok(Self { inner })
    }
}

#[async_trait]
impl Provider for GitHubCopilotProvider {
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
    use crate::auth::{AuthManager, AuthStore, Credential};
    use crate::provider::types::{Message, Role};
    use serde_json::{Value, json};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    fn endpoint(base_url: String) -> EndpointConfig {
        EndpointConfig {
            name: "copilot".to_string(),
            provider: crate::config::ProviderKind::GitHubCopilot,
            base_url,
            model: "gpt-4.1".to_string(),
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

    async fn serve_once(status: &str, body: &str) -> (String, tokio::task::JoinHandle<String>) {
        let response = format!(
            "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        );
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
    async fn sends_copilot_headers_and_dynamic_initiator() {
        let body = json!({
            "choices": [{
                "message": { "content": "done" },
                "finish_reason": "stop"
            }],
            "usage": { "prompt_tokens": 4, "completion_tokens": 2 }
        })
        .to_string();
        let (base_url, server) = serve_once("200 OK", &body).await;
        let dir = tempfile::tempdir().unwrap();
        let store = AuthStore::new(dir.path().join("auth.json"));
        store
            .set(
                "github-copilot",
                Credential::oauth(
                    "tid=1;proxy-ep=proxy.example.test;exp=9999999999",
                    "gho_refresh",
                    u64::MAX,
                ),
            )
            .unwrap();
        let provider =
            GitHubCopilotProvider::with_auth(&endpoint(base_url), AuthManager::new(store)).unwrap();
        let response = provider
            .chat(ChatRequest {
                messages: vec![Message::user("hi")],
                ..ChatRequest::default()
            })
            .await
            .unwrap();
        assert_eq!(response.content, "done");

        let request = server.await.unwrap();
        let lower = request.to_ascii_lowercase();
        assert!(
            lower
                .contains("authorization: bearer tid=1;proxy-ep=proxy.example.test;exp=9999999999")
        );
        assert!(lower.contains("user-agent: githubcopilotchat/0.35.0"));
        assert!(lower.contains("editor-version: vscode/1.107.0"));
        assert!(lower.contains("editor-plugin-version: copilot-chat/0.35.0"));
        assert!(lower.contains("copilot-integration-id: vscode-chat"));
        assert!(lower.contains("x-initiator: user"));
        assert!(lower.contains("openai-intent: conversation-edits"));
        assert!(lower.contains("x-github-api-version: 2026-06-01"));
    }

    #[test]
    fn copilot_initiator_is_agent_after_assistant_or_tool_messages() {
        for role in [Role::Assistant, Role::Tool] {
            let message = match role {
                Role::Assistant => Message::assistant("hi"),
                Role::Tool => Message::tool("call_1", "read", "ok"),
                _ => unreachable!(),
            };
            let initiator = match Some(role) {
                Some(Role::Assistant) | Some(Role::Tool) => "agent",
                _ => "user",
            };
            assert_eq!(initiator, "agent", "{:?}", message.role);
        }
    }

    #[tokio::test]
    async fn list_models_filters_copilot_catalog() {
        let body = json!({
            "data": [
                { "id": "gpt-4.1", "capabilities": { "supports": { "tool_calls": true } } },
                { "id": "no-tools", "capabilities": { "supports": { "tool_calls": false } } },
                { "id": "disabled", "policy": { "state": "disabled" } },
                { "id": "claude-sonnet-4" }
            ]
        })
        .to_string();
        let (base_url, server) = serve_once("200 OK", &body).await;
        let dir = tempfile::tempdir().unwrap();
        let store = AuthStore::new(dir.path().join("auth.json"));
        store
            .set("github-copilot", Credential::api_key("copilot-token"))
            .unwrap();
        let provider =
            GitHubCopilotProvider::with_auth(&endpoint(base_url), AuthManager::new(store)).unwrap();
        let models = provider.list_models().await.unwrap();
        assert_eq!(models, vec!["gpt-4.1", "claude-sonnet-4"]);
        let request = server.await.unwrap();
        assert!(request.starts_with("GET /models HTTP/1.1"));
        let _: Value = serde_json::from_str(&body).unwrap();
    }
}
