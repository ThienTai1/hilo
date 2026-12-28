//! Anthropic adapter tests for API-key, OAuth, streaming, and Copilot auth.

mod support;

use super::super::types::{ChatRequest, Message, Provider, StreamEvent, ToolCall, ToolDefinition};
use super::{AnthropicProvider, CLAUDE_CODE_SYSTEM};
use crate::auth::{AuthManager, AuthStore};
use futures_util::StreamExt;
use serde_json::{Value, json};
use support::{endpoint, http_response, serve_once};

/// Parse the JSON body from a raw HTTP request captured by the test server.
/// Assertions on parsed values stay independent of object key order, which
/// can change when workspace features enable `serde_json/preserve_order`.
fn request_json(request: &str) -> Value {
    let (_, body) = request
        .split_once("\r\n\r\n")
        .expect("captured request has a header/body separator");
    serde_json::from_str(body).expect("captured request body is JSON")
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

    let body = request_json(&request);
    let system = body["system"].as_array().expect("system is an array");
    assert_eq!(system.len(), 1);
    assert_eq!(system[0]["type"], "text");
    assert_eq!(system[0]["text"], "be brief");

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
        AnthropicProvider::with_auth(&endpoint(base_url, None), AuthManager::new(store)).unwrap();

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

    let body = request_json(&request);
    let system = body["system"].as_array().expect("system is an array");
    assert_eq!(system.len(), 2, "{request}");
    assert_eq!(system[0]["type"], "text");
    assert_eq!(system[0]["text"], CLAUDE_CODE_SYSTEM);
    assert_eq!(system[1]["type"], "text");
    assert_eq!(system[1]["text"], "be brief");

    assert!(request.contains("\"name\":\"Read\""), "{request}");

    assert!(request.contains("\"tool_use_id\":\"call_0\""), "{request}");

    assert_eq!(body["thinking"]["type"], "enabled");
    assert_eq!(body["thinking"]["budget_tokens"], 1024);
    assert!(body.get("temperature").is_none());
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
        AnthropicProvider::with_auth(&endpoint(base_url, None), AuthManager::new(store)).unwrap();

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
