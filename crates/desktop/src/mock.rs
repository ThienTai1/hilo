//! In-memory backend for tests and examples. It never touches the OS.

use async_trait::async_trait;

use crate::error::{DesktopError, Result};
use crate::types::{
    DesktopBackend, Observation, ObserveOptions, PermissionRequest, Permissions, WindowInfo,
};

/// Configurable mock backend. Missing windows/observations/screenshots return
/// the same recoverable errors as the real backend.
#[derive(Debug, Clone, Default)]
pub struct MockDesktop {
    permissions: Permissions,
    windows: Vec<WindowInfo>,
    observation: Option<Observation>,
    screenshot: Vec<u8>,
}

impl MockDesktop {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_permissions(mut self, permissions: Permissions) -> Self {
        self.permissions = permissions;
        self
    }

    pub fn with_windows(mut self, windows: Vec<WindowInfo>) -> Self {
        self.windows = windows;
        self
    }

    pub fn with_observation(mut self, observation: Observation) -> Self {
        self.observation = Some(observation);
        self
    }

    pub fn with_screenshot(mut self, bytes: impl Into<Vec<u8>>) -> Self {
        self.screenshot = bytes.into();
        self
    }

    fn has_window(&self, window_id: u64) -> bool {
        self.windows.iter().any(|window| window.id == window_id)
    }
}

#[async_trait]
impl DesktopBackend for MockDesktop {
    async fn permissions(&self) -> Result<Permissions> {
        Ok(self.permissions)
    }

    async fn request_permissions(&self) -> Result<PermissionRequest> {
        Ok(PermissionRequest {
            permissions: self.permissions,
            accessibility_prompted: !self.permissions.accessibility,
            screen_recording_prompted: !self.permissions.screen_recording,
        })
    }

    async fn list_windows(&self) -> Result<Vec<WindowInfo>> {
        Ok(self.windows.clone())
    }

    async fn observe(&self, window_id: u64, _options: ObserveOptions) -> Result<Observation> {
        match &self.observation {
            Some(observation) if observation.window.id == window_id => Ok(observation.clone()),
            _ => Err(DesktopError::WindowNotFound(window_id)),
        }
    }

    async fn screenshot(&self, window_id: u64) -> Result<Vec<u8>> {
        if !self.has_window(window_id) {
            return Err(DesktopError::WindowNotFound(window_id));
        }
        if self.screenshot.is_empty() {
            return Err(DesktopError::Screenshot(
                "mock backend has no screenshot bytes".into(),
            ));
        }
        Ok(self.screenshot.clone())
    }
}
