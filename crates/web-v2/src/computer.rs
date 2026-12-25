//! Computer-use orchestration over a persistent CDP browser session.
//!
//! Unlike [`crate::service::WebSearchV2`] (which launches a browser per search),
//! [`WebComputerV2`] keeps one Chrome tab alive across tool calls so the model
//! can navigate, inspect a page snapshot, click, type, scroll, and take
//! screenshots against the same page. Every action still goes through the
//! standalone crate: Hilo core only wraps this trait in a permission-checked
//! tool. Unit tests drive the mock [`Browser`] exposed by this module.

use std::time::Duration;

use async_trait::async_trait;
use serde::Deserialize;
use tokio::sync::Mutex;

use crate::cdp::chrome::Chrome;
use crate::engine::{Browser, CdpBrowser, KeyModifier, MouseButton};
use crate::error::{Result, WebError};
use crate::policy::validate_url;
use crate::service::Config;

/// Default character budget for a page text snapshot.
pub const DEFAULT_SNAPSHOT_CHARS: usize = 8_000;
/// Upper bound accepted for a page text snapshot.
pub const MAX_SNAPSHOT_CHARS: usize = 30_000;
/// Default viewport used when a computer-use browser session starts.
pub const DEFAULT_VIEWPORT_WIDTH: u32 = 1_280;
/// Default viewport used when a computer-use browser session starts.
pub const DEFAULT_VIEWPORT_HEIGHT: u32 = 800;

const MAX_WAIT: Duration = Duration::from_secs(15);
const INTERACTION_SETTLE: Duration = Duration::from_millis(80);

/// One computer-use operation requested by the model.
#[derive(Debug, Clone, PartialEq)]
pub enum ComputerAction {
    /// Start (if needed) or reuse the browser session and open a public URL.
    Navigate { url: String },
    /// Return visible page text and interactive elements with click targets.
    Snapshot { max_chars: usize },
    /// Capture the viewport as a base64 PNG.
    Screenshot,
    /// Click viewport coordinates with a mouse button.
    Click {
        x: f64,
        y: f64,
        button: MouseButton,
        clicks: u32,
    },
    /// Move the pointer to viewport coordinates.
    Move { x: f64, y: f64 },
    /// Insert text at the current focus.
    Type { text: String },
    /// Press one key, optionally with modifiers.
    Key {
        key: String,
        modifiers: Vec<KeyModifier>,
    },
    /// Scroll the page; `None` coordinates use the viewport centre.
    Scroll {
        x: Option<f64>,
        y: Option<f64>,
        delta_x: f64,
        delta_y: f64,
    },
    /// Pause briefly and report the page state.
    Wait { millis: u64 },
    /// Go back in session history.
    Back,
    /// Go forward in session history.
    Forward,
    /// Reload the current page.
    Reload,
    /// Change the viewport size in CSS pixels.
    Resize { width: u32, height: u32 },
    /// Close the browser session and release Chrome.
    Close,
}

/// A visible interactive element discovered in a page snapshot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageElement {
    /// One-based index in the snapshot element list.
    pub index: usize,
    pub tag: String,
    pub role: String,
    /// Accessible label, visible text, value, or placeholder (password values
    /// are never included).
    pub text: String,
    /// Viewport x coordinate of the element's click target centre.
    pub x: i32,
    /// Viewport y coordinate of the element's click target centre.
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub focused: bool,
    pub href: Option<String>,
}

/// Text and element observation of the current page.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PageSnapshot {
    pub url: String,
    pub title: String,
    pub viewport_width: u32,
    pub viewport_height: u32,
    pub scroll_x: i32,
    pub scroll_y: i32,
    pub text: String,
    /// True when the page text exceeded the requested character budget.
    pub text_truncated: bool,
    pub elements: Vec<PageElement>,
}

/// Result of one computer-use action.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ComputerObservation {
    pub url: String,
    pub title: String,
    pub viewport_width: u32,
    pub viewport_height: u32,
    pub scroll_x: i32,
    pub scroll_y: i32,
    /// Populated for [`ComputerAction::Snapshot`].
    pub snapshot: Option<PageSnapshot>,
    /// Base64 PNG populated for [`ComputerAction::Screenshot`].
    pub screenshot_base64: Option<String>,
    /// Informational note for wait/close actions without a page result.
    pub notice: Option<String>,
}

/// A persistent browser computer-use backend. Implemented by
/// [`WebComputerV2`] and by test mocks.
#[async_trait]
pub trait ComputerBackend: Send + Sync {
    async fn execute(&self, action: ComputerAction) -> Result<ComputerObservation>;
}

struct Session {
    chrome: Chrome,
    browser: CdpBrowser,
}

/// CDP-powered computer use. The browser session is launched lazily on the
/// first `navigate` and reused by later actions until `close` or drop.
pub struct WebComputerV2 {
    config: Config,
    session: Mutex<Option<Session>>,
}

impl WebComputerV2 {
    pub fn new(config: Config) -> Self {
        Self {
            config,
            session: Mutex::new(None),
        }
    }

    async fn start_session(&self) -> Result<Session> {
        let mut chrome = Chrome::launch(&self.config.chrome_config()).await?;
        let browser = match CdpBrowser::connect(&chrome, self.config.engine_config()).await {
            Ok(mut browser) => {
                if let Err(error) = browser
                    .resize(DEFAULT_VIEWPORT_WIDTH, DEFAULT_VIEWPORT_HEIGHT)
                    .await
                {
                    browser.close().await;
                    chrome.close().await;
                    return Err(error);
                }
                browser
            }
            Err(error) => {
                chrome.close().await;
                return Err(error);
            }
        };
        Ok(Session { chrome, browser })
    }
}

#[async_trait]
impl ComputerBackend for WebComputerV2 {
    async fn execute(&self, action: ComputerAction) -> Result<ComputerObservation> {
        let mut guard = self.session.lock().await;
        let action = match action {
            ComputerAction::Wait { millis } => {
                let millis = millis.min(MAX_WAIT.as_millis() as u64);
                tokio::time::sleep(Duration::from_millis(millis)).await;
                let Some(session) = guard.as_mut() else {
                    return Ok(notice(format!(
                        "Waited {millis} ms; no browser session is open."
                    )));
                };
                return observe(&mut session.browser, None).await;
            }
            ComputerAction::Close => {
                if let Some(mut session) = guard.take() {
                    session.browser.close().await;
                    session.chrome.close().await;
                    return Ok(notice("Browser session closed."));
                }
                return Ok(notice("No browser session was open."));
            }
            other => other,
        };

        if let ComputerAction::Navigate { url } = &action {
            let url = validate_url(url)?;
            if guard.is_none() {
                *guard = Some(self.start_session().await?);
            }
            let session = guard
                .as_mut()
                .expect("a session was just started or already existed");
            session.browser.goto(&url).await?;
            return observe(&mut session.browser, None).await;
        }

        let Some(session) = guard.as_mut() else {
            return Err(WebError::Browser(
                "no browser session is open; use action='navigate' first".into(),
            ));
        };
        let browser = &mut session.browser;

        let mut snapshot_chars = None;
        let mut screenshot = None;
        match action {
            ComputerAction::Navigate { .. } => unreachable!("handled above"),
            ComputerAction::Snapshot { max_chars } => {
                snapshot_chars = Some(max_chars.clamp(1, MAX_SNAPSHOT_CHARS));
            }
            ComputerAction::Screenshot => {
                screenshot = Some(browser.screenshot().await?);
            }
            ComputerAction::Click {
                x,
                y,
                button,
                clicks,
            } => {
                browser.click(x, y, button, clicks.clamp(1, 3)).await?;
                tokio::time::sleep(INTERACTION_SETTLE).await;
            }
            ComputerAction::Move { x, y } => {
                browser.mouse_move(x, y).await?;
            }
            ComputerAction::Type { text } => {
                browser.type_text(&text).await?;
                tokio::time::sleep(INTERACTION_SETTLE).await;
            }
            ComputerAction::Key { key, modifiers } => {
                browser.press_key(&key, &modifiers).await?;
                tokio::time::sleep(INTERACTION_SETTLE).await;
            }
            ComputerAction::Scroll {
                x,
                y,
                delta_x,
                delta_y,
            } => {
                let (x, y) = match (x, y) {
                    (Some(x), Some(y)) => (x, y),
                    (x, y) => {
                        let state = page_state(browser).await?;
                        ensure_allowed_url(&state.url)?;
                        (
                            x.unwrap_or(state.width as f64 / 2.0),
                            y.unwrap_or(state.height as f64 / 2.0),
                        )
                    }
                };
                browser.scroll(x, y, delta_x, delta_y).await?;
                tokio::time::sleep(INTERACTION_SETTLE).await;
            }
            ComputerAction::Back => browser.history(-1).await?,
            ComputerAction::Forward => browser.history(1).await?,
            ComputerAction::Reload => browser.reload().await?,
            ComputerAction::Resize { width, height } => {
                browser.resize(width, height).await?;
            }
            ComputerAction::Wait { .. } | ComputerAction::Close => unreachable!("handled above"),
        }

        let mut observation = observe(browser, snapshot_chars).await?;
        observation.screenshot_base64 = screenshot;
        Ok(observation)
    }
}

fn notice(message: impl Into<String>) -> ComputerObservation {
    ComputerObservation {
        notice: Some(message.into()),
        ..ComputerObservation::default()
    }
}

fn ensure_allowed_url(url: &str) -> Result<()> {
    if url.is_empty() || url == "about:blank" {
        return Ok(());
    }
    validate_url(url).map(|_| ())
}

#[derive(Debug, Deserialize)]
struct RawPageState {
    url: String,
    title: String,
    width: i64,
    height: i64,
    scroll_x: i64,
    scroll_y: i64,
}

#[derive(Debug, Deserialize)]
struct RawElement {
    index: usize,
    tag: String,
    #[serde(default)]
    role: String,
    text: String,
    x: i64,
    y: i64,
    width: i64,
    height: i64,
    #[serde(default)]
    focused: bool,
    #[serde(default)]
    href: Option<String>,
}

#[derive(Debug, Deserialize)]
struct RawSnapshot {
    url: String,
    title: String,
    viewport_width: u32,
    viewport_height: u32,
    scroll_x: i64,
    scroll_y: i64,
    text: String,
    #[serde(default)]
    text_truncated: bool,
    #[serde(default)]
    elements: Vec<RawElement>,
}

const PAGE_STATE_JS: &str = r#"
(() => ({
  url: location.href,
  title: document.title,
  width: window.innerWidth,
  height: window.innerHeight,
  scroll_x: Math.round(window.scrollX || 0),
  scroll_y: Math.round(window.scrollY || 0),
}))()
"#;

const SNAPSHOT_JS: &str = r#"
(() => {
  const clean = (value) => String(value == null ? '' : value).replace(/\s+/g, ' ').trim();
  const maxChars = __MAX_CHARS__;
  const viewport = {
    width: Math.max(0, Math.round(window.innerWidth)),
    height: Math.max(0, Math.round(window.innerHeight)),
  };
  const selector = [
    'a[href]',
    'button',
    'input',
    'textarea',
    'select',
    '[role="button"]',
    '[role="link"]',
    '[role="checkbox"]',
    '[role="radio"]',
    '[role="tab"]',
    '[role="menuitem"]',
    '[role="combobox"]',
    '[role="textbox"]',
    '[contenteditable="true"]',
    '[tabindex]:not([tabindex="-1"])',
    '[onclick]',
  ].join(',');
  const elements = [];
  const seen = new Set();
  for (const el of document.querySelectorAll(selector)) {
    if (seen.has(el)) continue;
    seen.add(el);
    const rect = el.getBoundingClientRect();
    if (rect.width <= 0 || rect.height <= 0) continue;
    if (
      rect.right < 0 ||
      rect.bottom < 0 ||
      rect.left > viewport.width ||
      rect.top > viewport.height
    ) {
      continue;
    }
    const style = window.getComputedStyle(el);
    if (
      style.display === 'none' ||
      style.visibility === 'hidden' ||
      style.visibility === 'collapse' ||
      Number(style.opacity) === 0
    ) {
      continue;
    }
    const tag = el.tagName.toLowerCase();
    const isEditable = tag === 'input' || tag === 'textarea';
    const value = isEditable
      ? (el.type === 'password' ? '' : el.value)
      : '';
    const label = clean(
      el.getAttribute('aria-label') ||
      el.innerText ||
      value ||
      el.getAttribute('placeholder') ||
      el.getAttribute('title') ||
      el.getAttribute('name') ||
      el.getAttribute('alt') ||
      ''
    );
    const href = tag === 'a' && el.href ? String(el.href).slice(0, 300) : null;
    elements.push({
      index: elements.length + 1,
      tag,
      role: clean(el.getAttribute('role') || ''),
      text: label.slice(0, 160) || ('<' + tag + '>'),
      x: Math.round(rect.left + rect.width / 2),
      y: Math.round(rect.top + rect.height / 2),
      width: Math.round(rect.width),
      height: Math.round(rect.height),
      focused: document.activeElement === el,
      href,
    });
    if (elements.length >= 120) break;
  }
  const bodyText = document.body ? (document.body.innerText || '') : '';
  return {
    url: location.href,
    title: document.title,
    viewport_width: viewport.width,
    viewport_height: viewport.height,
    scroll_x: Math.round(window.scrollX || 0),
    scroll_y: Math.round(window.scrollY || 0),
    text: bodyText.slice(0, maxChars),
    text_truncated: bodyText.length > maxChars,
    elements,
  };
})()
"#;

async fn page_state(browser: &mut dyn Browser) -> Result<RawPageState> {
    let value = browser.evaluate(PAGE_STATE_JS).await?;
    Ok(serde_json::from_value(value)?)
}

async fn observe(
    browser: &mut dyn Browser,
    snapshot_chars: Option<usize>,
) -> Result<ComputerObservation> {
    if let Some(max_chars) = snapshot_chars {
        let js = SNAPSHOT_JS.replace("__MAX_CHARS__", &max_chars.to_string());
        let raw: RawSnapshot = serde_json::from_value(browser.evaluate(&js).await?)?;
        ensure_allowed_url(&raw.url)?;
        let snapshot = PageSnapshot {
            url: raw.url,
            title: raw.title,
            viewport_width: raw.viewport_width,
            viewport_height: raw.viewport_height,
            scroll_x: raw.scroll_x.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32,
            scroll_y: raw.scroll_y.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32,
            text: raw.text,
            text_truncated: raw.text_truncated,
            elements: raw
                .elements
                .into_iter()
                .map(|element| PageElement {
                    index: element.index,
                    tag: element.tag,
                    role: element.role,
                    text: element.text,
                    x: element.x.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32,
                    y: element.y.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32,
                    width: element
                        .width
                        .clamp(i64::from(i32::MIN), i64::from(i32::MAX))
                        as i32,
                    height: element
                        .height
                        .clamp(i64::from(i32::MIN), i64::from(i32::MAX))
                        as i32,
                    focused: element.focused,
                    href: element.href,
                })
                .collect(),
        };
        return Ok(ComputerObservation {
            url: snapshot.url.clone(),
            title: snapshot.title.clone(),
            viewport_width: snapshot.viewport_width,
            viewport_height: snapshot.viewport_height,
            scroll_x: snapshot.scroll_x,
            scroll_y: snapshot.scroll_y,
            snapshot: Some(snapshot),
            ..ComputerObservation::default()
        });
    }

    let state = page_state(browser).await?;
    ensure_allowed_url(&state.url)?;
    Ok(ComputerObservation {
        url: state.url,
        title: state.title,
        viewport_width: state.width.clamp(0, i64::from(u32::MAX)) as u32,
        viewport_height: state.height.clamp(0, i64::from(u32::MAX)) as u32,
        scroll_x: state
            .scroll_x
            .clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32,
        scroll_y: state
            .scroll_y
            .clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32,
        snapshot: None,
        screenshot_base64: None,
        notice: None,
    })
}

#[cfg(test)]
pub mod mock {
    //! In-memory [`ComputerBackend`] and [`Browser`] test doubles.

    use std::sync::Mutex;

    use async_trait::async_trait;
    use serde_json::{Value, json};
    use url::Url;

    use super::{ComputerAction, ComputerBackend, ComputerObservation};
    use crate::engine::{Browser, KeyModifier, MouseButton};
    use crate::error::{Result, WebError};

    #[derive(Debug, Default)]
    pub struct MockBrowser {
        pub url: String,
        pub visited: Vec<String>,
        pub calls: Vec<String>,
        pub snapshot: Value,
        pub page_state: Value,
        pub screenshot: String,
    }

    impl MockBrowser {
        pub fn new() -> Self {
            Self {
                url: "https://example.com/".to_string(),
                screenshot: "cG5n".to_string(),
                ..Self::default()
            }
        }

        fn record(&mut self, call: impl Into<String>) {
            self.calls.push(call.into());
        }
    }

    #[async_trait]
    impl Browser for MockBrowser {
        async fn goto(&mut self, url: &Url) -> Result<()> {
            self.visited.push(url.as_str().to_string());
            self.url = url.as_str().to_string();
            self.record(format!("goto {url}"));
            Ok(())
        }

        async fn evaluate(&mut self, js: &str) -> Result<Value> {
            if js.contains("text_truncated") {
                let mut snapshot = self.snapshot.clone();
                if snapshot.is_null() {
                    snapshot = json!({
                        "url": self.url,
                        "title": "Mock page",
                        "viewport_width": 1280,
                        "viewport_height": 800,
                        "scroll_x": 0,
                        "scroll_y": 0,
                        "text": "Hello from the mock page",
                        "text_truncated": false,
                        "elements": [{
                            "index": 1,
                            "tag": "button",
                            "role": "button",
                            "text": "Continue",
                            "x": 100,
                            "y": 50,
                            "width": 80,
                            "height": 30,
                            "focused": false,
                            "href": null
                        }]
                    });
                }
                return Ok(snapshot);
            }
            if !self.page_state.is_null() {
                return Ok(self.page_state.clone());
            }
            Ok(json!({
                "url": self.url,
                "title": "Mock page",
                "width": 1280,
                "height": 800,
                "scroll_x": 0,
                "scroll_y": 0,
            }))
        }

        async fn title(&mut self) -> Result<String> {
            Ok("Mock page".to_string())
        }

        async fn resize(&mut self, width: u32, height: u32) -> Result<()> {
            self.record(format!("resize {width}x{height}"));
            Ok(())
        }

        async fn screenshot(&mut self) -> Result<String> {
            self.record("screenshot");
            Ok(self.screenshot.clone())
        }

        async fn mouse_move(&mut self, x: f64, y: f64) -> Result<()> {
            self.record(format!("move {x} {y}"));
            Ok(())
        }

        async fn click(&mut self, x: f64, y: f64, button: MouseButton, clicks: u32) -> Result<()> {
            self.record(format!("click {button:?} {x} {y} x{clicks}"));
            Ok(())
        }

        async fn scroll(&mut self, x: f64, y: f64, delta_x: f64, delta_y: f64) -> Result<()> {
            self.record(format!("scroll {x} {y} {delta_x} {delta_y}"));
            Ok(())
        }

        async fn type_text(&mut self, text: &str) -> Result<()> {
            self.record(format!("type {text}"));
            Ok(())
        }

        async fn press_key(&mut self, key: &str, modifiers: &[KeyModifier]) -> Result<()> {
            self.record(format!("key {modifiers:?} {key}"));
            Ok(())
        }

        async fn history(&mut self, delta: i32) -> Result<()> {
            self.record(format!("history {delta}"));
            Ok(())
        }

        async fn reload(&mut self) -> Result<()> {
            self.record("reload");
            Ok(())
        }
    }

    /// A mock backend that records actions and returns canned observations.
    #[derive(Debug)]
    pub struct MockComputerBackend {
        pub result: Mutex<Result<ComputerObservation>>,
        pub actions: Mutex<Vec<ComputerAction>>,
    }

    impl MockComputerBackend {
        pub fn ok(observation: ComputerObservation) -> Self {
            Self {
                result: Mutex::new(Ok(observation)),
                actions: Mutex::new(Vec::new()),
            }
        }

        pub fn failing(message: &str) -> Self {
            Self {
                result: Mutex::new(Err(WebError::Browser(message.to_string()))),
                actions: Mutex::new(Vec::new()),
            }
        }

        pub fn actions(&self) -> Vec<ComputerAction> {
            self.actions.lock().unwrap().clone()
        }
    }

    #[async_trait]
    impl ComputerBackend for MockComputerBackend {
        async fn execute(&self, action: ComputerAction) -> Result<ComputerObservation> {
            self.actions.lock().unwrap().push(action);
            match &*self.result.lock().unwrap() {
                Ok(observation) => Ok(observation.clone()),
                Err(error) => Err(WebError::Browser(error.to_string())),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::mock::{MockBrowser, MockComputerBackend};
    use super::*;
    use serde_json::json;

    async fn run(browser: &mut MockBrowser, action: ComputerAction) -> Result<ComputerObservation> {
        // Exercise the same action loop as WebComputerV2 without launching Chrome.
        let mut snapshot_chars = None;
        let mut screenshot = None;
        match action {
            ComputerAction::Navigate { url } => {
                let url = validate_url(&url)?;
                browser.goto(&url).await?;
            }
            ComputerAction::Snapshot { max_chars } => snapshot_chars = Some(max_chars),
            ComputerAction::Screenshot => screenshot = Some(browser.screenshot().await?),
            ComputerAction::Click {
                x,
                y,
                button,
                clicks,
            } => browser.click(x, y, button, clicks).await?,
            ComputerAction::Move { x, y } => browser.mouse_move(x, y).await?,
            ComputerAction::Type { text } => browser.type_text(&text).await?,
            ComputerAction::Key { key, modifiers } => browser.press_key(&key, &modifiers).await?,
            ComputerAction::Scroll {
                x,
                y,
                delta_x,
                delta_y,
            } => {
                let state = page_state(browser).await?;
                let x = x.unwrap_or(state.width as f64 / 2.0);
                let y = y.unwrap_or(state.height as f64 / 2.0);
                browser.scroll(x, y, delta_x, delta_y).await?;
            }
            ComputerAction::Back => browser.history(-1).await?,
            ComputerAction::Forward => browser.history(1).await?,
            ComputerAction::Reload => browser.reload().await?,
            ComputerAction::Resize { width, height } => browser.resize(width, height).await?,
            ComputerAction::Wait { .. } | ComputerAction::Close => {}
        }
        let mut observation = observe(browser, snapshot_chars).await?;
        observation.screenshot_base64 = screenshot;
        Ok(observation)
    }

    #[tokio::test]
    async fn navigate_validates_and_forwards_to_browser() {
        let mut browser = MockBrowser::new();
        let observation = run(
            &mut browser,
            ComputerAction::Navigate {
                url: "https://example.com/a".into(),
            },
        )
        .await
        .unwrap();
        assert_eq!(browser.visited, vec!["https://example.com/a"]);
        assert_eq!(observation.url, "https://example.com/a");
        assert_eq!(observation.viewport_width, 1280);

        let blocked = run(
            &mut browser,
            ComputerAction::Navigate {
                url: "http://127.0.0.1/".into(),
            },
        )
        .await
        .unwrap_err();
        assert!(matches!(blocked, WebError::BlockedUrl(..)));
    }

    #[tokio::test]
    async fn snapshot_returns_text_and_click_targets() {
        let mut browser = MockBrowser::new();
        let observation = run(&mut browser, ComputerAction::Snapshot { max_chars: 4000 })
            .await
            .unwrap();
        let snapshot = observation.snapshot.expect("snapshot");
        assert_eq!(snapshot.text, "Hello from the mock page");
        assert_eq!(snapshot.elements.len(), 1);
        assert_eq!(snapshot.elements[0].text, "Continue");
        assert_eq!((snapshot.elements[0].x, snapshot.elements[0].y), (100, 50));
        assert_eq!(snapshot.elements[0].index, 1);
    }

    #[tokio::test]
    async fn snapshot_injects_the_character_budget() {
        let mut browser = MockBrowser::new();
        let _ = run(&mut browser, ComputerAction::Snapshot { max_chars: 1234 })
            .await
            .unwrap();
        // The mock records no JS, so verify the template replacement directly.
        let rendered = SNAPSHOT_JS.replace("__MAX_CHARS__", &1234.to_string());
        assert!(rendered.contains("const maxChars = 1234;"));
    }

    #[tokio::test]
    async fn snapshot_rejects_a_page_that_landed_on_a_private_url() {
        let mut browser = MockBrowser::new();
        browser.snapshot = json!({
            "url": "http://127.0.0.1/admin",
            "title": "local",
            "viewport_width": 800,
            "viewport_height": 600,
            "scroll_x": 0,
            "scroll_y": 0,
            "text": "",
            "elements": [],
        });
        let error = run(&mut browser, ComputerAction::Snapshot { max_chars: 1000 })
            .await
            .unwrap_err();
        assert!(matches!(error, WebError::BlockedUrl(..)));
    }

    #[tokio::test]
    async fn interactions_are_forwarded_and_observed() {
        let mut browser = MockBrowser::new();
        run(
            &mut browser,
            ComputerAction::Click {
                x: 10.0,
                y: 20.0,
                button: MouseButton::Right,
                clicks: 2,
            },
        )
        .await
        .unwrap();
        run(&mut browser, ComputerAction::Move { x: 1.0, y: 2.0 })
            .await
            .unwrap();
        run(
            &mut browser,
            ComputerAction::Type {
                text: "hello".into(),
            },
        )
        .await
        .unwrap();
        run(
            &mut browser,
            ComputerAction::Key {
                key: "Enter".into(),
                modifiers: vec![KeyModifier::Control],
            },
        )
        .await
        .unwrap();
        run(
            &mut browser,
            ComputerAction::Scroll {
                x: None,
                y: None,
                delta_x: 0.0,
                delta_y: 500.0,
            },
        )
        .await
        .unwrap();
        run(
            &mut browser,
            ComputerAction::Resize {
                width: 900,
                height: 700,
            },
        )
        .await
        .unwrap();
        run(&mut browser, ComputerAction::Back).await.unwrap();
        run(&mut browser, ComputerAction::Forward).await.unwrap();
        run(&mut browser, ComputerAction::Reload).await.unwrap();
        assert_eq!(
            browser.calls,
            vec![
                "click Right 10 20 x2",
                "move 1 2",
                "type hello",
                "key [Control] Enter",
                "scroll 640 400 0 500",
                "resize 900x700",
                "history -1",
                "history 1",
                "reload",
            ]
        );
    }

    #[tokio::test]
    async fn screenshot_and_observation_carry_png_data() {
        let mut browser = MockBrowser::new();
        let observation = run(&mut browser, ComputerAction::Screenshot).await.unwrap();
        assert_eq!(observation.screenshot_base64.as_deref(), Some("cG5n"));
        assert!(observation.snapshot.is_none());
        assert_eq!(browser.calls, vec!["screenshot"]);
    }

    #[tokio::test]
    async fn mock_backend_records_actions_and_errors() {
        let backend = MockComputerBackend::ok(ComputerObservation {
            notice: Some("ok".into()),
            ..ComputerObservation::default()
        });
        let observation = backend
            .execute(ComputerAction::Wait { millis: 10 })
            .await
            .unwrap();
        assert_eq!(observation.notice.as_deref(), Some("ok"));
        assert_eq!(backend.actions(), vec![ComputerAction::Wait { millis: 10 }]);

        let failing = MockComputerBackend::failing("boom");
        let error = failing.execute(ComputerAction::Close).await.unwrap_err();
        assert!(matches!(error, WebError::Browser(_)));
        assert!(error.to_string().contains("boom"));
    }
}
