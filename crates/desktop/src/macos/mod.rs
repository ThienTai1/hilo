//! macOS implementation of the read-only desktop backend.

mod ax;
mod ffi;
mod permissions;
mod screenshot;
mod windows;

use async_trait::async_trait;

use crate::error::{DesktopError, Result};
use crate::types::{
    DesktopBackend, Observation, ObserveOptions, PermissionRequest, Permissions, WindowInfo,
};

/// Accessibility-first read-only macOS desktop backend.
#[derive(Debug, Clone, Copy, Default)]
pub struct MacDesktop;

impl MacDesktop {
    pub fn new() -> Self {
        Self
    }
}

fn join_error(error: tokio::task::JoinError) -> DesktopError {
    DesktopError::Accessibility(format!("desktop worker task failed: {error}"))
}

#[async_trait]
impl DesktopBackend for MacDesktop {
    async fn permissions(&self) -> Result<Permissions> {
        Ok(permissions::check())
    }

    async fn request_permissions(&self) -> Result<PermissionRequest> {
        tokio::task::spawn_blocking(permissions::request)
            .await
            .map_err(join_error)
    }

    async fn list_windows(&self) -> Result<Vec<WindowInfo>> {
        tokio::task::spawn_blocking(windows::list_windows)
            .await
            .map_err(join_error)?
    }

    async fn observe(&self, window_id: u64, options: ObserveOptions) -> Result<Observation> {
        tokio::task::spawn_blocking(move || ax::observe_window_id(window_id, options))
            .await
            .map_err(join_error)?
    }

    async fn screenshot(&self, window_id: u64) -> Result<Vec<u8>> {
        screenshot::capture(window_id).await
    }
}
