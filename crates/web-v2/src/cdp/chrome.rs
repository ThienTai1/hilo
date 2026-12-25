//! Chrome/Chromium process lifecycle for CDP.
//!
//! Launches a headless browser with `--remote-debugging-port=0`, discovers the
//! assigned port and browser WebSocket path from the `DevToolsActivePort` file
//! Chrome writes into its user-data dir, and guarantees the process and the
//! temporary profile directory are cleaned up.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use tokio::process::{Child, Command};

use crate::error::{Result, WebError};

/// Settings that control how the browser process is started.
#[derive(Debug, Clone)]
pub struct ChromeConfig {
    /// Explicit Chrome/Chromium executable. When `None`, a well-known location
    /// or a `PATH` lookup is used.
    pub chrome_path: Option<String>,
    /// Run without a visible window (default for agents).
    pub headless: bool,
    /// How long to wait for Chrome to write `DevToolsActivePort`.
    pub launch_timeout: Duration,
    /// Pass `--no-sandbox`. Sometimes required in containers; off by default.
    pub no_sandbox: bool,
}

impl Default for ChromeConfig {
    fn default() -> Self {
        Self {
            chrome_path: None,
            headless: true,
            launch_timeout: Duration::from_secs(15),
            no_sandbox: false,
        }
    }
}

/// A launched Chrome process plus its CDP browser endpoint.
pub struct Chrome {
    child: Child,
    /// `ws://127.0.0.1:<port><path>` for the browser-level DevTools endpoint.
    pub browser_ws_url: String,
    user_data_dir: PathBuf,
    closed: bool,
}

impl Chrome {
    /// Launch Chrome and wait until its DevTools endpoint is reachable.
    pub async fn launch(config: &ChromeConfig) -> Result<Self> {
        let executable = find_chrome(config.chrome_path.as_deref())?;
        let user_data_dir = create_profile_dir()?;

        let mut command = Command::new(&executable);
        command
            .arg("--remote-debugging-port=0")
            .arg(format!("--user-data-dir={}", user_data_dir.display()))
            .arg("--no-first-run")
            .arg("--no-default-browser-check")
            .arg("--disable-gpu")
            .arg("--disable-dev-shm-usage")
            .arg("--disable-extensions")
            .arg("--disable-background-networking")
            // Without this, navigator.webdriver is true and search engines
            // serve bot challenges to the headless browser.
            .arg("--disable-blink-features=AutomationControlled")
            .arg("--mute-audio")
            .arg("about:blank")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        if config.headless {
            // `new` headless mode renders like the real browser (unlike the
            // legacy `--headless`), which matters for JS-heavy search pages.
            command.arg("--headless=new");
        }
        if config.no_sandbox {
            command.arg("--no-sandbox");
        }

        let child = command.spawn().map_err(|e| {
            WebError::Browser(format!("failed to launch '{}': {e}", executable.display()))
        })?;

        let (port, ws_path) =
            wait_for_devtools_endpoint(&user_data_dir, config.launch_timeout).await?;
        let browser_ws_url = format!("ws://127.0.0.1:{port}{ws_path}");
        Ok(Self {
            child,
            browser_ws_url,
            user_data_dir,
            closed: false,
        })
    }

    /// Kill the browser and remove the temporary profile directory. Safe to
    /// call more than once.
    pub async fn close(&mut self) {
        if self.closed {
            return;
        }
        self.closed = true;
        let _ = self.child.kill().await;
        let _ = self.child.wait().await;
        let _ = std::fs::remove_dir_all(&self.user_data_dir);
    }

    /// Whether the process has been shut down.
    pub fn is_closed(&self) -> bool {
        self.closed
    }
}

impl Drop for Chrome {
    fn drop(&mut self) {
        // Best-effort cleanup if `close` was never awaited. `kill_on_drop` on
        // the child signals the process; the profile dir removal may fail while
        // Chrome is still exiting, which is fine.
        if !self.closed {
            let _ = std::fs::remove_dir_all(&self.user_data_dir);
        }
    }
}

/// Locate a Chrome/Chromium-family executable.
pub fn find_chrome(explicit: Option<&str>) -> Result<PathBuf> {
    if let Some(path) = explicit.map(str::trim).filter(|p| !p.is_empty()) {
        let candidate = PathBuf::from(path);
        if candidate.is_file() {
            return Ok(candidate);
        }
        // Treat a bare name as a PATH lookup.
        if let Some(found) = which_on_path(path) {
            return Ok(found);
        }
        return Err(WebError::ChromeNotFound);
    }

    if let Ok(path) = std::env::var("CHROME_PATH") {
        let candidate = PathBuf::from(path.trim());
        if candidate.is_file() {
            return Ok(candidate);
        }
    }

    for candidate in well_known_paths() {
        if candidate.is_file() {
            return Ok(candidate);
        }
    }

    for name in [
        "google-chrome",
        "google-chrome-stable",
        "chromium",
        "chromium-browser",
        "brave-browser",
        "microsoft-edge",
        "chrome",
    ] {
        if let Some(found) = which_on_path(name) {
            return Ok(found);
        }
    }

    Err(WebError::ChromeNotFound)
}

fn which_on_path(name: &str) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        let candidate = dir.join(name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

fn well_known_paths() -> Vec<PathBuf> {
    let mut paths = vec![
        // macOS
        PathBuf::from("/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"),
        PathBuf::from("/Applications/Chromium.app/Contents/MacOS/Chromium"),
        PathBuf::from("/Applications/Google Chrome Canary.app/Contents/MacOS/Google Chrome Canary"),
        PathBuf::from("/Applications/Brave Browser.app/Contents/MacOS/Brave Browser"),
        // Linux
        PathBuf::from("/usr/bin/google-chrome"),
        PathBuf::from("/usr/bin/google-chrome-stable"),
        PathBuf::from("/usr/bin/chromium"),
        PathBuf::from("/usr/bin/chromium-browser"),
        PathBuf::from("/usr/bin/brave-browser"),
        PathBuf::from("/usr/bin/microsoft-edge"),
        PathBuf::from("/snap/bin/chromium"),
        PathBuf::from("/snap/bin/chromium.chromium"),
    ];
    if let Some(home) = std::env::var_os("HOME") {
        let home = PathBuf::from(home);
        paths.push(home.join(".cache/ms-playwright/chromium-1/chrome-linux/chrome"));
        paths.push(home.join("Library/Application Support/Google/ChromeChrome for Testing"));
    }
    paths
}

/// Poll `<user-data-dir>/DevToolsActivePort` until Chrome writes the port and
/// browser endpoint path. The file's first line is the port, second line is the
/// `/devtools/browser/<uuid>` path.
async fn wait_for_devtools_endpoint(
    user_data_dir: &Path,
    timeout: Duration,
) -> Result<(u16, String)> {
    let path = user_data_dir.join("DevToolsActivePort");
    let deadline = Instant::now() + timeout;
    loop {
        if let Ok(content) = std::fs::read_to_string(&path) {
            let mut lines = content.lines();
            if let Some(port_line) = lines.next()
                && let Ok(port) = port_line.trim().parse::<u16>()
            {
                let ws_path = lines.next().unwrap_or("").trim().to_string();
                if !ws_path.is_empty() && ws_path.starts_with('/') {
                    return Ok((port, ws_path));
                }
            }
        }
        if Instant::now() >= deadline {
            return Err(WebError::Browser(
                "timed out waiting for Chrome to open its DevTools endpoint".into(),
            ));
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

static PROFILE_COUNTER: AtomicU64 = AtomicU64::new(0);

fn create_profile_dir() -> Result<PathBuf> {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let n = PROFILE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("hilo-cdp-{}-{nanos}-{n}", std::process::id()));
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_explicit_executable_when_it_exists() {
        let dir = tempfile::tempdir().unwrap();
        let fake = dir.path().join("chrome");
        std::fs::write(&fake, b"#!/bin/sh\n").unwrap();
        let found = find_chrome(Some(fake.to_str().unwrap())).unwrap();
        assert_eq!(found, fake);
    }

    #[test]
    fn rejects_missing_explicit_executable() {
        assert!(find_chrome(Some("/nonexistent/chrome")).is_err());
    }

    #[test]
    fn profile_dirs_are_unique() {
        let a = create_profile_dir().unwrap();
        let b = create_profile_dir().unwrap();
        assert_ne!(a, b);
        assert!(a.exists());
        let _ = std::fs::remove_dir_all(&a);
        let _ = std::fs::remove_dir_all(&b);
    }

    #[tokio::test]
    async fn devtools_endpoint_parses_port_and_path() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("DevToolsActivePort"),
            "51234\n/devtools/browser/abc-123\n",
        )
        .unwrap();
        let (port, ws_path) = wait_for_devtools_endpoint(dir.path(), Duration::from_secs(1))
            .await
            .unwrap();
        assert_eq!(port, 51234);
        assert_eq!(ws_path, "/devtools/browser/abc-123");
    }

    #[tokio::test]
    async fn devtools_endpoint_times_out_when_missing() {
        let dir = tempfile::tempdir().unwrap();
        let result = wait_for_devtools_endpoint(dir.path(), Duration::from_millis(150)).await;
        assert!(result.is_err());
    }
}
