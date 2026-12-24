use std::{path::Path, process::Stdio, time::Duration};

#[derive(Debug, Clone)]
pub struct ProcessOutput {
    pub success: bool,
    pub code: Option<i32>,
    pub output: String,
}

/// Kills an isolated child session and every descendant in its process group
/// when the run future is dropped (timeout, cancellation, or app shutdown).
#[cfg(unix)]
struct ProcessGroupGuard {
    pgid: i32,
    armed: bool,
}

#[cfg(unix)]
impl ProcessGroupGuard {
    fn new(pgid: u32) -> Self {
        Self {
            pgid: pgid as i32,
            armed: true,
        }
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

#[cfg(unix)]
impl Drop for ProcessGroupGuard {
    fn drop(&mut self) {
        if self.armed {
            // SAFETY: pgid was created for this child by `setsid` below, so
            // the negative target addresses only that isolated process group.
            unsafe {
                libc::kill(-self.pgid, libc::SIGKILL);
            }
        }
    }
}

/// Run a child process with a hard timeout and captured output.
///
/// The child runs in its own session (`setsid` on Unix), so commands cannot
/// open `/dev/tty` to prompt for credentials behind the TUI/CLI. On timeout,
/// cancellation, or drop, the whole process group is killed, including
/// grandchildren spawned by the shell.
pub async fn run_process(
    working_dir: &Path,
    program: &str,
    args: &[String],
    timeout: Duration,
    max_output_bytes: usize,
) -> std::result::Result<ProcessOutput, String> {
    run_process_with_sandbox(working_dir, program, args, timeout, max_output_bytes, None).await
}

/// Like [`run_process`], optionally applying an OS sandbox inside the spawned
/// child (used for Linux Landlock; macOS wraps the command line instead).
pub async fn run_process_with_sandbox(
    working_dir: &Path,
    program: &str,
    args: &[String],
    timeout: Duration,
    max_output_bytes: usize,
    sandbox: Option<crate::sandbox::ProcessSandbox>,
) -> std::result::Result<ProcessOutput, String> {
    let mut command = tokio::process::Command::new(program);
    command
        .args(args)
        .current_dir(working_dir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);

    #[cfg(unix)]
    unsafe {
        command.pre_exec(move || {
            if libc::setsid() == -1 {
                return Err(std::io::Error::last_os_error());
            }
            #[cfg(target_os = "linux")]
            if let Some(landlock) = sandbox
                .as_ref()
                .and_then(|sandbox| sandbox.landlock.as_ref())
            {
                crate::sandbox::apply_landlock(landlock)?;
            }
            #[cfg(not(target_os = "linux"))]
            let _ = &sandbox;
            Ok(())
        });
    }
    #[cfg(not(unix))]
    let _ = sandbox;

    let child = command
        .spawn()
        .map_err(|e| format!("failed to start '{program}': {e}"))?;
    #[cfg(unix)]
    let mut group = child.id().map(ProcessGroupGuard::new);

    let output = match tokio::time::timeout(timeout, child.wait_with_output()).await {
        Ok(Ok(output)) => {
            #[cfg(unix)]
            if let Some(group) = &mut group {
                group.disarm();
            }
            output
        }
        Ok(Err(error)) => return Err(format!("failed to run '{program}': {error}")),
        Err(_) => {
            return Err(format!(
                "'{program}' timed out after {} seconds",
                timeout.as_secs()
            ));
        }
    };

    let mut combined = String::from_utf8_lossy(&output.stdout).to_string();
    let stderr = String::from_utf8_lossy(&output.stderr);
    if !stderr.trim().is_empty() {
        if !combined.is_empty() && !combined.ends_with('\n') {
            combined.push('\n');
        }
        combined.push_str(&stderr);
    }

    Ok(ProcessOutput {
        success: output.status.success(),
        code: output.status.code(),
        output: truncate_bytes(&combined, max_output_bytes),
    })
}

fn truncate_bytes(text: &str, max: usize) -> String {
    super::types::truncate_bytes(text, max)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    #[tokio::test]
    async fn timeout_kills_the_whole_process_group() {
        let dir = tempfile::tempdir().unwrap();
        let marker = dir.path().join("survived");
        let command = format!("sleep 1; touch '{}' & wait", marker.display());
        let started = Instant::now();
        let error = run_process(
            dir.path(),
            "sh",
            &["-c".to_string(), command],
            Duration::from_millis(100),
            4096,
        )
        .await
        .unwrap_err();
        assert!(error.contains("timed out"), "{error}");
        assert!(started.elapsed() < Duration::from_secs(1));

        tokio::time::sleep(Duration::from_millis(1200)).await;
        assert!(
            !marker.exists(),
            "background descendant kept running after timeout"
        );
    }

    #[tokio::test]
    async fn dropping_the_future_kills_the_whole_process_group() {
        let dir = tempfile::tempdir().unwrap();
        let marker = dir.path().join("cancelled");
        let command = format!("sleep 1; touch '{}' & wait", marker.display());
        let result = tokio::time::timeout(
            Duration::from_millis(100),
            run_process(
                dir.path(),
                "sh",
                &["-c".to_string(), command],
                Duration::from_secs(30),
                4096,
            ),
        )
        .await;
        assert!(result.is_err(), "outer cancellation should win");

        tokio::time::sleep(Duration::from_millis(1200)).await;
        assert!(
            !marker.exists(),
            "background descendant kept running after cancellation"
        );
    }
}
