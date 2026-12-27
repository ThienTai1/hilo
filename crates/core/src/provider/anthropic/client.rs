//! Request construction, auth header application, and HTTP transport.

use serde_json::{Value, json};

use crate::auth::ResolvedAuth;
use crate::error::{HiloError, Result};

use super::super::http;
use super::super::openai::{copilot_initiator, describe_error_body};
use super::super::types::ChatRequest;
use super::protocol::{convert_messages, tool_to_anthropic};
use super::{ANTHROPIC_VERSION, AnthropicProvider, CLAUDE_CODE_SYSTEM, CLAUDE_CODE_VERSION};

impl AnthropicProvider {
    fn messages_url(&self, base_url: &str) -> String {
        if base_url.ends_with("/v1") {
            format!("{base_url}/messages")
        } else {
            format!("{base_url}/v1/messages")
        }
    }

    pub(super) fn models_url(&self, base_url: &str) -> String {
        if base_url.ends_with("/v1") {
            format!("{base_url}/models")
        } else {
            format!("{base_url}/v1/models")
        }
    }

    pub(super) fn resolved_base_url(&self, auth: &ResolvedAuth) -> String {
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

    pub(super) async fn resolve_auth(&self) -> Result<ResolvedAuth> {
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

    pub(super) fn apply_auth(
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
            let initiator = copilot_initiator(&request.messages);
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

    pub(super) async fn send(
        &self,
        request: &ChatRequest,
        stream: bool,
    ) -> Result<(reqwest::Response, bool)> {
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
