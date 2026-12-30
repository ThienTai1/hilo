//! Shared HTTP test server and endpoint helpers.

use crate::config::EndpointConfig;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

pub(super) fn endpoint(base_url: String, api_key_env: Option<&str>) -> EndpointConfig {
    EndpointConfig {
        name: "claude".to_string(),

        provider: crate::config::ProviderKind::Anthropic,

        base_url,

        model: "claude-sonnet-4-5".to_string(),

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

pub(super) fn http_response(content_type: &str, body: &str) -> String {
    format!(
        "HTTP/1.1 200 OK\r\ncontent-type: {content_type}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    )
}

pub(super) async fn serve_once(response: String) -> (String, tokio::task::JoinHandle<String>) {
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
