//! Tool adapter for the accessibility-first desktop backend.
//!
//! [`DesktopUseTool`] wraps [`hilo_desktop::DesktopBackend`]. It validates
//! arguments, classifies risk, saves screenshots, and formats observations;
//! all macOS Accessibility/CoreGraphics logic lives in `hilo-desktop`.
//!
//! This first MVP is read-only: `permissions`, `request_permissions`,
//! `list_windows`, `observe`, and `screenshot`. There are no
//! click/type/key/scroll actions yet.

use std::{
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

use async_trait::async_trait;
use serde_json::{Value, json};

use hilo_desktop::{
    DEFAULT_MAX_CHARS, DEFAULT_MAX_ELEMENTS, DesktopBackend, Element, MAX_CHARS, MAX_ELEMENTS,
    Observation, ObserveOptions, PermissionRequest, Permissions, WindowInfo,
};

use super::types::{Risk, Tool, ToolContext, ToolOutcome};

const DESKTOP_ACTIONS: &str = "permissions, request_permissions, list_windows, observe, screenshot";
const PRIVATE_SCREENSHOT_SUBDIR: &str = "desktop/screenshots";
const MAX_AUTO_SCREENSHOTS: usize = 50;
static SCREENSHOT_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Read-only desktop observation and window screenshots.
pub struct DesktopUseTool {
    backend: Arc<dyn DesktopBackend>,
    screenshot_dir: PathBuf,
}

impl DesktopUseTool {
    /// Build the tool from a backend and the private directory used for
    /// automatic window screenshots (normally `<Hilo data dir>/desktop/screenshots`).
    pub fn new(backend: Arc<dyn DesktopBackend>, screenshot_dir: impl Into<PathBuf>) -> Self {
        Self {
            backend,
            screenshot_dir: screenshot_dir.into(),
        }
    }
}

#[async_trait]
impl Tool for DesktopUseTool {
    fn name(&self) -> &str {
        "desktop_use"
    }

    fn description(&self) -> &str {
        "Observe native desktop windows through the macOS Accessibility API (read-only MVP). \
         Start with action=\"permissions\" to check required macOS permissions; if a permission \
         is missing, use action=\"request_permissions\" to trigger the macOS permission prompt \
         for only the missing permissions (previously denied apps must be enabled manually in \
         System Settings). Then action=\"list_windows\" to get on-screen window IDs, app names, \
         titles, PIDs, and screen-point bounds. Use action=\"observe\" with window_id to read \
         visible static text and interactive elements (roles, labels, values, bounds, supported \
         actions) without clicking or typing. Use action=\"screenshot\" with window_id to save a \
         PNG under the private Hilo data directory (or a repository-relative path). Missing \
         permissions or unresponsive apps return recoverable errors. This MVP cannot click, \
         type, or scroll."
    }

    fn parameters(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "action": {
                    "type": "string",
                    "enum": ["permissions", "request_permissions", "list_windows", "observe", "screenshot"],
                    "description": "Desktop operation to perform"
                },
                "app": {
                    "type": "string",
                    "description": "Optional case-insensitive app-name filter for action=\"list_windows\""
                },
                "window_id": {
                    "type": "integer",
                    "minimum": 1,
                    "description": "CoreGraphics window ID from list_windows, for observe/screenshot"
                },
                "max_elements": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": MAX_ELEMENTS,
                    "description": "Interactive element budget for action=\"observe\" (default 120, max 300)"
                },
                "max_chars": {
                    "type": "integer",
                    "minimum": 100,
                    "maximum": MAX_CHARS,
                    "description": "Visible-text character budget for action=\"observe\" (default 8000, max 30000)"
                },
                "path": {
                    "type": "string",
                    "description": "Repository-relative PNG output path for action=\"screenshot\"; omit to save in the private Hilo data directory"
                }
            },
            "required": ["action"]
        })
    }

    fn risk(&self, args: &Value) -> Risk {
        match action_name(args).as_str() {
            "permissions" | "list_windows" => Risk::ReadOnly,
            _ => Risk::External,
        }
    }

    fn approval_preview(&self, _ctx: &ToolContext, args: &Value) -> Option<String> {
        let action = action_name(args);
        let preview = match action.as_str() {
            "permissions" => {
                "check desktop Accessibility and Screen Recording permissions".to_string()
            }
            "request_permissions" => {
                "trigger macOS permission prompts for missing Accessibility and Screen \
                 Recording access (may open System Settings)"
                    .to_string()
            }
            "list_windows" => match app_filter(args) {
                Ok(Some(app)) => format!("list on-screen desktop windows for app matching '{app}'"),
                _ => "list on-screen desktop windows".to_string(),
            },
            "observe" => format!(
                "read the accessibility tree of desktop window #{}",
                args.get("window_id")
                    .and_then(Value::as_u64)
                    .map(|id| id.to_string())
                    .unwrap_or_else(|| "?".into())
            ),
            "screenshot" => {
                let window = args
                    .get("window_id")
                    .and_then(Value::as_u64)
                    .map(|id| id.to_string())
                    .unwrap_or_else(|| "?".into());
                match screenshot_path(args) {
                    Some(path) => {
                        format!("capture desktop window #{window} as PNG and save to {path}")
                    }
                    None => format!(
                        "capture desktop window #{window} as PNG and save in the private Hilo \
                         data directory ({PRIVATE_SCREENSHOT_SUBDIR}/)"
                    ),
                }
            }
            other => format!("desktop action: {other}"),
        };
        Some(preview)
    }

    async fn execute(&self, ctx: &ToolContext, args: Value) -> ToolOutcome {
        let action = action_name(&args);
        match action.as_str() {
            "permissions" => match self.backend.permissions().await {
                Ok(permissions) => ToolOutcome::ok(format_permissions(permissions)),
                Err(error) => ToolOutcome::error(format!("desktop_use: {error}")),
            },
            "request_permissions" => match self.backend.request_permissions().await {
                Ok(request) => ToolOutcome::ok(format_permission_request(request)),
                Err(error) => ToolOutcome::error(format!("desktop_use: {error}")),
            },
            "list_windows" => {
                let filter = match app_filter(&args) {
                    Ok(filter) => filter,
                    Err(error) => return ToolOutcome::error(format!("desktop_use: {error}")),
                };
                match self.backend.list_windows().await {
                    Ok(windows) => {
                        ToolOutcome::ok(ctx.truncate(&format_windows(&windows, filter.as_deref())))
                    }
                    Err(error) => ToolOutcome::error(format!("desktop_use: {error}")),
                }
            }
            "observe" => {
                let window_id = match required_window_id(&args, "observe") {
                    Ok(id) => id,
                    Err(error) => return ToolOutcome::error(format!("desktop_use: {error}")),
                };
                let options = match observe_options(&args) {
                    Ok(options) => options,
                    Err(error) => return ToolOutcome::error(format!("desktop_use: {error}")),
                };
                match self.backend.observe(window_id, options).await {
                    Ok(observation) => {
                        ToolOutcome::ok(ctx.truncate(&format_observation(&observation)))
                    }
                    Err(error) => ToolOutcome::error(format!("desktop_use: {error}")),
                }
            }
            "screenshot" => {
                let window_id = match required_window_id(&args, "screenshot") {
                    Ok(id) => id,
                    Err(error) => return ToolOutcome::error(format!("desktop_use: {error}")),
                };
                let target = match screenshot_target(ctx, &args, &self.screenshot_dir) {
                    Ok(target) => target,
                    Err(error) => return ToolOutcome::error(format!("desktop_use: {error}")),
                };
                let bytes = match self.backend.screenshot(window_id).await {
                    Ok(bytes) => bytes,
                    Err(error) => return ToolOutcome::error(format!("desktop_use: {error}")),
                };
                if let Err(error) = save_screenshot(&target.path, &bytes, target.private) {
                    return ToolOutcome::error(format!(
                        "desktop_use: failed to save screenshot: {error}"
                    ));
                }
                if target.private
                    && let Some(dir) = target.path.parent()
                {
                    prune_auto_screenshots(dir);
                }
                ToolOutcome::ok(format!(
                    "Saved desktop screenshot ({} bytes, window #{window_id}) to {}",
                    bytes.len(),
                    target.display
                ))
            }
            "" => ToolOutcome::error("desktop_use: missing required 'action' argument"),
            other => ToolOutcome::error(format!(
                "desktop_use: unknown action '{other}'; expected one of: {DESKTOP_ACTIONS}"
            )),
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

fn app_filter(args: &Value) -> std::result::Result<Option<String>, String> {
    match args.get("app") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(raw)) => {
            let trimmed = raw.trim();
            Ok((!trimmed.is_empty()).then(|| trimmed.to_string()))
        }
        Some(_) => Err("'app' must be a string".into()),
    }
}

fn required_window_id(args: &Value, action: &str) -> std::result::Result<u64, String> {
    let Some(value) = args.get("window_id") else {
        return Err(format!("action '{action}' requires integer 'window_id'"));
    };
    if value.is_null() {
        return Err(format!("action '{action}' requires integer 'window_id'"));
    }
    let id = value
        .as_u64()
        .ok_or_else(|| format!("action '{action}' requires integer 'window_id'"))?;
    if id == 0 {
        return Err("'window_id' must be a positive integer".into());
    }
    Ok(id)
}

fn observe_options(args: &Value) -> std::result::Result<ObserveOptions, String> {
    let max_elements = optional_budget(
        args,
        "max_elements",
        DEFAULT_MAX_ELEMENTS,
        MAX_ELEMENTS,
        "max_elements",
    )?;
    let max_chars = optional_budget(args, "max_chars", DEFAULT_MAX_CHARS, MAX_CHARS, "max_chars")?;
    Ok(ObserveOptions {
        max_elements,
        max_chars,
    })
}

fn optional_budget(
    args: &Value,
    key: &str,
    default: usize,
    max: usize,
    label: &str,
) -> std::result::Result<usize, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(default),
        Some(value) => {
            let budget = value
                .as_u64()
                .ok_or_else(|| format!("'{key}' must be a positive integer"))?;
            if budget == 0 {
                return Err(format!("'{label}' must be at least 1"));
            }
            Ok((budget as usize).min(max))
        }
    }
}

fn screenshot_path(args: &Value) -> Option<&str> {
    args.get("path")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|path| !path.is_empty())
}

struct ScreenshotTarget {
    path: PathBuf,
    display: String,
    private: bool,
}

fn screenshot_target(
    ctx: &ToolContext,
    args: &Value,
    screenshot_dir: &Path,
) -> std::result::Result<ScreenshotTarget, String> {
    match args.get("path") {
        None | Some(Value::Null) => {
            let path = auto_screenshot_path(screenshot_dir);
            let display = path.display().to_string();
            Ok(ScreenshotTarget {
                path,
                display,
                private: true,
            })
        }
        Some(Value::String(raw)) if raw.trim().is_empty() => {
            Err("'path' must not be empty when provided".into())
        }
        Some(Value::String(raw)) => {
            let trimmed = raw.trim();
            let path = ctx.resolve_for_write(trimmed)?;
            if path.is_dir() {
                return Err(format!("'{trimmed}' is a directory"));
            }
            Ok(ScreenshotTarget {
                path,
                display: trimmed.to_string(),
                private: false,
            })
        }
        Some(_) => Err("'path' must be a string".into()),
    }
}

fn auto_screenshot_path(dir: &Path) -> PathBuf {
    let sequence = SCREENSHOT_COUNTER.fetch_add(1, Ordering::Relaxed) + 1;
    let name = format!(
        "screenshot-{}-{sequence:04}.png",
        chrono::Utc::now().format("%Y%m%d-%H%M%S-%3f")
    );
    dir.join(name)
}

fn save_screenshot(path: &Path, bytes: &[u8], private: bool) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
        if private {
            restrict_permissions(parent, 0o700)?;
        }
    }
    fs::write(path, bytes)?;
    if private {
        restrict_permissions(path, 0o600)?;
    }
    Ok(())
}

#[cfg(unix)]
fn restrict_permissions(path: &Path, mode: u32) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(mode))
}

#[cfg(not(unix))]
fn restrict_permissions(_path: &Path, _mode: u32) -> std::io::Result<()> {
    Ok(())
}

fn prune_auto_screenshots(dir: &Path) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut files: Vec<PathBuf> = entries
        .filter_map(std::result::Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.is_file()
                && path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.starts_with("screenshot-") && name.ends_with(".png"))
        })
        .collect();
    if files.len() <= MAX_AUTO_SCREENSHOTS {
        return;
    }
    files.sort();
    let remove_count = files.len() - MAX_AUTO_SCREENSHOTS;
    for path in files.into_iter().take(remove_count) {
        let _ = fs::remove_file(path);
    }
}

fn format_permissions(permissions: Permissions) -> String {
    let status = |granted: bool| if granted { "granted" } else { "NOT granted" };
    let mut output = format!(
        "Accessibility: {}\nScreen Recording: {}",
        status(permissions.accessibility),
        status(permissions.screen_recording)
    );
    if !permissions.accessibility || !permissions.screen_recording {
        output.push_str(
            "\nGrant missing permissions to the terminal or app running Hilo in \
             System Settings > Privacy & Security, then retry.",
        );
        if !permissions.accessibility {
            output.push_str("\n- Accessibility: required to read window accessibility trees.");
        }
        if !permissions.screen_recording {
            output.push_str("\n- Screen Recording: required for window screenshots.");
        }
    }
    output
}

fn format_permission_request(request: PermissionRequest) -> String {
    let mut output = format_permissions(request.permissions);
    if !request.accessibility_prompted && !request.screen_recording_prompted {
        output.push_str(
            "\nAll required desktop permissions are already granted; no prompts were shown.",
        );
        return output;
    }

    output.push_str("\nRequested macOS permission prompts for:");
    if request.accessibility_prompted {
        output.push_str(
            "\n- Accessibility: prompt requested. Enable the terminal or app running Hilo in \
             System Settings > Privacy & Security > Accessibility, then retry \
             action=\"permissions\".",
        );
    }
    if request.screen_recording_prompted {
        output.push_str(
            "\n- Screen Recording: prompt requested. Enable the terminal or app running Hilo in \
             System Settings > Privacy & Security > Screen Recording, then retry \
             action=\"permissions\". macOS may require restarting Hilo/terminal before \
             screenshots work.",
        );
    }
    if !request.permissions.accessibility && !request.accessibility_prompted {
        output.push_str(
            "\n- Accessibility was previously denied and cannot be re-prompted; enable it in \
             System Settings > Privacy & Security > Accessibility.",
        );
    }
    if !request.permissions.screen_recording && !request.screen_recording_prompted {
        output.push_str(
            "\n- Screen Recording was previously denied and cannot be re-prompted; enable it in \
             System Settings > Privacy & Security > Screen Recording.",
        );
    }
    output.push_str("\nIf no prompt appeared, grant the missing permissions manually in System Settings > Privacy & Security.");
    output
}

fn format_windows(windows: &[WindowInfo], app_filter: Option<&str>) -> String {
    let filtered: Vec<&WindowInfo> = windows
        .iter()
        .filter(|window| {
            app_filter.is_none_or(|needle| {
                window
                    .app
                    .to_ascii_lowercase()
                    .contains(&needle.to_ascii_lowercase())
            })
        })
        .collect();
    if filtered.is_empty() {
        return match app_filter {
            Some(filter) => {
                format!("No on-screen desktop windows found for app matching '{filter}'.")
            }
            None => "No on-screen desktop windows found.".to_string(),
        };
    }
    let mut output = format!("On-screen desktop windows ({}):", filtered.len());
    for window in filtered {
        let title = if window.title.trim().is_empty() {
            "(untitled)"
        } else {
            window.title.trim()
        };
        output.push_str(&format!(
            "\n#{}  {} — {}  pid={}  bounds=({:.0},{:.0}) {:.0}x{:.0}",
            window.id,
            window.app.trim(),
            title,
            window.pid,
            window.bounds.x,
            window.bounds.y,
            window.bounds.width,
            window.bounds.height
        ));
    }
    output
}

fn format_observation(observation: &Observation) -> String {
    let window = &observation.window;
    let title = if window.title.trim().is_empty() {
        "(untitled)"
    } else {
        window.title.trim()
    };
    let mut output = format!(
        "Window #{}: {} — {} (pid {})\nBounds: ({:.0},{:.0}) {:.0}x{:.0} (screen points, top-left origin)",
        window.id,
        window.app.trim(),
        title,
        window.pid,
        window.bounds.x,
        window.bounds.y,
        window.bounds.width,
        window.bounds.height
    );

    output.push_str("\nVisible text:");
    if observation.text.is_empty() {
        output.push_str("\n(no visible text)");
    } else {
        for line in observation.text.lines() {
            output.push('\n');
            output.push_str(line);
        }
    }
    if observation.text_truncated {
        output.push_str("\n[visible text truncated]");
    }

    output.push_str(&format!(
        "\nInteractive elements: {}{}",
        observation.elements.len(),
        if observation.elements_truncated {
            " (truncated)"
        } else {
            ""
        }
    ));
    if observation.elements.is_empty() {
        output.push_str("\n(none)");
    } else {
        for element in &observation.elements {
            output.push('\n');
            output.push_str(&format_element(element));
        }
    }
    output
}

fn format_element(element: &Element) -> String {
    let mut line = format!(
        "#{} <{}> \"{}\"",
        element.index,
        element.role,
        single_line(&element.label)
    );
    if let Some(value) = &element.value {
        line.push_str(&format!(" value=\"{}\"", single_line(value)));
    }
    match element.bounds {
        Some(bounds) => line.push_str(&format!(
            " at ({:.0},{:.0}) {:.0}x{:.0}",
            bounds.x, bounds.y, bounds.width, bounds.height
        )),
        None => line.push_str(" at unknown"),
    }
    if element.focused {
        line.push_str(" [focused]");
    }
    if !element.enabled {
        line.push_str(" [disabled]");
    }
    if !element.actions.is_empty() {
        line.push_str(&format!(" actions=[{}]", element.actions.join(",")));
    }
    line
}

fn single_line(text: &str) -> String {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .replace('"', "\\\"")
}
