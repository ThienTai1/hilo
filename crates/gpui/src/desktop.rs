//! Desktop observation state and async snapshot loading for the GPUI client.
//!
//! The backend itself lives in `hilo-desktop`; this module only coordinates
//! read-only permission checks, window listing, and accessibility snapshots
//! for the desktop panel.

use hilo_desktop::{
    DesktopBackend, Observation, ObserveOptions, Permissions, SystemDesktop, WindowInfo,
};

/// Read-only snapshot rendered by the Desktop panel.
#[derive(Debug, Clone, Default)]
pub struct DesktopSnapshot {
    pub permissions: Option<Permissions>,
    pub windows: Vec<WindowInfo>,
    pub observation: Option<Observation>,
    pub error: Option<String>,
    pub loading: bool,
}

impl DesktopSnapshot {
    pub fn permission_lines(&self) -> Vec<(&'static str, bool)> {
        match self.permissions {
            Some(permissions) => vec![
                ("Accessibility", permissions.accessibility),
                ("Screen Recording", permissions.screen_recording),
            ],
            None => Vec::new(),
        }
    }
}

/// Load desktop permissions and on-screen windows, optionally observing one
/// window in the same pass. Never panics; errors are captured in the snapshot
/// so the panel can display them.
pub async fn load_snapshot(observe_window: Option<u64>) -> DesktopSnapshot {
    let backend = SystemDesktop::new();
    let mut snapshot = DesktopSnapshot::default();
    snapshot.permissions = match backend.permissions().await {
        Ok(permissions) => Some(permissions),
        Err(error) => {
            snapshot.error = Some(error.to_string());
            None
        }
    };
    snapshot.windows = match backend.list_windows().await {
        Ok(windows) => windows,
        Err(error) => {
            if snapshot.error.is_none() {
                snapshot.error = Some(error.to_string());
            }
            Vec::new()
        }
    };
    if let Some(window_id) = observe_window {
        match backend.observe(window_id, ObserveOptions::default()).await {
            Ok(observation) => snapshot.observation = Some(observation),
            Err(error) => snapshot.error = Some(error.to_string()),
        }
    }
    snapshot
}

/// Observe one window relative to an existing snapshot. Returns the updated
/// snapshot with the new observation (or error).
pub async fn observe_window(mut snapshot: DesktopSnapshot, window_id: u64) -> DesktopSnapshot {
    let backend = SystemDesktop::new();
    match backend.observe(window_id, ObserveOptions::default()).await {
        Ok(observation) => {
            snapshot.observation = Some(observation);
            snapshot.error = None;
        }
        Err(error) => snapshot.error = Some(error.to_string()),
    }
    snapshot
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn permission_lines_are_empty_until_loaded() {
        let snapshot = DesktopSnapshot::default();
        assert!(snapshot.permission_lines().is_empty());
    }

    #[test]
    fn permission_lines_report_both_permissions() {
        let snapshot = DesktopSnapshot {
            permissions: Some(Permissions {
                accessibility: true,
                screen_recording: false,
            }),
            ..Default::default()
        };
        assert_eq!(
            snapshot.permission_lines(),
            vec![("Accessibility", true), ("Screen Recording", false)]
        );
    }
}
