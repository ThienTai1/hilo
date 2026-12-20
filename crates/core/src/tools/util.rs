use std::{path::Path, process::Stdio, time::Duration};

#[derive(Debug, Clone)]
pub struct ProcessOutput {
    pub success: bool,
    pub code: Option<i32>,
    pub output: String,
}

/// Run a child process with a hard timeout and captured output.
pub async fn run_process(
    working_dir: &Path,
    program: &str,
    args: &[String],
    timeout: Duration,
    max_output_bytes: usize,
) -> std::result::Result<ProcessOutput, String> {
    let mut command = tokio::process::Command::new(program);
    command
        .args(args)
        .current_dir(working_dir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);

    let child = command
        .spawn()
        .map_err(|e| format!("failed to start '{program}': {e}"))?;

    let output = match tokio::time::timeout(timeout, child.wait_with_output()).await {
        Ok(Ok(output)) => output,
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
