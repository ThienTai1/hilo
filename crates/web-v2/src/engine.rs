//! The browser abstraction the search layer drives, plus the CDP implementation.
//!
//! [`Browser`] is a trait so the search orchestration can be unit-tested with a
//! mock (no Chrome required). [`CdpBrowser`] is the real implementation backed
//! by a flat CDP target session.

use std::time::{Duration, Instant};

use async_trait::async_trait;
use serde_json::{Value, json};
use url::Url;

use crate::cdp::chrome::Chrome;
use crate::cdp::client::CdpClient;
use crate::error::{Result, WebError};
use crate::policy::validate_url;

/// Tunables for how a page is driven and when it is considered settled.
#[derive(Debug, Clone)]
pub struct EngineConfig {
    /// Per-command and per-page timeout.
    pub timeout: Duration,
    /// Extra pause after `document.readyState == "complete"` for JS-rendered
    /// content to finish painting.
    pub settle_delay: Duration,
    /// Interval between `document.readyState` polls.
    pub poll_interval: Duration,
}

impl Default for EngineConfig {
    fn default() -> Self {
        Self {
            timeout: Duration::from_secs(30),
            settle_delay: Duration::from_millis(300),
            poll_interval: Duration::from_millis(200),
        }
    }
}

/// Mouse button used by computer-use clicks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MouseButton {
    #[default]
    Left,
    Middle,
    Right,
}

impl MouseButton {
    fn as_cdp(self) -> &'static str {
        match self {
            Self::Left => "left",
            Self::Middle => "middle",
            Self::Right => "right",
        }
    }

    fn bit(self) -> u32 {
        match self {
            Self::Left => 1,
            Self::Middle => 4,
            Self::Right => 2,
        }
    }
}

/// Keyboard modifier held during a computer-use key press.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum KeyModifier {
    Alt,
    Control,
    Meta,
    Shift,
}

impl KeyModifier {
    fn bit(self) -> u32 {
        match self {
            Self::Alt => 1,
            Self::Control => 2,
            Self::Meta => 4,
            Self::Shift => 8,
        }
    }
}

/// A single browser page that can be navigated and scripted.
#[async_trait]
pub trait Browser: Send + Sync {
    /// Navigate to `url` (already policy-validated by the caller) and wait for
    /// the page to settle.
    async fn goto(&mut self, url: &Url) -> Result<()>;

    /// Evaluate a JavaScript expression in the page and return its JSON value.
    async fn evaluate(&mut self, js: &str) -> Result<Value>;

    /// The current document title.
    async fn title(&mut self) -> Result<String>;

    /// Resize the layout viewport in CSS pixels.
    async fn resize(&mut self, _width: u32, _height: u32) -> Result<()> {
        Err(WebError::Unsupported("resize".into()))
    }

    /// Capture a PNG screenshot of the viewport as base64.
    async fn screenshot(&mut self) -> Result<String> {
        Err(WebError::Unsupported("screenshot".into()))
    }

    /// Move the pointer to viewport coordinates `(x, y)`.
    async fn mouse_move(&mut self, _x: f64, _y: f64) -> Result<()> {
        Err(WebError::Unsupported("mouse_move".into()))
    }

    /// Click at viewport coordinates `(x, y)` with the given button and count.
    async fn click(&mut self, _x: f64, _y: f64, _button: MouseButton, _clicks: u32) -> Result<()> {
        Err(WebError::Unsupported("click".into()))
    }

    /// Scroll by `(delta_x, delta_y)` CSS pixels with the pointer at `(x, y)`.
    async fn scroll(&mut self, _x: f64, _y: f64, _delta_x: f64, _delta_y: f64) -> Result<()> {
        Err(WebError::Unsupported("scroll".into()))
    }

    /// Insert text as if typed at the current focus (does not press keys).
    async fn type_text(&mut self, _text: &str) -> Result<()> {
        Err(WebError::Unsupported("type_text".into()))
    }

    /// Press and release one key with optional modifiers.
    async fn press_key(&mut self, _key: &str, _modifiers: &[KeyModifier]) -> Result<()> {
        Err(WebError::Unsupported("press_key".into()))
    }

    /// Go back (`delta < 0`) or forward (`delta > 0`) in session history.
    async fn history(&mut self, _delta: i32) -> Result<()> {
        Err(WebError::Unsupported("history".into()))
    }

    /// Reload the current page and wait for it to settle.
    async fn reload(&mut self) -> Result<()> {
        Err(WebError::Unsupported("reload".into()))
    }
}

/// A [`Browser`] backed by a real Chrome instance over CDP.
pub struct CdpBrowser {
    client: CdpClient,
    target_id: String,
    session_id: Option<String>,
    config: EngineConfig,
}

impl CdpBrowser {
    /// Connect to a launched Chrome, create a fresh page target, and attach a
    /// flat session to it.
    pub async fn connect(chrome: &Chrome, config: EngineConfig) -> Result<Self> {
        let client = CdpClient::connect(&chrome.browser_ws_url, config.timeout).await?;

        let created = client
            .send("Target.createTarget", json!({ "url": "about:blank" }), None)
            .await?;
        let target_id = created
            .get("targetId")
            .and_then(Value::as_str)
            .ok_or_else(|| WebError::Protocol("Target.createTarget returned no targetId".into()))?;

        let attached = client
            .send(
                "Target.attachToTarget",
                json!({ "targetId": target_id, "flatten": true }),
                None,
            )
            .await?;
        let session_id = attached
            .get("sessionId")
            .and_then(Value::as_str)
            .ok_or_else(|| {
                WebError::Protocol("Target.attachToTarget returned no sessionId".into())
            })?
            .to_string();

        let mut browser = Self {
            client,
            target_id: target_id.to_string(),
            session_id: Some(session_id),
            config,
        };
        // Headless Chrome announces itself through a "HeadlessChrome" user
        // agent; search engines use that to serve challenges. Rewrite it to a
        // plain Chrome UA before any navigation. Best-effort: if the override
        // fails, the search still runs (just more visibly).
        if let Ok(ua) = browser.evaluate("navigator.userAgent").await
            && let Some(ua_str) = ua.as_str()
        {
            let cleaned = ua_str.replace("HeadlessChrome", "Chrome");
            if cleaned != ua_str {
                let _ = browser
                    .client
                    .send(
                        "Network.setUserAgentOverride",
                        json!({ "userAgent": cleaned }),
                        browser.session_id.as_deref(),
                    )
                    .await;
            }
        }
        Ok(browser)
    }

    /// Close the page target and the CDP session. The Chrome process is closed
    /// separately by its owner.
    pub async fn close(&self) {
        let _ = self
            .client
            .send(
                "Target.closeTarget",
                json!({ "targetId": self.target_id }),
                None,
            )
            .await;
        self.client.close().await;
    }

    /// JavaScript probe returning `{ready, href}` in one round trip.
    const SETTLED_PROBE: &'static str =
        "(() => ({ ready: document.readyState, href: location.href }))()";

    async fn settled_state(&mut self) -> Result<(String, String)> {
        let state = self.evaluate(Self::SETTLED_PROBE).await?;
        let ready = state
            .get("ready")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let href = state
            .get("href")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        Ok((ready, href))
    }

    async fn wait_settled(&mut self) -> Result<()> {
        let deadline = Instant::now() + self.config.timeout;
        loop {
            let (ready, href) = self.settled_state().await?;
            // The href guard avoids treating the stale about:blank document as
            // settled in the instant right after Page.navigate commits.
            if ready == "complete" && href != "about:blank" {
                // JS-heavy pages can redirect immediately after first paint
                // (Bing serves an intermediate document before the results).
                // Confirm the page is still settled on the same URL after the
                // settle delay before treating it as stable.
                tokio::time::sleep(self.config.settle_delay).await;
                let (ready_again, href_again) = self.settled_state().await?;
                if ready_again == "complete" && href_again != "about:blank" && href_again == href {
                    return Ok(());
                }
            }
            if Instant::now() >= deadline {
                return Err(WebError::PageNotSettled);
            }
            tokio::time::sleep(self.config.poll_interval).await;
        }
    }

    async fn mouse_event(
        &self,
        event_type: &str,
        x: f64,
        y: f64,
        button: Option<MouseButton>,
        buttons: u32,
        click_count: Option<u32>,
    ) -> Result<()> {
        let mut params = json!({
            "type": event_type,
            "x": x,
            "y": y,
            "button": button.map(MouseButton::as_cdp).unwrap_or("none"),
        });
        if buttons != 0 {
            params["buttons"] = json!(buttons);
        }
        if let Some(click_count) = click_count {
            params["clickCount"] = json!(click_count);
        }
        self.client
            .send(
                "Input.dispatchMouseEvent",
                params,
                self.session_id.as_deref(),
            )
            .await?;
        Ok(())
    }

    async fn dispatch_key(
        &self,
        event_type: &str,
        key: &str,
        modifiers: &[KeyModifier],
    ) -> Result<()> {
        let modifiers_mask = modifiers.iter().fold(0u32, |mask, m| mask | m.bit());
        let (key_value, code, vk, text) = key_fields(key, modifiers);
        let mut params = json!({
            "type": event_type,
            "key": key_value,
            "code": code,
            "modifiers": modifiers_mask,
        });
        if vk != 0 {
            params["windowsVirtualKeyCode"] = json!(vk);
            params["nativeVirtualKeyCode"] = json!(vk);
        }
        if event_type != "keyUp"
            && let Some(text) = text
        {
            params["text"] = json!(text);
            params["unmodifiedText"] = json!(text);
        }
        self.client
            .send("Input.dispatchKeyEvent", params, self.session_id.as_deref())
            .await?;
        Ok(())
    }
}

#[async_trait]
impl Browser for CdpBrowser {
    async fn goto(&mut self, url: &Url) -> Result<()> {
        // Defense in depth: re-validate even though callers validate first.
        let _ = validate_url(url.as_str())?;
        let result = self
            .client
            .send(
                "Page.navigate",
                json!({ "url": url.as_str() }),
                self.session_id.as_deref(),
            )
            .await?;
        if let Some(error_text) = result.get("errorText").and_then(Value::as_str)
            && !error_text.is_empty()
        {
            return Err(WebError::Navigation(error_text.to_string()));
        }
        self.wait_settled().await
    }

    async fn evaluate(&mut self, js: &str) -> Result<Value> {
        let result = self
            .client
            .send(
                "Runtime.evaluate",
                json!({
                    "expression": js,
                    "returnByValue": true,
                    "awaitPromise": false,
                }),
                self.session_id.as_deref(),
            )
            .await?;
        if let Some(details) = result.get("exceptionDetails") {
            let text = details
                .get("text")
                .and_then(Value::as_str)
                .unwrap_or("JavaScript evaluation failed");
            return Err(WebError::Evaluation(text.to_string()));
        }
        Ok(result
            .get("result")
            .and_then(|r| r.get("value"))
            .cloned()
            .unwrap_or(Value::Null))
    }

    async fn title(&mut self) -> Result<String> {
        Ok(self
            .evaluate("document.title")
            .await?
            .as_str()
            .unwrap_or("")
            .to_string())
    }

    async fn resize(&mut self, width: u32, height: u32) -> Result<()> {
        self.client
            .send(
                "Emulation.setDeviceMetricsOverride",
                json!({
                    "width": width,
                    "height": height,
                    "deviceScaleFactor": 1.0,
                    "mobile": false,
                }),
                self.session_id.as_deref(),
            )
            .await?;
        Ok(())
    }

    async fn screenshot(&mut self) -> Result<String> {
        let result = self
            .client
            .send(
                "Page.captureScreenshot",
                json!({ "format": "png", "fromSurface": true }),
                self.session_id.as_deref(),
            )
            .await?;
        result
            .get("data")
            .and_then(Value::as_str)
            .map(str::to_string)
            .ok_or_else(|| WebError::Protocol("Page.captureScreenshot returned no data".into()))
    }

    async fn mouse_move(&mut self, x: f64, y: f64) -> Result<()> {
        self.mouse_event("mouseMoved", x, y, None, 0, None).await
    }

    async fn click(&mut self, x: f64, y: f64, button: MouseButton, clicks: u32) -> Result<()> {
        self.mouse_event("mouseMoved", x, y, None, 0, None).await?;
        for click_count in 1..=clicks.clamp(1, 3) {
            self.mouse_event(
                "mousePressed",
                x,
                y,
                Some(button),
                button.bit(),
                Some(click_count),
            )
            .await?;
            self.mouse_event("mouseReleased", x, y, Some(button), 0, Some(click_count))
                .await?;
        }
        Ok(())
    }

    async fn scroll(&mut self, x: f64, y: f64, delta_x: f64, delta_y: f64) -> Result<()> {
        self.client
            .send(
                "Input.dispatchMouseEvent",
                json!({
                    "type": "mouseWheel",
                    "x": x,
                    "y": y,
                    "deltaX": delta_x,
                    "deltaY": delta_y,
                    "button": "none",
                }),
                self.session_id.as_deref(),
            )
            .await?;
        Ok(())
    }

    async fn type_text(&mut self, text: &str) -> Result<()> {
        self.client
            .send(
                "Input.insertText",
                json!({ "text": text }),
                self.session_id.as_deref(),
            )
            .await?;
        Ok(())
    }

    async fn press_key(&mut self, key: &str, modifiers: &[KeyModifier]) -> Result<()> {
        let (_, _, _, text) = key_fields(key, modifiers);
        let down_type = if text.is_some() {
            "keyDown"
        } else {
            "rawKeyDown"
        };
        self.dispatch_key(down_type, key, modifiers).await?;
        self.dispatch_key("keyUp", key, modifiers).await
    }

    async fn history(&mut self, delta: i32) -> Result<()> {
        if delta == 0 {
            return Ok(());
        }
        let history = self
            .client
            .send(
                "Page.getNavigationHistory",
                json!({}),
                self.session_id.as_deref(),
            )
            .await?;
        let current = history
            .get("currentIndex")
            .and_then(Value::as_i64)
            .unwrap_or(0);
        let entries = history
            .get("entries")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        if entries.is_empty() {
            return Err(WebError::Navigation(
                "the page has no navigation history".into(),
            ));
        }
        let target = (current + i64::from(delta)).clamp(0, entries.len() as i64 - 1);
        if target == current {
            return Ok(());
        }
        let target_entry = &entries[target as usize];
        let entry_id = target_entry
            .get("id")
            .and_then(Value::as_i64)
            .ok_or_else(|| WebError::Protocol("history entry has no id".into()))?;
        let target_url = target_entry
            .get("url")
            .and_then(Value::as_str)
            .unwrap_or("");
        self.client
            .send(
                "Page.navigateToHistoryEntry",
                json!({ "entryId": entry_id }),
                self.session_id.as_deref(),
            )
            .await?;
        if target_url == "about:blank" {
            return Ok(());
        }
        self.wait_settled().await
    }

    async fn reload(&mut self) -> Result<()> {
        let (_, href) = self.settled_state().await?;
        self.client
            .send("Page.reload", json!({}), self.session_id.as_deref())
            .await?;
        if href == "about:blank" {
            return Ok(());
        }
        self.wait_settled().await
    }
}

/// Map a key name or single character into CDP key event fields:
/// `(key, code, windowsVirtualKeyCode, text)`.
fn key_fields(key: &str, modifiers: &[KeyModifier]) -> (String, String, u32, Option<String>) {
    let lower = key.trim().to_ascii_lowercase();
    let named: Option<(&str, &str, u32, Option<&str>)> = match lower.as_str() {
        "enter" | "return" => Some(("Enter", "Enter", 13, Some("\r"))),
        "tab" => Some(("Tab", "Tab", 9, None)),
        "escape" | "esc" => Some(("Escape", "Escape", 27, None)),
        "backspace" => Some(("Backspace", "Backspace", 8, None)),
        "delete" | "del" => Some(("Delete", "Delete", 46, None)),
        "insert" => Some(("Insert", "Insert", 45, None)),
        "home" => Some(("Home", "Home", 36, None)),
        "end" => Some(("End", "End", 35, None)),
        "pageup" => Some(("PageUp", "PageUp", 33, None)),
        "pagedown" => Some(("PageDown", "PageDown", 34, None)),
        "arrowup" | "up" => Some(("ArrowUp", "ArrowUp", 38, None)),
        "arrowdown" | "down" => Some(("ArrowDown", "ArrowDown", 40, None)),
        "arrowleft" | "left" => Some(("ArrowLeft", "ArrowLeft", 37, None)),
        "arrowright" | "right" => Some(("ArrowRight", "ArrowRight", 39, None)),
        "space" | "spacebar" => Some((" ", "Space", 32, Some(" "))),
        _ => None,
    };
    let suppress_text = modifiers.iter().any(|m| {
        matches!(
            m,
            KeyModifier::Control | KeyModifier::Meta | KeyModifier::Alt
        )
    });
    if let Some((name, code, vk, text)) = named {
        return (
            name.to_string(),
            code.to_string(),
            vk,
            if suppress_text {
                None
            } else {
                text.map(str::to_string)
            },
        );
    }
    if let Some(rest) = lower.strip_prefix('f')
        && let Ok(number) = rest.parse::<u32>()
        && (1..=12).contains(&number)
    {
        let name = format!("F{number}");
        return (name.clone(), name, 111 + number, None);
    }
    let chars: Vec<char> = key.chars().collect();
    if chars.len() != 1 {
        // Unknown names are still sent as keys; Chrome reports unsupported keys
        // as protocol errors, which the tool surfaces as recoverable output.
        return (key.to_string(), key.to_string(), 0, None);
    }
    let ch = chars[0];
    let shift = modifiers.contains(&KeyModifier::Shift);
    let upper = ch.to_ascii_uppercase();
    let (key_value, code, vk) = if ch.is_ascii_alphabetic() {
        let letter = upper.to_string();
        let key_value = if shift { upper } else { ch };
        (key_value.to_string(), format!("Key{letter}"), upper as u32)
    } else if ch.is_ascii_digit() {
        (ch.to_string(), format!("Digit{ch}"), ch as u32)
    } else {
        let code = match ch {
            ' ' => "Space",
            '.' => "Period",
            ',' => "Comma",
            '/' => "Slash",
            '\\' => "Backslash",
            ';' => "Semicolon",
            '\'' => "Quote",
            '`' => "Backquote",
            '-' => "Minus",
            '=' => "Equal",
            '[' => "BracketLeft",
            ']' => "BracketRight",
            _ => "",
        };
        (ch.to_string(), code.to_string(), 0)
    };
    let text = if suppress_text {
        None
    } else if shift && ch.is_ascii_alphabetic() {
        Some(upper.to_string())
    } else {
        Some(ch.to_string())
    };
    (key_value, code, vk, text)
}
