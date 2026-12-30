//! Accessibility-first desktop observation for Hilo.
//!
//! This crate is standalone: it has **no dependency on `hilo-core`**. It owns
//! the macOS Accessibility and CoreGraphics integration, while Hilo core wraps
//! it in a permission-checked `desktop_use` tool and supplies configuration.
//!
//! The first MVP is read-only: permission checks, window listing, one-window
//! accessibility snapshots, and window screenshots. Active input (click, type,
//! key, scroll) is intentionally not implemented yet.

mod error;
mod mock;
mod types;
mod unsupported;

#[cfg(target_os = "macos")]
mod macos;

pub use error::{DesktopError, Result};
pub use mock::MockDesktop;
pub use types::{
    DEFAULT_MAX_CHARS, DEFAULT_MAX_ELEMENTS, DesktopBackend, Element, MAX_CHARS, MAX_ELEMENTS,
    Observation, ObserveOptions, PermissionKind, PermissionRequest, Permissions, Rect, WindowInfo,
};
pub use unsupported::UnsupportedDesktop;

/// Open the macOS Privacy & Security settings pane for one permission.
///
/// On non-macOS platforms this returns
/// [`DesktopError::UnsupportedPlatform`].
#[cfg(target_os = "macos")]
pub fn open_permission_settings(kind: PermissionKind) -> Result<()> {
    let status = std::process::Command::new("/usr/bin/open")
        .arg(kind.settings_url())
        .status()?;
    if status.success() {
        Ok(())
    } else {
        Err(DesktopError::Settings(format!(
            "/usr/bin/open exited with {status}"
        )))
    }
}

/// Open the macOS Privacy & Security settings pane for one permission.
#[cfg(not(target_os = "macos"))]
pub fn open_permission_settings(_kind: PermissionKind) -> Result<()> {
    Err(DesktopError::UnsupportedPlatform)
}

#[cfg(target_os = "macos")]
pub use macos::MacDesktop;

/// The backend for the current platform. On non-macOS targets this is
/// [`UnsupportedDesktop`], which returns a recoverable error for every call.
#[cfg(target_os = "macos")]
pub type SystemDesktop = MacDesktop;
#[cfg(not(target_os = "macos"))]
pub type SystemDesktop = UnsupportedDesktop;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn permission_settings_urls_point_to_privacy_panes() {
        assert!(
            PermissionKind::Accessibility
                .settings_url()
                .ends_with("Privacy_Accessibility")
        );
        assert!(
            PermissionKind::ScreenRecording
                .settings_url()
                .ends_with("Privacy_ScreenCapture")
        );
        assert_eq!(PermissionKind::ALL.len(), 2);
    }
}
