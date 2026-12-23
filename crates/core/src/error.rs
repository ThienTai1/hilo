use thiserror::Error;

/// Top-level error type shared across Hilo's components.
#[derive(Debug, Error)]
pub enum HiloError {
    #[error("configuration error: {0}")]
    Config(String),

    #[error("provider error: {0}")]
    Provider(String),

    #[error("authentication error: {0}")]
    Auth(String),

    #[error("tool error: {0}")]
    Tool(String),

    #[error("session error: {0}")]
    Session(String),

    #[error("update error: {0}")]
    Update(String),

    #[error("checkpoint error: {0}")]
    Checkpoint(String),

    #[error("permission denied: {0}")]
    PermissionDenied(String),

    #[error("agent run cancelled")]
    Cancelled,

    #[error("agent exceeded the maximum of {0} tool iterations")]
    IterationLimit(usize),

    #[error("timed out after {0} seconds")]
    Timeout(u64),

    #[error(transparent)]
    Io(#[from] std::io::Error),

    #[error(transparent)]
    Json(#[from] serde_json::Error),

    #[error(transparent)]
    TomlDeserialize(#[from] toml::de::Error),

    #[error(transparent)]
    TomlSerialize(#[from] toml::ser::Error),

    #[error(transparent)]
    Http(#[from] reqwest::Error),
}

pub type Result<T> = std::result::Result<T, HiloError>;
