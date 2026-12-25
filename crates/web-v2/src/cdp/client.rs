//! Chrome DevTools Protocol client.
//!
//! A deliberately small, sequential CDP client: one command is in flight at a
//! time (write, then read frames until the matching response id arrives). This
//! matches how [`crate::engine::CdpBrowser`] drives a page and keeps the
//! transport simple. Chrome may interleave ping frames; those are answered
//! inline. Page-load waiting is done by polling `document.readyState` rather
//! than subscribing to `Page.loadEventFired` events, so no event demultiplexer
//! is needed.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::net::TcpStream;
use tokio::sync::Mutex;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

use crate::error::{Result, WebError};

type WsStream = WebSocketStream<MaybeTlsStream<TcpStream>>;

/// Connects to a CDP WebSocket endpoint and issues commands, awaiting each
/// response by id. Not for concurrent use; `CdpBrowser` drives it sequentially.
pub struct CdpClient {
    ws: Mutex<WsStream>,
    next_id: AtomicU64,
    timeout: Duration,
}

impl CdpClient {
    /// Connect to `ws_url` (for example a `ws://127.0.0.1:<port>/devtools/...`
    /// browser endpoint).
    pub async fn connect(ws_url: &str, timeout: Duration) -> Result<Self> {
        let connect = tokio_tungstenite::connect_async(ws_url);
        let (ws, _response) = tokio::time::timeout(timeout, connect)
            .await
            .map_err(|_| WebError::Connection("timed out connecting to the CDP endpoint".into()))?
            .map_err(|e| WebError::Connection(format!("cannot connect to {ws_url}: {e}")))?;
        Ok(Self {
            ws: Mutex::new(ws),
            next_id: AtomicU64::new(1),
            timeout,
        })
    }

    /// Send a CDP command and await its response. `session_id` routes the
    /// command to an attached flat target.
    pub async fn send(
        &self,
        method: &str,
        params: Value,
        session_id: Option<&str>,
    ) -> Result<Value> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let mut command = json!({
            "id": id,
            "method": method,
            "params": params,
        });
        if let Some(session_id) = session_id {
            command["sessionId"] = json!(session_id);
        }

        let mut ws = self.ws.lock().await;
        ws.send(Message::Text(command.to_string().into()))
            .await
            .map_err(|e| WebError::Connection(format!("CDP write failed: {e}")))?;

        let deadline = tokio::time::Instant::now() + self.timeout;
        loop {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                return Err(WebError::Timeout(self.timeout.as_secs()));
            }
            let message = match tokio::time::timeout(remaining, ws.next()).await {
                Ok(Some(Ok(message))) => message,
                Ok(Some(Err(e))) => {
                    return Err(WebError::Connection(format!("CDP read failed: {e}")));
                }
                Ok(None) => {
                    return Err(WebError::Connection("CDP connection closed by peer".into()));
                }
                Err(_) => return Err(WebError::Timeout(self.timeout.as_secs())),
            };
            match message {
                Message::Text(text) => {
                    let value: Value = serde_json::from_str(text.as_str()).map_err(|e| {
                        WebError::Protocol(format!("invalid JSON from CDP endpoint: {e}"))
                    })?;
                    if value.get("id").and_then(Value::as_u64) == Some(id) {
                        if let Some(error) = value.get("error") {
                            let message = error
                                .get("message")
                                .and_then(Value::as_str)
                                .unwrap_or("unknown CDP error");
                            return Err(WebError::Protocol(message.to_string()));
                        }
                        return Ok(value.get("result").cloned().unwrap_or(Value::Null));
                    }
                    // A different id or an event: keep reading.
                }
                Message::Ping(payload) => {
                    let _ = ws.send(Message::Pong(payload)).await;
                }
                Message::Pong(_) | Message::Close(_) | Message::Binary(_) | Message::Frame(_) => {}
            }
        }
    }

    /// Send a CDP close frame and release the socket.
    pub async fn close(&self) {
        let mut ws = self.ws.lock().await;
        let _ = ws.close(None).await;
    }
}
