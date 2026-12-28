//! Provider-independent desktop observation types.

use async_trait::async_trait;

use crate::error::Result;

/// Default interactive element budget for an accessibility observation.
pub const DEFAULT_MAX_ELEMENTS: usize = 120;
/// Upper bound accepted for an accessibility observation.
pub const MAX_ELEMENTS: usize = 300;
/// Default visible-text character budget for an accessibility observation.
pub const DEFAULT_MAX_CHARS: usize = 8_000;
/// Upper bound accepted for visible-text characters.
pub const MAX_CHARS: usize = 30_000;

/// Permission status required for desktop observation and screenshots.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Permissions {
    pub accessibility: bool,
    pub screen_recording: bool,
}

/// Screen-space rectangle in points, with the origin at the top-left.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// One on-screen application window discovered through CoreGraphics.
#[derive(Debug, Clone, PartialEq)]
pub struct WindowInfo {
    pub id: u64,
    pub pid: u32,
    pub app: String,
    pub title: String,
    pub layer: i32,
    pub on_screen: bool,
    pub bounds: Rect,
}

/// Limits for one accessibility snapshot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ObserveOptions {
    pub max_elements: usize,
    pub max_chars: usize,
}

impl Default for ObserveOptions {
    fn default() -> Self {
        Self {
            max_elements: DEFAULT_MAX_ELEMENTS,
            max_chars: DEFAULT_MAX_CHARS,
        }
    }
}

impl ObserveOptions {
    pub fn clamped(mut self) -> Self {
        self.max_elements = self.max_elements.clamp(1, MAX_ELEMENTS);
        self.max_chars = self.max_chars.clamp(1, MAX_CHARS);
        self
    }
}

/// One interactive accessibility element.
#[derive(Debug, Clone, PartialEq)]
pub struct Element {
    /// One-based index in this observation.
    pub index: usize,
    /// Accessibility role, for example `AXButton` or `AXTextField`.
    pub role: String,
    /// Primary accessible label.
    pub label: String,
    /// Current value when distinct from the label. Never populated for secure fields.
    pub value: Option<String>,
    pub focused: bool,
    pub enabled: bool,
    /// Screen-point bounds, when the element exposes position and size.
    pub bounds: Option<Rect>,
    /// Accessibility actions supported by the element, for example `AXPress`.
    pub actions: Vec<String>,
    pub depth: usize,
}

/// A read-only accessibility observation of one window.
#[derive(Debug, Clone, PartialEq)]
pub struct Observation {
    pub window: WindowInfo,
    /// Visible static text joined by newlines.
    pub text: String,
    pub text_truncated: bool,
    /// Interactive elements in accessibility tree order.
    pub elements: Vec<Element>,
    pub elements_truncated: bool,
}

/// Read-only desktop backend. Implemented by the macOS accessibility backend
/// and by mocks for tests.
#[async_trait]
pub trait DesktopBackend: Send + Sync + std::fmt::Debug {
    /// Check Accessibility and Screen Recording permission without prompting.
    async fn permissions(&self) -> Result<Permissions>;
    /// List on-screen application windows, front-to-back.
    async fn list_windows(&self) -> Result<Vec<WindowInfo>>;
    /// Read the accessibility tree of one window.
    async fn observe(&self, window_id: u64, options: ObserveOptions) -> Result<Observation>;
    /// Capture one window as PNG bytes.
    async fn screenshot(&self, window_id: u64) -> Result<Vec<u8>>;
}
