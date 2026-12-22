//! Read-only Git metadata used by presentation clients. It never mutates the
//! repository and never runs a shell. Command output stays inside the UI layer;
//! callers must not inject it into the model context.

use std::{
    path::Path,
    process::{Command, Stdio},
    sync::mpsc,
    time::Duration,
};

/// A single changed path reported by `git status --porcelain=v1`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitFileChange {
    /// Two-character porcelain status code (for example `" M"` or `"??"`).
    pub status: String,
    pub path: String,
    /// Original path for renames/copies.
    pub original_path: Option<String>,
}

impl GitFileChange {
    /// Human-readable label such as `modified`, `new`, or `staged`.
    pub fn label(&self) -> String {
        let chars: Vec<char> = self.status.chars().collect();
        let x = chars.first().copied().unwrap_or(' ');
        let y = chars.get(1).copied().unwrap_or(' ');
        match (x, y) {
            ('?', '?') => "untracked".into(),
            ('A', _) => "added".into(),
            ('M', _) | (_, 'M') => "modified".into(),
            ('D', _) | (_, 'D') => "deleted".into(),
            ('R', _) => "renamed".into(),
            ('C', _) => "copied".into(),
            ('U', _) | (_, 'U') => "conflicted".into(),
            _ => self.status.trim().to_string(),
        }
    }

    /// Whether the index contains changes for this path.
    pub fn staged(&self) -> bool {
        self.status
            .chars()
            .next()
            .is_some_and(|code| !matches!(code, ' ' | '?'))
    }
}

/// Working-tree summary for the current repository.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct GitStatus {
    pub dirty: bool,
    pub files: Vec<GitFileChange>,
}

impl GitStatus {
    pub fn summary(&self) -> String {
        if !self.dirty {
            return "clean".into();
        }
        let staged = self.files.iter().filter(|file| file.staged()).count();
        let untracked = self.files.iter().filter(|file| file.status == "??").count();
        let mut parts = vec![format!("{} changed", self.files.len())];
        if staged > 0 {
            parts.push(format!("{staged} staged"));
        }
        if untracked > 0 {
            parts.push(format!("{untracked} untracked"));
        }
        parts.join(" · ")
    }
}

/// Timeout for read-only Git probes. The UI keeps rendering if Git hangs.
const GIT_TIMEOUT: Duration = Duration::from_secs(2);
const MAX_DIFF_BYTES: usize = 64 * 1024;

/// Read working-tree status. Returns `None` outside a Git repository or when
/// Git is unavailable/times out.
pub fn status(root: &Path) -> Option<GitStatus> {
    let (ok, output) = run_git(
        root,
        &["status", "--porcelain=v1", "-z", "--untracked-files=all"],
    )?;
    if !ok {
        return None;
    }
    Some(parse_status(&output))
}

/// Repository-visible files (tracked plus untracked, respecting ignore rules),
/// returned as sorted paths relative to `root`. `None` outside a Git repository.
pub fn list_files(root: &Path) -> Option<Vec<String>> {
    let (ok, output) = run_git(
        root,
        &[
            "ls-files",
            "-z",
            "--cached",
            "--others",
            "--exclude-standard",
        ],
    )?;
    if !ok {
        return None;
    }
    let mut files: Vec<String> = output
        .split('\0')
        .filter(|path| !path.is_empty())
        .map(str::to_string)
        .collect();
    files.sort();
    files.dedup();
    Some(files)
}

/// Unified diff of tracked changes against `HEAD` (falling back to the
/// unstaged diff before the first commit). Untracked files appear in
/// [`status`] but have no diff here.
pub fn diff(root: &Path) -> Option<String> {
    let args = [
        "diff",
        "--no-color",
        "--no-ext-diff",
        "--no-textconv",
        "--no-renames",
        "HEAD",
        "--",
    ];
    let output = match run_git(root, &args) {
        Some((true, output)) => output,
        _ => {
            let (ok, output) = run_git(
                root,
                &[
                    "diff",
                    "--no-color",
                    "--no-ext-diff",
                    "--no-textconv",
                    "--no-renames",
                    "--",
                ],
            )?;
            if !ok {
                return None;
            }
            output
        }
    };
    Some(truncate_diff(&output))
}

fn run_git(root: &Path, args: &[&str]) -> Option<(bool, String)> {
    let root = root.to_path_buf();
    let args: Vec<String> = args.iter().map(|arg| (*arg).to_string()).collect();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let result = Command::new("git")
            .arg("--no-optional-locks")
            .arg("-C")
            .arg(&root)
            .args([
                "-c",
                "core.fsmonitor=false",
                "-c",
                "core.untrackedCache=false",
            ])
            .args(&args)
            .env("GIT_OPTIONAL_LOCKS", "0")
            .stdin(Stdio::null())
            .output()
            .map(|output| {
                (
                    output.status.success(),
                    String::from_utf8_lossy(&output.stdout).into_owned(),
                )
            });
        let _ = tx.send(result);
    });
    rx.recv_timeout(GIT_TIMEOUT).ok()?.ok()
}

/// Parse `git status --porcelain=v1 -z` output. Exposed for unit tests.
pub fn parse_status(output: &str) -> GitStatus {
    let mut files = Vec::new();
    let mut records = output.split('\0');
    while let Some(record) = records.next() {
        if record.len() < 4 {
            continue;
        }
        let status = record[..2].to_string();
        let path = record[3..].to_string();
        let original_path = if status.contains('R') || status.contains('C') {
            records
                .next()
                .filter(|path| !path.is_empty())
                .map(str::to_string)
        } else {
            None
        };
        files.push(GitFileChange {
            status,
            path,
            original_path,
        });
    }
    GitStatus {
        dirty: !files.is_empty(),
        files,
    }
}

fn truncate_diff(diff: &str) -> String {
    if diff.len() <= MAX_DIFF_BYTES {
        return diff.to_string();
    }
    let mut end = MAX_DIFF_BYTES;
    while end > 0 && !diff.is_char_boundary(end) {
        end -= 1;
    }
    format!(
        "{}\n… diff truncated by Hilo (showing first {} KiB) …\n",
        &diff[..end],
        MAX_DIFF_BYTES / 1024
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn parses_porcelain_records_and_renames() {
        let status = parse_status(" M src/a.rs\0?? new.md\0R  src/new.rs\0src/old.rs\0");
        assert!(status.dirty);
        assert_eq!(status.files.len(), 3);
        assert_eq!(status.files[0].label(), "modified");
        assert_eq!(status.files[1].label(), "untracked");
        assert_eq!(status.files[2].label(), "renamed");
        assert_eq!(status.files[2].original_path.as_deref(), Some("src/old.rs"));
        assert!(status.files[2].staged());
    }

    #[test]
    fn empty_status_is_clean() {
        let status = parse_status("");
        assert!(!status.dirty);
        assert_eq!(status.summary(), "clean");
    }

    fn git(dir: &Path, args: &[&str]) -> bool {
        Command::new("git")
            .arg("-C")
            .arg(dir)
            .args([
                "-c",
                "user.name=Hilo Test",
                "-c",
                "user.email=hilo@example.invalid",
            ])
            .args(args)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .stdin(Stdio::null())
            .output()
            .is_ok_and(|output| output.status.success())
    }

    #[test]
    fn reads_status_and_diff_from_a_repository() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        if !git(root, &["init", "-q"]) {
            return;
        }
        fs::write(root.join("tracked.txt"), "before\n").unwrap();
        assert!(git(root, &["add", "tracked.txt"]));
        assert!(git(root, &["commit", "-q", "-m", "initial"]));

        assert_eq!(status(root).unwrap().summary(), "clean");

        fs::write(root.join("tracked.txt"), "after\n").unwrap();
        fs::write(root.join("new.txt"), "untracked\n").unwrap();
        let status = status(root).unwrap();
        assert!(status.dirty);
        assert!(status.files.iter().any(|file| file.path == "tracked.txt"));
        assert!(status.files.iter().any(|file| file.path == "new.txt"));
        let diff = diff(root).unwrap();
        assert!(diff.contains("-before"));
        assert!(diff.contains("+after"));
    }

    #[test]
    fn non_repository_has_no_status() {
        let dir = tempfile::tempdir().unwrap();
        assert!(status(dir.path()).is_none());
    }

    #[test]
    fn lists_tracked_and_untracked_files_but_not_ignored_ones() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        if !git(root, &["init", "-q"]) {
            return;
        }
        fs::write(root.join("tracked.txt"), "tracked\n").unwrap();
        fs::write(root.join(".gitignore"), "ignored.log\n").unwrap();
        assert!(git(root, &["add", "tracked.txt", ".gitignore"]));
        assert!(git(root, &["commit", "-q", "-m", "initial"]));
        fs::write(root.join("untracked.txt"), "new\n").unwrap();
        fs::write(root.join("ignored.log"), "ignore me\n").unwrap();

        let files = list_files(root).unwrap();
        assert!(files.contains(&"tracked.txt".to_string()));
        assert!(files.contains(&"untracked.txt".to_string()));
        assert!(!files.contains(&"ignored.log".to_string()));
        assert!(!files.contains(&".git/HEAD".to_string()));
    }
}
