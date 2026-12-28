//! Window screenshot capture using the system `screencapture` utility.
//!
//! `screencapture -x -o -l<windowid>` captures one window without playing a
//! sound or drawing its shadow. It requires Screen Recording permission; we
//! check that first and return a clear error instead of letting the system
//! prompt appear in the middle of a tool call.

use std::fs;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use tokio::process::Command;
use tokio::time::timeout;

use crate::error::{DesktopError, Result};

use super::ffi::CGPreflightScreenCaptureAccess;
use super::windows;

const CAPTURE_TIMEOUT_SECS: u64 = 15;
const PNG_SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";
static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

pub async fn capture(window_id: u64) -> Result<Vec<u8>> {
    // SAFETY: CGPreflightScreenCaptureAccess takes no arguments and only reads
    // the current process's Screen Recording authorization.
    if !unsafe { CGPreflightScreenCaptureAccess() } {
        return Err(DesktopError::ScreenRecordingPermission);
    }

    let windows = tokio::task::spawn_blocking(windows::list_windows)
        .await
        .map_err(|error| {
            DesktopError::Screenshot(format!("window lookup task failed: {error}"))
        })??;
    if !windows.iter().any(|window| window.id == window_id) {
        return Err(DesktopError::WindowNotFound(window_id));
    }

    let output_path = temp_png_path();
    let window_arg = format!("-l{window_id}");
    let mut command = Command::new("/usr/sbin/screencapture");
    command
        .args(["-x", "-o", &window_arg])
        .arg(&output_path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true);

    let outcome = timeout(Duration::from_secs(CAPTURE_TIMEOUT_SECS), command.output()).await;
    let result = match outcome {
        Ok(Ok(output)) if output.status.success() => match fs::read(&output_path) {
            Ok(bytes) if bytes.starts_with(PNG_SIGNATURE) => Ok(bytes),
            Ok(bytes) if bytes.is_empty() => Err(DesktopError::Screenshot(
                "screencapture produced an empty PNG".into(),
            )),
            Ok(_) => Err(DesktopError::Screenshot(
                "screencapture output was not a PNG".into(),
            )),
            Err(error) => Err(DesktopError::Screenshot(format!(
                "screencapture finished but the PNG could not be read: {error}"
            ))),
        },
        Ok(Ok(output)) => {
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
            Err(DesktopError::Screenshot(if stderr.is_empty() {
                format!("screencapture exited with {}", output.status)
            } else {
                stderr
            }))
        }
        Ok(Err(error)) => Err(DesktopError::Screenshot(format!(
            "could not run /usr/sbin/screencapture: {error}"
        ))),
        Err(_) => Err(DesktopError::Timeout(CAPTURE_TIMEOUT_SECS)),
    };
    let _ = fs::remove_file(&output_path);
    result
}

fn temp_png_path() -> PathBuf {
    let sequence = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed) + 1;
    std::env::temp_dir().join(format!(
        "hilo-desktop-{}-{sequence:04}.png",
        std::process::id()
    ))
}
