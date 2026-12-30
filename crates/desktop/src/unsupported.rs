//! Non-macOS placeholder backend so the rest of the workspace still compiles.

use async_trait::async_trait;

use crate::error::{DesktopError, Result};
use crate::types::{
    DesktopBackend, Observation, ObserveOptions, PermissionRequest, Permissions, WindowInfo,
};

/// Backend used on platforms other than macOS. Every operation fails with a
/// clear unsupported-platform error.
#[derive(Debug, Clone, Copy, Default)]
pub struct UnsupportedDesktop;

impl UnsupportedDesktop {
    pub fn new() -> Self {
        Self
    }
}

#[async_trait]
impl DesktopBackend for UnsupportedDesktop {
    async fn permissions(&self) -> Result<Permissions> {
        Err(DesktopError::UnsupportedPlatform)
    }

    async fn request_permissions(&self) -> Result<PermissionRequest> {
        Err(DesktopError::UnsupportedPlatform)
    }

    async fn list_windows(&self) -> Result<Vec<WindowInfo>> {
        Err(DesktopError::UnsupportedPlatform)
    }

    async fn observe(&self, _window_id: u64, _options: ObserveOptions) -> Result<Observation> {
        Err(DesktopError::UnsupportedPlatform)
    }

    async fn screenshot(&self, _window_id: u64) -> Result<Vec<u8>> {
        Err(DesktopError::UnsupportedPlatform)
    }
}
