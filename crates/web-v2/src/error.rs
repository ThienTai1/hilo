//! Crate-local error type. `hilo-web-v2` has no dependency on `hilo-core`, so
//! it does not use `HiloError`; the caller (Hilo core) maps these into tool
//! outcomes or `HiloError` at the boundary.

use thiserror::Error;

#[derive(Debug, Error)]
pub enum WebError {
    #[error("invalid URL '{0}': {1}")]
    InvalidUrl(String, String),

    #[error("URL '{0}' is blocked: {1}")]
    BlockedUrl(String, String),

    #[error(
        "could not find a Chrome/Chromium executable; set web_v2.chrome_path or install Chrome"
    )]
    ChromeNotFound,

    #[error("browser process error: {0}")]
    Browser(String),

    #[error("CDP connection error: {0}")]
    Connection(String),

    #[error("CDP protocol error: {0}")]
    Protocol(String),

    #[error("navigation failed: {0}")]
    Navigation(String),

    #[error("JavaScript evaluation failed: {0}")]
    Evaluation(String),

    #[error("unsupported browser operation: {0}")]
    Unsupported(String),

    #[error("operation timed out after {0}s")]
    Timeout(u64),

    #[error("the page did not settle in time")]
    PageNotSettled,

    #[error(transparent)]
    Io(#[from] std::io::Error),

    #[error(transparent)]
    Json(#[from] serde_json::Error),

    #[error(transparent)]
    UrlParse(#[from] url::ParseError),

    #[error(transparent)]
    WebSocket(#[from] tokio_tungstenite::tungstenite::Error),
}

pub type Result<T> = std::result::Result<T, WebError>;
