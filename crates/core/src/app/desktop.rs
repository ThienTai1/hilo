//! Desktop backend construction from configuration.

use std::{path::PathBuf, sync::Arc};

use crate::config::Config;

/// Build the platform desktop backend. The macOS backend talks to
/// Accessibility/CoreGraphics lazily on each call, so construction is cheap.
pub(super) fn desktop_backend() -> Arc<dyn hilo_desktop::DesktopBackend> {
    Arc::new(hilo_desktop::SystemDesktop::new())
}

/// Private directory for automatic desktop screenshots. Kept outside the
/// repository so captures of sensitive windows are not accidentally committed.
pub(super) fn desktop_screenshot_dir(config: &Config) -> PathBuf {
    config.data_dir().join("desktop").join("screenshots")
}
