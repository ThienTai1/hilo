//! Tool adapters for the CDP-powered web v2 backend.
//!
//! [`WebSearchV2Tool`] wraps [`hilo_web_v2::SearchBackend`]. [`ComputerUseTool`]
//! wraps [`hilo_web_v2::ComputerBackend`] to drive a persistent browser page
//! with snapshots, clicks, typing, keys, scrolling, and screenshots. Both parse
//! and validate arguments, classify risk, and map backend errors into
//! recoverable outcomes; all Chrome/CDP logic lives in `hilo-web-v2`.
//!
//! The existing `web_search`/`web_fetch` tools are deliberately left untouched;
//! the v2 tools are independent, opt-in tools registered from app wiring.

use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

use async_trait::async_trait;
use base64::Engine as _;
use serde_json::{Value, json};

use hilo_web_v2::{
    ComputerAction, ComputerBackend, ComputerObservation, KeyModifier, MouseButton, SearchBackend,
    validate_url,
};

use super::types::{Risk, Tool, ToolContext, ToolOutcome};

const DEFAULT_RESULTS: usize = 5;
const MAX_RESULTS: usize = 10;

/// Web search driven by a real headless Chrome over the Chrome DevTools
/// Protocol. No search API key is required.
pub struct WebSearchV2Tool {
    backend: Arc<dyn SearchBackend>,
    description: String,
}

impl WebSearchV2Tool {
    /// Build the tool from any [`SearchBackend`]. `engine_name` is only used to
    /// describe the tool to the model.
    pub fn new(backend: Arc<dyn SearchBackend>, engine_name: impl Into<String>) -> Self {
        let engine_name = engine_name.into();
        Self {
            backend,
            description: format!(
                "Search the web using a real headless Chrome browser driven over the Chrome \
                 DevTools Protocol (engine: {engine_name}). Returns result titles, URLs, and \
                 snippets. Slower than web_search but needs no search API key."
            ),
        }
    }
}

#[async_trait]
impl Tool for WebSearchV2Tool {
    fn name(&self) -> &str {
        "web_search_v2"
    }

    fn description(&self) -> &str {
        &self.description
    }

    fn parameters(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "query": { "type": "string", "description": "Search query" },
                "max_results": {
                    "type": "integer",
                    "description": "Maximum results to return (default 5, capped at 10)",
                    "minimum": 1,
                    "maximum": MAX_RESULTS
                }
            },
            "required": ["query"]
        })
    }

    fn approval_preview(&self, _ctx: &ToolContext, args: &Value) -> Option<String> {
        let query = args.get("query").and_then(Value::as_str)?.trim();
        Some(format!(
            "search the web (headless Chrome / CDP) for: {query}"
        ))
    }

    async fn execute(&self, ctx: &ToolContext, args: Value) -> ToolOutcome {
        let Some(query) = args.get("query").and_then(Value::as_str) else {
            return ToolOutcome::error("web_search_v2: missing required 'query' argument");
        };
        let query = query.trim();
        if query.is_empty() {
            return ToolOutcome::error("web_search_v2: 'query' must not be empty");
        }
        let max_results = args
            .get("max_results")
            .and_then(Value::as_u64)
            .map(|value| value as usize)
            .unwrap_or(DEFAULT_RESULTS)
            .clamp(1, MAX_RESULTS);

        match self.backend.search(query, max_results).await {
            Ok(results) if results.is_empty() => {
                ToolOutcome::ok(format!("No web results found for '{query}'."))
            }
            Ok(results) => {
                let mut output = String::new();
                for (index, result) in results.iter().enumerate() {
                    output.push_str(&format!(
                        "{}. {}\n{}\n",
                        index + 1,
                        result.title,
                        result.url
                    ));
                    if !result.snippet.is_empty() {
                        output.push_str(&result.snippet);
                        output.push('\n');
                    }
                    output.push('\n');
                }
                ToolOutcome::ok(ctx.truncate(output.trim_end()))
            }
            Err(error) => ToolOutcome::error(format!("web_search_v2: {error}")),
        }
    }
}

const COMPUTER_ACTIONS: &str = "navigate, snapshot, screenshot, click, move, type, key, scroll, wait, back, forward, reload, resize, close";
const MAX_SNAPSHOT_CHARS: usize = 30_000;
const DEFAULT_WAIT_MILLIS: u64 = 1_000;
const MAX_WAIT_MILLIS: u64 = 15_000;
const AUTO_SCREENSHOT_DIR: &str = ".hilo/screenshots";
const MAX_AUTO_SCREENSHOTS: usize = 50;
const MAX_INLINE_SCREENSHOT_BYTES: usize = 64 * 1024;
static SCREENSHOT_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Computer use driven by a persistent headless Chrome page over CDP. The
/// browser session is created on the first `navigate` and reused across tool
/// calls made through the same tool instance.
pub struct ComputerUseTool {
    backend: Arc<dyn ComputerBackend>,
}

impl ComputerUseTool {
    pub fn new(backend: Arc<dyn ComputerBackend>) -> Self {
        Self { backend }
    }
}

#[async_trait]
impl Tool for ComputerUseTool {
    fn name(&self) -> &str {
        "computer_use"
    }

    fn description(&self) -> &str {
        "Control a persistent Chrome browser via the Chrome DevTools Protocol (computer use). \
         Start with action=\"navigate\", then use action=\"snapshot\" to read visible page text and \
         interactive elements with viewport click coordinates. Interact with click/move/type/key/\
         scroll, inspect with snapshot, and take PNG screenshots (saved under .hilo/screenshots/ \
         by default, or to `path`; set inline=true for a capped data URL). Call close when finished."
    }

    fn parameters(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "action": {
                    "type": "string",
                    "enum": [
                        "navigate", "snapshot", "screenshot", "click", "move", "type",
                        "key", "scroll", "wait", "back", "forward", "reload", "resize", "close"
                    ],
                    "description": "Browser operation to perform"
                },
                "url": {
                    "type": "string",
                    "description": "Public http(s) URL for action=\"navigate\""
                },
                "x": {
                    "type": "number",
                    "description": "Viewport x coordinate for click/move (optional scroll anchor)"
                },
                "y": {
                    "type": "number",
                    "description": "Viewport y coordinate for click/move (optional scroll anchor)"
                },
                "button": {
                    "type": "string",
                    "enum": ["left", "middle", "right"],
                    "description": "Mouse button for action=\"click\" (default left)"
                },
                "clicks": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": 3,
                    "description": "Click count for action=\"click\" (default 1; 2 = double-click)"
                },
                "text": {
                    "type": "string",
                    "description": "Text to insert into the focused element for action=\"type\""
                },
                "key": {
                    "type": "string",
                    "description": "Key name or single character for action=\"key\" (for example Enter, Tab, Escape, ArrowDown, a)"
                },
                "modifiers": {
                    "type": "array",
                    "items": {
                        "type": "string",
                        "enum": ["ctrl", "alt", "shift", "meta"]
                    },
                    "description": "Modifiers held for action=\"key\" (for example [\"ctrl\"] with key=\"a\")"
                },
                "delta_x": {
                    "type": "number",
                    "description": "Horizontal scroll delta in CSS pixels for action=\"scroll\""
                },
                "delta_y": {
                    "type": "number",
                    "description": "Vertical scroll delta in CSS pixels for action=\"scroll\" (positive scrolls down)"
                },
                "millis": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": 15000,
                    "description": "Pause duration for action=\"wait\" (default 1000)"
                },
                "width": {
                    "type": "integer",
                    "minimum": 200,
                    "maximum": 4096,
                    "description": "Viewport width in CSS pixels for action=\"resize\""
                },
                "height": {
                    "type": "integer",
                    "minimum": 200,
                    "maximum": 4096,
                    "description": "Viewport height in CSS pixels for action=\"resize\""
                },
                "path": {
                    "type": "string",
                    "description": "Repository-relative PNG output path for action=\"screenshot\"; omit to save automatically under .hilo/screenshots/"
                },
                "inline": {
                    "type": "boolean",
                    "description": "For action=\"screenshot\", return a capped PNG data URL instead of saving a file (default false)"
                },
                "max_chars": {
                    "type": "integer",
                    "minimum": 100,
                    "maximum": 30000,
                    "description": "Page text character budget for action=\"snapshot\" (default 8000)"
                }
            },
            "required": ["action"]
        })
    }

    fn risk(&self, args: &Value) -> Risk {
        match action_name(args).as_str() {
            "click" | "move" | "type" | "key" | "scroll" => Risk::External,
            "screenshot" if !screenshot_inline(args) => Risk::RepositoryWrite,
            _ => Risk::ReadOnly,
        }
    }

    fn approval_preview(&self, _ctx: &ToolContext, args: &Value) -> Option<String> {
        let action = action_name(args);
        let preview = match action.as_str() {
            "navigate" => {
                let url = args.get("url").and_then(Value::as_str).unwrap_or("?");
                format!("navigate Chrome to {url}")
            }
            "snapshot" => "read visible page text and interactive elements".to_string(),
            "screenshot" if screenshot_inline(args) => {
                "capture browser screenshot as inline PNG data".to_string()
            }
            "screenshot" => match screenshot_path(args) {
                Some(path) => format!("capture browser screenshot and save to {path}"),
                None => format!("capture browser screenshot and save under {AUTO_SCREENSHOT_DIR}/"),
            },
            "click" => {
                let button = args.get("button").and_then(Value::as_str).unwrap_or("left");
                let clicks = args.get("clicks").and_then(Value::as_u64).unwrap_or(1);
                format!(
                    "click {button} at ({}, {}) x{clicks}",
                    args.get("x").and_then(Value::as_f64).unwrap_or(f64::NAN),
                    args.get("y").and_then(Value::as_f64).unwrap_or(f64::NAN)
                )
            }
            "move" => format!(
                "move browser pointer to ({}, {})",
                args.get("x").and_then(Value::as_f64).unwrap_or(f64::NAN),
                args.get("y").and_then(Value::as_f64).unwrap_or(f64::NAN)
            ),
            "type" => {
                let text = args.get("text").and_then(Value::as_str).unwrap_or("");
                let length = text.chars().count();
                let sample: String = text.chars().take(80).collect();
                let suffix = if length > 80 { "…" } else { "" };
                format!("type {length} characters into the focused element: {sample}{suffix}")
            }
            "key" => {
                let key = args.get("key").and_then(Value::as_str).unwrap_or("?");
                match parse_modifiers(args) {
                    Ok(modifiers) if !modifiers.is_empty() => {
                        format!("press {} in browser", key_chord(&modifiers, key))
                    }
                    _ => format!("press {key} in browser"),
                }
            }
            "scroll" => format!(
                "scroll browser by delta ({}, {})",
                args.get("delta_x").and_then(Value::as_f64).unwrap_or(0.0),
                args.get("delta_y").and_then(Value::as_f64).unwrap_or(0.0)
            ),
            "wait" => format!(
                "wait {} ms in browser",
                args.get("millis")
                    .and_then(Value::as_u64)
                    .unwrap_or(DEFAULT_WAIT_MILLIS)
            ),
            "back" => "navigate Chrome back in history".to_string(),
            "forward" => "navigate Chrome forward in history".to_string(),
            "reload" => "reload the current browser page".to_string(),
            "resize" => format!(
                "resize browser viewport to {}x{}",
                args.get("width").and_then(Value::as_u64).unwrap_or(0),
                args.get("height").and_then(Value::as_u64).unwrap_or(0)
            ),
            "close" => "close the browser session".to_string(),
            other => format!("computer use action: {other}"),
        };
        Some(preview)
    }

    async fn execute(&self, ctx: &ToolContext, args: Value) -> ToolOutcome {
        let action = match parse_computer_action(&args) {
            Ok(action) => action,
            Err(error) => return ToolOutcome::error(format!("computer_use: {error}")),
        };

        let screenshot_target = if matches!(action, ComputerAction::Screenshot) {
            match screenshot_target(ctx, &args) {
                Ok(path) => path,
                Err(error) => return ToolOutcome::error(format!("computer_use: {error}")),
            }
        } else {
            None
        };

        let observation = match self.backend.execute(action).await {
            Ok(observation) => observation,
            Err(error) => return ToolOutcome::error(format!("computer_use: {error}")),
        };

        match format_observation(ctx, &observation, screenshot_target.as_deref()) {
            Ok(output) => ToolOutcome::ok(ctx.truncate(output.trim_end())),
            Err(error) => ToolOutcome::error(format!("computer_use: {error}")),
        }
    }
}

fn action_name(args: &Value) -> String {
    args.get("action")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase()
}

fn screenshot_path(args: &Value) -> Option<&str> {
    args.get("path")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|path| !path.is_empty())
}

fn screenshot_inline(args: &Value) -> bool {
    args.get("inline").and_then(Value::as_bool).unwrap_or(false)
}

fn auto_screenshot_path(ctx: &ToolContext) -> std::result::Result<PathBuf, String> {
    let sequence = SCREENSHOT_COUNTER.fetch_add(1, Ordering::Relaxed) + 1;
    let raw = format!(
        "{AUTO_SCREENSHOT_DIR}/screenshot-{}-{sequence:04}.png",
        chrono::Utc::now().format("%Y%m%d-%H%M%S-%3f")
    );
    let path = ctx.resolve_for_write(&raw)?;
    if path.is_dir() {
        return Err(format!("'{raw}' is a directory"));
    }
    Ok(path)
}

fn screenshot_target(
    ctx: &ToolContext,
    args: &Value,
) -> std::result::Result<Option<PathBuf>, String> {
    let inline = match args.get("inline") {
        None | Some(Value::Null) => false,
        Some(Value::Bool(value)) => *value,
        Some(_) => return Err("'inline' must be a boolean".into()),
    };
    let path_arg = args.get("path");
    if inline {
        if path_arg.is_some_and(|value| !value.is_null()) {
            return Err("'path' cannot be combined with 'inline=true'".into());
        }
        return Ok(None);
    }
    match path_arg {
        None | Some(Value::Null) => Ok(Some(auto_screenshot_path(ctx)?)),
        Some(Value::String(raw)) if raw.trim().is_empty() => {
            Err("'path' must not be empty when provided".into())
        }
        Some(Value::String(raw)) => {
            let path = ctx.resolve_for_write(raw)?;
            if path.is_dir() {
                return Err(format!("'{}' is a directory", raw.trim()));
            }
            Ok(Some(path))
        }
        Some(_) => Err("'path' must be a string".into()),
    }
}

fn ensure_auto_screenshot_ignored(dir: &Path) {
    let ignore = dir.join(".gitignore");
    if !ignore.exists() {
        let _ = std::fs::write(ignore, "*\n");
    }
}

fn prune_auto_screenshots(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut files: Vec<PathBuf> = entries
        .filter_map(std::result::Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.is_file()
                && path.extension().and_then(|ext| ext.to_str()) == Some("png")
                && path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.starts_with("screenshot-"))
        })
        .collect();
    if files.len() <= MAX_AUTO_SCREENSHOTS {
        return;
    }
    files.sort();
    let remove_count = files.len() - MAX_AUTO_SCREENSHOTS;
    for path in files.into_iter().take(remove_count) {
        let _ = std::fs::remove_file(path);
    }
}

fn required_f64(args: &Value, key: &str, action: &str) -> std::result::Result<f64, String> {
    let value = args
        .get(key)
        .and_then(Value::as_f64)
        .ok_or_else(|| format!("action '{action}' requires numeric '{key}'"))?;
    if !value.is_finite() {
        return Err(format!("'{key}' must be a finite number"));
    }
    Ok(value)
}

fn optional_f64(args: &Value, key: &str) -> std::result::Result<Option<f64>, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => {
            let number = value
                .as_f64()
                .ok_or_else(|| format!("'{key}' must be a number"))?;
            if !number.is_finite() {
                return Err(format!("'{key}' must be a finite number"));
            }
            Ok(Some(number))
        }
    }
}

fn parse_button(args: &Value) -> std::result::Result<MouseButton, String> {
    match args
        .get("button")
        .and_then(Value::as_str)
        .unwrap_or("left")
        .trim()
        .to_ascii_lowercase()
        .as_str()
    {
        "left" => Ok(MouseButton::Left),
        "middle" => Ok(MouseButton::Middle),
        "right" => Ok(MouseButton::Right),
        other => Err(format!(
            "unknown mouse button '{other}'; expected left, middle, or right"
        )),
    }
}

fn parse_modifiers(args: &Value) -> std::result::Result<Vec<KeyModifier>, String> {
    let Some(value) = args.get("modifiers") else {
        return Ok(Vec::new());
    };
    if value.is_null() {
        return Ok(Vec::new());
    }
    let values = value
        .as_array()
        .ok_or_else(|| "'modifiers' must be an array of strings".to_string())?;
    let mut modifiers = Vec::new();
    for value in values {
        let name = value
            .as_str()
            .ok_or_else(|| "'modifiers' must be an array of strings".to_string())?
            .trim()
            .to_ascii_lowercase();
        let modifier = match name.as_str() {
            "alt" | "option" => KeyModifier::Alt,
            "ctrl" | "control" => KeyModifier::Control,
            "meta" | "cmd" | "command" | "super" | "win" | "windows" => KeyModifier::Meta,
            "shift" => KeyModifier::Shift,
            other => {
                return Err(format!(
                    "unknown modifier '{other}'; expected ctrl, alt, shift, or meta"
                ));
            }
        };
        if !modifiers.contains(&modifier) {
            modifiers.push(modifier);
        }
    }
    Ok(modifiers)
}

fn key_chord(modifiers: &[KeyModifier], key: &str) -> String {
    let mut parts: Vec<&str> = modifiers
        .iter()
        .map(|modifier| match modifier {
            KeyModifier::Alt => "Alt",
            KeyModifier::Control => "Ctrl",
            KeyModifier::Meta => "Meta",
            KeyModifier::Shift => "Shift",
        })
        .collect();
    parts.push(key);
    parts.join("+")
}

fn parse_computer_action(args: &Value) -> std::result::Result<ComputerAction, String> {
    let action = args
        .get("action")
        .and_then(Value::as_str)
        .map(|value| value.trim().to_ascii_lowercase())
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            format!("missing required 'action' argument (one of: {COMPUTER_ACTIONS})")
        })?;
    match action.as_str() {
        "navigate" => {
            let url = args
                .get("url")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|url| !url.is_empty())
                .ok_or_else(|| "action 'navigate' requires a non-empty 'url'".to_string())?;
            validate_url(url).map_err(|error| error.to_string())?;
            Ok(ComputerAction::Navigate {
                url: url.to_string(),
            })
        }
        "snapshot" => {
            let max_chars = args
                .get("max_chars")
                .and_then(Value::as_u64)
                .map(|value| value as usize)
                .unwrap_or(hilo_web_v2::computer::DEFAULT_SNAPSHOT_CHARS)
                .clamp(100, MAX_SNAPSHOT_CHARS);
            Ok(ComputerAction::Snapshot { max_chars })
        }
        "screenshot" => Ok(ComputerAction::Screenshot),
        "click" => Ok(ComputerAction::Click {
            x: required_f64(args, "x", "click")?,
            y: required_f64(args, "y", "click")?,
            button: parse_button(args)?,
            clicks: args
                .get("clicks")
                .and_then(Value::as_u64)
                .map(|value| value as u32)
                .unwrap_or(1)
                .clamp(1, 3),
        }),
        "move" => Ok(ComputerAction::Move {
            x: required_f64(args, "x", "move")?,
            y: required_f64(args, "y", "move")?,
        }),
        "type" => {
            let text = args
                .get("text")
                .and_then(Value::as_str)
                .ok_or_else(|| "action 'type' requires string 'text'".to_string())?;
            if text.is_empty() {
                return Err("action 'type' requires non-empty 'text'".into());
            }
            Ok(ComputerAction::Type {
                text: text.to_string(),
            })
        }
        "key" => {
            let key = args
                .get("key")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|key| !key.is_empty())
                .ok_or_else(|| "action 'key' requires a non-empty 'key'".to_string())?;
            if key.chars().count() > 40 {
                return Err("'key' is too long".into());
            }
            Ok(ComputerAction::Key {
                key: key.to_string(),
                modifiers: parse_modifiers(args)?,
            })
        }
        "scroll" => {
            let delta_x = optional_f64(args, "delta_x")?.unwrap_or(0.0);
            let delta_y = optional_f64(args, "delta_y")?.unwrap_or(0.0);
            if delta_x == 0.0 && delta_y == 0.0 {
                return Err("action 'scroll' requires non-zero 'delta_x' or 'delta_y'".into());
            }
            Ok(ComputerAction::Scroll {
                x: optional_f64(args, "x")?,
                y: optional_f64(args, "y")?,
                delta_x,
                delta_y,
            })
        }
        "wait" => Ok(ComputerAction::Wait {
            millis: args
                .get("millis")
                .and_then(Value::as_u64)
                .unwrap_or(DEFAULT_WAIT_MILLIS)
                .clamp(1, MAX_WAIT_MILLIS),
        }),
        "back" => Ok(ComputerAction::Back),
        "forward" => Ok(ComputerAction::Forward),
        "reload" => Ok(ComputerAction::Reload),
        "resize" => {
            let width = args
                .get("width")
                .and_then(Value::as_u64)
                .ok_or_else(|| "action 'resize' requires integer 'width'".to_string())?
                .clamp(200, 4096) as u32;
            let height = args
                .get("height")
                .and_then(Value::as_u64)
                .ok_or_else(|| "action 'resize' requires integer 'height'".to_string())?
                .clamp(200, 4096) as u32;
            Ok(ComputerAction::Resize { width, height })
        }
        "close" => Ok(ComputerAction::Close),
        other => Err(format!(
            "unknown action '{other}' (expected one of: {COMPUTER_ACTIONS})"
        )),
    }
}

fn format_observation(
    ctx: &ToolContext,
    observation: &ComputerObservation,
    screenshot_target: Option<&Path>,
) -> std::result::Result<String, String> {
    let mut output = String::new();
    if let Some(notice) = &observation.notice {
        output.push_str(notice);
        output.push('\n');
    }

    if let Some(snapshot) = &observation.snapshot {
        output.push_str(&format!(
            "URL: {}\nTitle: {}\nViewport: {}x{} (scroll {}, {})\n",
            snapshot.url,
            snapshot.title,
            snapshot.viewport_width,
            snapshot.viewport_height,
            snapshot.scroll_x,
            snapshot.scroll_y
        ));
        output.push_str("\nPage text:\n");
        let text = snapshot.text.trim_end();
        if text.trim().is_empty() {
            output.push_str("(no visible text)\n");
        } else {
            output.push_str(text);
            output.push('\n');
        }
        if snapshot.text_truncated {
            output.push_str("[page text truncated; use max_chars or scroll for more]\n");
        }
        output.push_str("\nInteractive elements (click x,y are viewport coordinates):\n");
        if snapshot.elements.is_empty() {
            output.push_str("(none found in the current viewport)\n");
        } else {
            for element in &snapshot.elements {
                output.push_str(&format!("#{} <{}>", element.index, element.tag));
                if !element.role.is_empty() {
                    output.push_str(&format!(" role={}", element.role));
                }
                output.push_str(&format!(
                    " \"{}\" at ({},{}) {}x{}",
                    element.text, element.x, element.y, element.width, element.height
                ));
                if element.focused {
                    output.push_str(" [focused]");
                }
                if let Some(href) = &element.href {
                    output.push_str(&format!(" href={href}"));
                }
                output.push('\n');
            }
        }
    } else if !observation.url.is_empty() {
        output.push_str(&format!(
            "URL: {}\nTitle: {}\nViewport: {}x{} (scroll {}, {})\n",
            observation.url,
            observation.title,
            observation.viewport_width,
            observation.viewport_height,
            observation.scroll_x,
            observation.scroll_y
        ));
    }

    if let Some(data) = &observation.screenshot_base64 {
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(data)
            .map_err(|error| format!("screenshot returned invalid base64: {error}"))?;
        if let Some(path) = screenshot_target {
            if let Some(parent) = path.parent()
                && let Err(error) = std::fs::create_dir_all(parent)
            {
                return Err(format!(
                    "cannot create screenshot directory '{}': {error}",
                    parent.display()
                ));
            }
            let auto_dir = ctx.working_dir.join(AUTO_SCREENSHOT_DIR);
            let is_auto = path.parent() == Some(auto_dir.as_path());
            if is_auto && let Some(parent) = path.parent() {
                ensure_auto_screenshot_ignored(parent);
            }
            std::fs::write(path, &bytes).map_err(|error| {
                format!("cannot write screenshot '{}': {error}", path.display())
            })?;
            if is_auto && let Some(parent) = path.parent() {
                prune_auto_screenshots(parent);
            }
            let relative = path.strip_prefix(&ctx.working_dir).unwrap_or(path);
            output.push_str(&format!(
                "\nSaved screenshot ({} bytes, {}x{}) to {}\n",
                bytes.len(),
                observation.viewport_width,
                observation.viewport_height,
                relative.display()
            ));
        } else {
            if bytes.len() > MAX_INLINE_SCREENSHOT_BYTES {
                return Err(format!(
                    "inline screenshot is {} bytes, exceeding the {} KiB cap; use `path` or omit `inline` to save it under {AUTO_SCREENSHOT_DIR}/",
                    bytes.len(),
                    MAX_INLINE_SCREENSHOT_BYTES / 1024
                ));
            }
            let inline = format!(
                "\nScreenshot (PNG data URL, {} bytes):\ndata:image/png;base64,{}\n",
                bytes.len(),
                data
            );
            if output.len() + inline.len() > ctx.max_output_bytes {
                return Err(format!(
                    "inline screenshot would exceed max_tool_output_bytes ({}); save it to a file instead",
                    ctx.max_output_bytes
                ));
            }
            output.push_str(&inline);
        }
    }

    if output.trim().is_empty() {
        output.push_str("(no page state)\n");
    }
    Ok(output)
}
