//! Ollama provider unit and local HTTP tests.

use super::*;

#[test]
fn parses_tool_call_arguments_object() {
    let value = json!([{ "function": { "name": "read", "arguments": { "path": "Cargo.toml" } } }]);
    let calls = parse_tool_calls(Some(&value));
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].name, "read");
    assert_eq!(calls[0].arguments["path"], "Cargo.toml");
}

#[test]
fn parses_stringified_tool_arguments() {
    let value = json!([{ "function": { "name": "read", "arguments": "{\"path\":\"src\"}" } }]);
    let calls = parse_tool_calls(Some(&value));
    assert_eq!(calls[0].arguments["path"], "src");
}

#[test]
fn body_sends_explicit_think_flag_in_both_directions() {
    let mut disabled = endpoint("http://localhost:11434".to_string(), None);
    disabled.thinking = false;
    let provider = OllamaProvider::new(&disabled).unwrap();
    assert_eq!(
        provider.body(&ChatRequest::default(), true)["think"],
        json!(false)
    );

    let mut enabled = disabled;
    enabled.thinking = true;
    let provider = OllamaProvider::new(&enabled).unwrap();
    assert_eq!(
        provider.body(&ChatRequest::default(), true)["think"],
        json!(true)
    );
}

#[test]
fn separates_thinking_from_content() {
    let message = json!({
        "content": "the answer",
        "thinking": "let me reason",
    });
    let chunk = parse_message(&message);
    assert_eq!(chunk.reasoning, "let me reason");
    assert_eq!(chunk.content, "the answer");
}

#[test]
fn parses_context_window_from_model_info() {
    let value = json!({
        "model_info": {
            "general.architecture": "gemma4",
            "gemma4.context_length": 131072,
            "gemma4.embedding_length": 2048,
        }
    });
    assert_eq!(parse_context_window(&value), Some(131_072));

    let fallback = json!({
        "model_info": {
            "general.architecture": "llama",
            "llama.context_length": 8192,
        }
    });
    assert_eq!(parse_context_window(&fallback), Some(8_192));
    assert_eq!(parse_context_window(&json!({})), None);
}

#[test]
fn accepts_openai_style_reasoning_keys() {
    let message = json!({ "content": "", "reasoning_content": "step one" });
    assert_eq!(reasoning_from(&message), "step one");
}

fn endpoint(base_url: String, api_key_env: Option<&str>) -> EndpointConfig {
    EndpointConfig {
        name: "gpu".to_string(),
        provider: crate::config::ProviderKind::Ollama,
        base_url,
        model: "qwen2.5".to_string(),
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

/// Serve one HTTP response and return the base URL and raw request text.
async fn serve_once(response: String) -> (String, tokio::task::JoinHandle<String>) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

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
async fn remote_ollama_chat_uses_configured_url_and_bearer_token() {
    let body = json!({
        "message": {
            "content": "remote answer",
            "thinking": "remote reasoning",
            "tool_calls": [{
                "function": { "name": "read", "arguments": { "path": "a.txt" } }
            }]
        },
        "done_reason": "stop",
        "prompt_eval_count": 12,
        "eval_count": 4
    })
    .to_string();
    let (base_url, server) = serve_once(http_response("application/json", &body)).await;
    let endpoint = endpoint(base_url, Some("PATH"));
    let mut provider = OllamaProvider::new(&endpoint).unwrap();
    provider.api_key = Some("remote-secret".to_string());

    let response = provider
        .chat(ChatRequest {
            messages: vec![Message::user("hi")],
            ..ChatRequest::default()
        })
        .await
        .unwrap();

    assert_eq!(response.content, "remote answer");
    assert_eq!(response.reasoning, "remote reasoning");
    assert_eq!(response.tool_calls.len(), 1);
    assert_eq!(response.tool_calls[0].arguments["path"], "a.txt");
    assert_eq!(response.usage.input_tokens, Some(12));
    assert_eq!(response.usage.output_tokens, Some(4));

    let request = server.await.unwrap();
    let lower = request.to_ascii_lowercase();
    assert!(lower.starts_with("post /api/chat "), "{request}");
    assert!(lower.contains("authorization: bearer remote-secret"));
    assert!(request.contains("qwen2.5"));
}

#[tokio::test]
async fn remote_ollama_lists_models_and_reports_missing_key_env() {
    let body = json!({
        "models": [
            { "name": "qwen2.5" },
            { "name": "llama3.2:3b" }
        ]
    })
    .to_string();
    let (base_url, server) = serve_once(http_response("application/json", &body)).await;
    let provider = OllamaProvider::new(&endpoint(format!("{base_url}/"), None)).unwrap();
    let models = provider.list_models().await.unwrap();
    assert_eq!(models, vec!["qwen2.5", "llama3.2:3b"]);
    let request = server.await.unwrap();
    assert!(request.to_ascii_lowercase().starts_with("get /api/tags "));
    assert!(!request.to_ascii_lowercase().contains("authorization:"));

    let error = OllamaProvider::new(&endpoint(
        "http://192.168.1.50:11434".to_string(),
        Some("HILO_MISSING_OLLAMA_TOKEN"),
    ))
    .err()
    .expect("missing api_key_env must error");
    assert!(error.to_string().contains("HILO_MISSING_OLLAMA_TOKEN"));
}
