//! Shared HTTP timeout helpers for provider adapters.
//!
//! Streaming responses are long-lived, so a single total request timeout is
//! wrong for them: a slow model can stream for several minutes, while a dead
//! connection should fail quickly. Non-streaming requests keep a total timeout;
//! streaming requests bound the initial response headers and then enforce an
//! idle timeout between chunks.

use std::time::Duration;

use futures_util::{Stream, StreamExt};

use crate::error::{HiloError, Result};

/// Build a reqwest client with only a connect timeout. Request and stream
/// timeouts are applied explicitly by the adapter.
pub(crate) fn client(timeout: Duration) -> Result<reqwest::Client> {
    Ok(reqwest::Client::builder()
        .connect_timeout(timeout)
        .build()?)
}

pub(crate) fn request_timeout(timeout: Duration) -> HiloError {
    HiloError::Provider(format!(
        "provider request timed out after {} seconds",
        timeout.as_secs()
    ))
}

pub(crate) fn stream_idle_timeout(timeout: Duration) -> HiloError {
    HiloError::Provider(format!(
        "provider stream idle for {} seconds",
        timeout.as_secs()
    ))
}

/// Send a streaming request, bounding only the wait for response headers.
pub(crate) async fn send_stream_request(
    builder: reqwest::RequestBuilder,
    timeout: Duration,
) -> Result<reqwest::Response> {
    match tokio::time::timeout(timeout, builder.send()).await {
        Ok(result) => Ok(result?),
        Err(_) => Err(request_timeout(timeout)),
    }
}

/// Read an error response body without letting a broken server hang the turn.
pub(crate) async fn read_error_body(response: reqwest::Response, timeout: Duration) -> String {
    match tokio::time::timeout(timeout, response.text()).await {
        Ok(Ok(body)) => body,
        _ => String::new(),
    }
}

/// Wait for the next stream chunk with an idle timeout applied per chunk.
pub(crate) async fn next_chunk<S>(stream: &mut S, timeout: Duration) -> Result<Option<Vec<u8>>>
where
    S: Stream<Item = reqwest::Result<bytes::Bytes>> + Unpin,
{
    match tokio::time::timeout(timeout, stream.next()).await {
        Ok(Some(Ok(chunk))) => Ok(Some(chunk.to_vec())),
        Ok(Some(Err(error))) => Err(error.into()),
        Ok(None) => Ok(None),
        Err(_) => Err(stream_idle_timeout(timeout)),
    }
}
