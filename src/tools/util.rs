use std::{
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

const SKIP_DIRS: &[&str] = &[
    "target",
    "node_modules",
    "__pycache__",
    "dist",
    "build",
    "vendor",
    ".venv",
    "venv",
];

/// Recursively collect files, skipping vendored/build/hidden directories.
pub fn collect_files(root: &Path, limit: usize) -> Vec<PathBuf> {
    let mut files = Vec::new();
    walk(root, &mut files, limit);
    files
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>, limit: usize) {
    if out.len() >= limit {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<_> = entries.flatten().collect();
    entries.sort_by_key(|entry| entry.path());

    for entry in entries {
        if out.len() >= limit {
            break;
        }
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        let Ok(file_type) = entry.file_type() else {
            continue;
        };

        if file_type.is_dir() {
            if name.starts_with('.') || SKIP_DIRS.contains(&name.as_str()) {
                continue;
            }
            walk(&path, out, limit);
        } else if file_type.is_file() {
            out.push(path);
        }
    }
}

/// Path relative to the repository root, for display.
pub fn relative_display(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .display()
        .to_string()
}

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
