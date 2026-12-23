//! Read-only repository search tools: `grep` and `glob`.

use std::path::{Path, PathBuf};

use async_trait::async_trait;
use regex::RegexBuilder;
use serde_json::{Value, json};

use super::types::{Tool, ToolContext, ToolOutcome};

const MAX_GREP_MATCHES: usize = 200;
const MAX_GLOB_RESULTS: usize = 200;
const MAX_FILE_BYTES: u64 = 2 * 1024 * 1024;
const MAX_LINE_CHARS: usize = 400;

/// Search text files in the repository with a regular expression.
pub struct GrepTool;

#[async_trait]
impl Tool for GrepTool {
    fn name(&self) -> &str {
        "grep"
    }

    fn description(&self) -> &str {
        "Search repository text files with a regular expression. Returns path:line: text matches. Skips binary and huge files. Optional path restricts the search; glob filters relative paths (for example **/*.rs)."
    }

    fn parameters(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "pattern": { "type": "string", "description": "Rust regular expression to search for" },
                "path": { "type": "string", "description": "Optional repository-relative file or directory (default '.')" },
                "glob": { "type": "string", "description": "Optional path glob filter such as '*.rs' or 'src/**/*.ts'" },
                "ignore_case": { "type": "boolean", "description": "Case-insensitive search", "default": false }
            },
            "required": ["pattern"]
        })
    }

    async fn execute(&self, ctx: &ToolContext, args: Value) -> ToolOutcome {
        let Some(pattern) = args.get("pattern").and_then(Value::as_str) else {
            return ToolOutcome::error("grep: missing required 'pattern' argument");
        };
        if pattern.is_empty() {
            return ToolOutcome::error("grep: 'pattern' must not be empty");
        }
        let ignore_case = args
            .get("ignore_case")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let regex = match RegexBuilder::new(pattern)
            .case_insensitive(ignore_case)
            .build()
        {
            Ok(regex) => regex,
            Err(error) => return ToolOutcome::error(format!("grep: invalid pattern: {error}")),
        };
        let glob = args
            .get("glob")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|glob| !glob.is_empty());
        let raw_path = args
            .get("path")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|path| !path.is_empty())
            .unwrap_or(".");

        let candidates = match candidates(ctx, raw_path, glob) {
            Ok(candidates) => candidates,
            Err(error) => return ToolOutcome::error(format!("grep: {error}")),
        };

        let mut output = String::new();
        let mut matches = 0usize;
        let mut matched_files = 0usize;
        let mut truncated = false;

        for (relative, absolute) in candidates {
            let Some(content) = read_text_file(&absolute) else {
                continue;
            };
            let mut file_had_match = false;
            for (index, line) in content.lines().enumerate() {
                if !regex.is_match(line) {
                    continue;
                }
                if matches >= MAX_GREP_MATCHES {
                    truncated = true;
                    break;
                }
                matches += 1;
                file_had_match = true;
                output.push_str(&format!(
                    "{relative}:{}:{}\n",
                    index + 1,
                    truncate_line(line)
                ));
            }
            if file_had_match {
                matched_files += 1;
            }
            if truncated {
                break;
            }
        }

        if matches == 0 {
            return ToolOutcome::ok(format!("No matches for pattern '{pattern}'"));
        }
        output.push_str(&format!(
            "\n[{matches} match(es) in {matched_files} file(s){}]\n",
            if truncated {
                ", truncated; narrow the search"
            } else {
                ""
            }
        ));
        ToolOutcome::ok(ctx.truncate(&output))
    }
}

/// Find repository files matching a glob pattern.
pub struct GlobTool;

#[async_trait]
impl Tool for GlobTool {
    fn name(&self) -> &str {
        "glob"
    }

    fn description(&self) -> &str {
        "List repository files matching a glob pattern such as '**/*.rs', 'src/**/*.ts', or '*.md'. Returns paths relative to the repository root."
    }

    fn parameters(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "pattern": { "type": "string", "description": "Glob pattern ('*' and '?' within segments, '**' across directories)" },
                "path": { "type": "string", "description": "Optional repository-relative directory to search under (default '.')" },
                "max_results": {
                    "type": "integer",
                    "description": "Maximum paths to return (default 200, capped at 200)",
                    "minimum": 1,
                    "maximum": MAX_GLOB_RESULTS
                }
            },
            "required": ["pattern"]
        })
    }

    async fn execute(&self, ctx: &ToolContext, args: Value) -> ToolOutcome {
        let Some(pattern) = args.get("pattern").and_then(Value::as_str) else {
            return ToolOutcome::error("glob: missing required 'pattern' argument");
        };
        let pattern = pattern.trim();
        if pattern.is_empty() {
            return ToolOutcome::error("glob: 'pattern' must not be empty");
        }
        let raw_path = args
            .get("path")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|path| !path.is_empty())
            .unwrap_or(".");
        let max_results = args
            .get("max_results")
            .and_then(Value::as_u64)
            .map(|value| value as usize)
            .unwrap_or(MAX_GLOB_RESULTS)
            .clamp(1, MAX_GLOB_RESULTS);

        let files = match candidates(ctx, raw_path, Some(pattern)) {
            Ok(files) => files,
            Err(error) => return ToolOutcome::error(format!("glob: {error}")),
        };
        if files.is_empty() {
            return ToolOutcome::ok(format!("No files matched '{pattern}' in '{raw_path}'"));
        }
        let truncated = files.len() > max_results;
        let mut output = String::new();
        for (relative, _) in files.into_iter().take(max_results) {
            output.push_str(&relative);
            output.push('\n');
        }
        if truncated {
            output.push_str(&format!(
                "[truncated after {max_results} results; narrow the pattern]\n"
            ));
        }
        ToolOutcome::ok(ctx.truncate(&output))
    }
}

/// Resolve the search root and return `(relative_path, absolute_path)` pairs
/// filtered by the optional path and glob.
fn candidates(
    ctx: &ToolContext,
    raw_path: &str,
    glob: Option<&str>,
) -> Result<Vec<(String, PathBuf)>, String> {
    let root = ctx
        .resolve_existing(raw_path)
        .map_err(|error| error.to_string())?;
    let selection = root
        .strip_prefix(&ctx.working_dir)
        .map_err(|_| format!("path '{raw_path}' escapes the repository root"))?;
    let selection = selection.to_string_lossy().replace('\\', "/");
    let selection = selection.trim_matches('/');

    if root.is_file() {
        let relative = selection.to_string();
        if glob.is_some_and(|pattern| !matches_glob(pattern, &relative)) {
            return Ok(Vec::new());
        }
        return Ok(vec![(relative, root)]);
    }
    if !root.is_dir() {
        return Err(format!("'{raw_path}' is not a file or directory"));
    }

    let prefix = if selection.is_empty() {
        String::new()
    } else {
        format!("{selection}/")
    };
    let mut files = Vec::new();
    for relative in crate::project::list_files(&ctx.working_dir) {
        if !prefix.is_empty() && !relative.starts_with(&prefix) {
            continue;
        }
        if glob.is_some_and(|pattern| !matches_glob(pattern, &relative)) {
            continue;
        }
        let absolute = ctx.working_dir.join(&relative);
        files.push((relative, absolute));
    }
    Ok(files)
}

fn read_text_file(path: &Path) -> Option<String> {
    let metadata = std::fs::metadata(path).ok()?;
    if !metadata.is_file() || metadata.len() > MAX_FILE_BYTES {
        return None;
    }
    let bytes = std::fs::read(path).ok()?;
    if bytes.iter().take(8192).any(|byte| *byte == 0) {
        return None;
    }
    String::from_utf8(bytes).ok()
}

fn truncate_line(line: &str) -> String {
    let line = line.trim_end_matches('\r');
    if line.chars().count() <= MAX_LINE_CHARS {
        return line.to_string();
    }
    let mut shortened: String = line.chars().take(MAX_LINE_CHARS).collect();
    shortened.push('…');
    shortened
}

/// Match a repository-relative path against a glob pattern. A pattern without
/// `/` matches a file name in any directory.
fn matches_glob(pattern: &str, path: &str) -> bool {
    let pattern = pattern.trim().trim_start_matches("./");
    let path = path.trim_start_matches("./");
    if pattern.is_empty() {
        return false;
    }
    if !pattern.contains('/') {
        return path
            .rsplit('/')
            .next()
            .is_some_and(|name| match_segment(pattern, name));
    }
    let pattern_segments: Vec<&str> = pattern.split('/').collect();
    let path_segments: Vec<&str> = path.split('/').collect();
    match_segments(&pattern_segments, &path_segments)
}

fn match_segments(pattern: &[&str], path: &[&str]) -> bool {
    match pattern.first() {
        None => path.is_empty(),
        Some(&"**") => {
            if match_segments(&pattern[1..], path) {
                return true;
            }
            !path.is_empty() && match_segments(pattern, &path[1..])
        }
        Some(segment) => {
            !path.is_empty()
                && match_segment(segment, path[0])
                && match_segments(&pattern[1..], &path[1..])
        }
    }
}

fn match_segment(pattern: &str, text: &str) -> bool {
    let pattern: Vec<char> = pattern.chars().collect();
    let text: Vec<char> = text.chars().collect();
    let (mut p, mut t) = (0usize, 0usize);
    let mut star: Option<usize> = None;
    let mut mark = 0usize;
    while t < text.len() {
        if p < pattern.len() && (pattern[p] == '?' || pattern[p] == text[t]) {
            p += 1;
            t += 1;
        } else if p < pattern.len() && pattern[p] == '*' {
            star = Some(p);
            mark = t;
            p += 1;
        } else if let Some(star_index) = star {
            p = star_index + 1;
            mark += 1;
            t = mark;
        } else {
            return false;
        }
    }
    while p < pattern.len() && pattern[p] == '*' {
        p += 1;
    }
    p == pattern.len()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::RuntimeConfig;
    use serde_json::json;

    fn context(root: &Path) -> ToolContext {
        ToolContext::new(root.to_path_buf(), &RuntimeConfig::default())
    }

    #[test]
    fn globs_match_segments_and_recursive_paths() {
        assert!(matches_glob("*.rs", "src/main.rs"));
        assert!(matches_glob("**/*.rs", "src/main.rs"));
        assert!(matches_glob("**/*.rs", "main.rs"));
        assert!(matches_glob("src/**/*.rs", "src/deep/main.rs"));
        assert!(matches_glob("src/*.rs", "src/main.rs"));
        assert!(!matches_glob("src/*.rs", "src/deep/main.rs"));
        assert!(matches_glob("file?.txt", "file1.txt"));
        assert!(!matches_glob("file?.txt", "file10.txt"));
        assert!(!matches_glob("*.rs", "src/main.ts"));
    }

    #[tokio::test]
    async fn grep_finds_matches_with_paths_lines_and_filters() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("src")).unwrap();
        std::fs::write(
            dir.path().join("src/main.rs"),
            "fn main() {\n    println!(\"Hello\");\n}\n",
        )
        .unwrap();
        std::fs::write(dir.path().join("notes.md"), "hello from notes\n").unwrap();
        let ctx = context(dir.path());

        let outcome = GrepTool
            .execute(&ctx, json!({ "pattern": "hello", "ignore_case": true }))
            .await;
        assert!(!outcome.is_error, "{}", outcome.content);
        assert!(outcome.content.contains("src/main.rs:2:"));
        assert!(outcome.content.contains("notes.md:1:"));
        assert!(outcome.content.contains("2 match(es) in 2 file(s)"));

        let filtered = GrepTool
            .execute(
                &ctx,
                json!({ "pattern": "hello", "ignore_case": true, "glob": "*.rs" }),
            )
            .await;
        assert!(filtered.content.contains("src/main.rs:2:"));
        assert!(!filtered.content.contains("notes.md"));
    }

    #[tokio::test]
    async fn grep_skips_binary_files_and_reports_invalid_regex() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("binary.bin"), b"match\0hidden").unwrap();
        std::fs::write(dir.path().join("text.txt"), "match visible\n").unwrap();
        let ctx = context(dir.path());

        let outcome = GrepTool.execute(&ctx, json!({ "pattern": "match" })).await;
        assert!(outcome.content.contains("text.txt:1:"));
        assert!(!outcome.content.contains("binary.bin"));

        let invalid = GrepTool.execute(&ctx, json!({ "pattern": "(" })).await;
        assert!(invalid.is_error);
        assert!(invalid.content.contains("invalid pattern"));
    }

    #[tokio::test]
    async fn glob_lists_matching_files_and_reports_empty_matches() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("src/deep")).unwrap();
        std::fs::write(dir.path().join("src/main.rs"), "fn main() {}").unwrap();
        std::fs::write(dir.path().join("src/deep/mod.rs"), "mod x;").unwrap();
        std::fs::write(dir.path().join("README.md"), "# readme").unwrap();
        let ctx = context(dir.path());

        let outcome = GlobTool
            .execute(&ctx, json!({ "pattern": "**/*.rs", "path": "src" }))
            .await;
        assert!(!outcome.is_error);
        assert!(outcome.content.contains("src/main.rs"));
        assert!(outcome.content.contains("src/deep/mod.rs"));
        assert!(!outcome.content.contains("README.md"));

        let none = GlobTool.execute(&ctx, json!({ "pattern": "*.py" })).await;
        assert!(none.content.contains("No files matched"));
    }

    #[tokio::test]
    async fn search_tools_reject_paths_outside_the_repository() {
        let dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let ctx = context(dir.path());
        let path = format!(
            "../{}",
            outside.path().file_name().unwrap().to_string_lossy()
        );
        let outcome = GlobTool
            .execute(&ctx, json!({ "pattern": "*", "path": path }))
            .await;
        assert!(outcome.is_error);
        assert!(outcome.content.contains("escapes"));
    }
}
