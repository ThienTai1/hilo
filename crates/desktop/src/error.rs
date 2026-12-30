//! Crate-local error type. `hilo-desktop` has no dependency on `hilo-core`;
//! Hilo core maps these errors into recoverable tool outcomes.

use thiserror::Error;

#[derive(Debug, Error)]
pub enum DesktopError {
    #[error("desktop control is only supported on macOS in this MVP")]
    UnsupportedPlatform,

    #[error(
        "accessibility permission is not granted; open System Settings > Privacy & Security > \
         Accessibility and allow the terminal or app running Hilo, then retry"
    )]
    AccessibilityPermission,

    #[error(
        "screen recording permission is not granted; open System Settings > Privacy & Security > \
         Screen Recording and allow the terminal or app running Hilo, then retry"
    )]
    ScreenRecordingPermission,

    #[error("desktop window {0} was not found; call list_windows first")]
    WindowNotFound(u64),

    #[error("desktop window {0} has no accessible UI tree: {1}")]
    WindowNotAccessible(u64, String),

    #[error("accessibility API error: {0}")]
    Accessibility(String),

    #[error("window screenshot failed: {0}")]
    Screenshot(String),

    #[error("failed to open System Settings: {0}")]
    Settings(String),

    #[error("desktop operation timed out after {0}s")]
    Timeout(u64),

    #[error(transparent)]
    Io(#[from] std::io::Error),
}

pub type Result<T> = std::result::Result<T, DesktopError>;
