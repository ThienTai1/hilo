//! Opt-in diagnostic trace log.
//!
//! Events are appended as JSON Lines to a single file. Tracing is disabled by
//! default and only records metadata (counts, token usage, finish reasons,
//! durations) plus short, capped previews of text. API keys, authorization
//! headers, and full tool payloads are never written.

use std::{
    fs::{self, File, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
};

use chrono::{SecondsFormat, Utc};
use serde_json::{Map, Value, json};

use crate::error::{HiloError, Result};

struct Sink {
    path: PathBuf,
    preview_chars: usize,
    file: Mutex<File>,
}

static SINK: OnceLock<Option<Sink>> = OnceLock::new();

/// Expand a leading `~/` in a user-supplied trace path.
pub fn resolve_path(path: PathBuf) -> PathBuf {
    if let Some(rest) = path.to_str().and_then(|value| value.strip_prefix("~/"))
        && let Some(home) = dirs::home_dir()
    {
        return home.join(rest);
    }
    path
}

/// Initialise the process-wide trace sink. Calling this more than once returns
/// the path already in use.
pub fn init(path: &Path, preview_chars: usize) -> Result<PathBuf> {
    if let Some(existing) = SINK.get() {
        return Ok(existing
            .as_ref()
            .map(|sink| sink.path.clone())
            .unwrap_or_else(|| path.to_path_buf()));
    }

    let path = resolve_path(path.to_path_buf());
    if let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        fs::create_dir_all(parent).map_err(|error| {
            HiloError::Config(format!(
                "cannot create trace directory '{}': {error}",
                parent.display()
            ))
        })?;
    }
    let file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .map_err(|error| {
            HiloError::Config(format!(
                "cannot open trace file '{}': {error}",
                path.display()
            ))
        })?;
    let sink = Sink {
        path: path.clone(),
        preview_chars,
        file: Mutex::new(file),
    };
    let _ = SINK.set(Some(sink));
    Ok(path)
}

/// Whether tracing was enabled for this process.
pub fn enabled() -> bool {
    SINK.get().is_some_and(Option::is_some)
}

/// Path of the active trace file, if tracing is enabled.
pub fn path() -> Option<PathBuf> {
    SINK.get()
        .and_then(|sink| sink.as_ref())
        .map(|sink| sink.path.clone())
}

/// Maximum characters included in a preview when tracing is enabled.
pub fn preview_chars() -> usize {
    SINK.get()
        .and_then(|sink| sink.as_ref())
        .map_or(0, |sink| sink.preview_chars)
}

/// Record an informational event.
pub fn event(event: &str, fields: Value) {
    record("info", event, fields);
}

/// Record a warning-level event.
pub fn warn(event: &str, fields: Value) {
    record("warn", event, fields);
}

/// Record an error-level event.
pub fn error(event: &str, fields: Value) {
    record("error", event, fields);
}

fn record(level: &str, event: &str, fields: Value) {
    let Some(sink) = SINK.get().and_then(Option::as_ref) else {
        return;
    };
    let mut record = match fields {
        Value::Object(map) => map,
        _ => Map::new(),
    };
    for value in record.values_mut() {
        sanitize_value(value);
    }
    record.insert(
        "ts".to_string(),
        json!(Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true)),
    );
    record.insert("level".to_string(), json!(level));
    record.insert("event".to_string(), json!(event));
    let line = Value::Object(record).to_string();
    if let Ok(mut file) = sink.file.lock() {
        let _ = writeln!(file, "{line}");
    }
}

/// Redact common credential shapes before text is written to a trace.
pub fn redact(text: &str) -> String {
    let mut result = text.to_string();
    for marker in [
        "Bearer ",
        "bearer ",
        "sk-",
        "sk_",
        "api_key=",
        "api-key=",
        "api_key\":",
        "apiKey\":",
        "access_token=",
        "refresh_token=",
        "token=",
    ] {
        result = redact_after(&result, marker);
    }
    result
}

fn redact_after(text: &str, marker: &str) -> String {
    let mut output = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(index) = rest.find(marker) {
        let after_marker = index + marker.len();
        output.push_str(&rest[..after_marker]);
        let tail = &rest[after_marker..];
        // Skip an opening quote/whitespace after JSON-style markers, then
        // replace the secret value up to the next delimiter.
        let mut split = 0usize;
        for (offset, ch) in tail.char_indices() {
            if ch.is_whitespace() || matches!(ch, '"' | '\'' | ',' | '}' | ']' | '&') {
                break;
            }
            split = offset + ch.len_utf8();
        }
        if split > 0 {
            output.push_str("[REDACTED]");
            rest = &tail[split..];
        } else {
            rest = tail;
        }
    }
    output.push_str(rest);
    output
}

fn sanitize_value(value: &mut Value) {
    match value {
        Value::String(text) => *text = redact(text),
        Value::Array(items) => {
            for item in items {
                sanitize_value(item);
            }
        }
        Value::Object(map) => {
            for item in map.values_mut() {
                sanitize_value(item);
            }
        }
        _ => {}
    }
}

/// Metadata and a capped preview of a piece of text. With `preview_chars = 0`
/// only the character count is recorded.
pub fn preview(text: &str) -> Value {
    preview_with(text, preview_chars())
}

fn preview_with(text: &str, limit: usize) -> Value {
    let chars = text.chars().count();
    if limit == 0 {
        return json!({ "chars": chars });
    }
    let redacted = redact(text);
    let redacted_chars = redacted.chars().count();
    let mut preview: String = redacted.chars().take(limit).collect();
    if redacted_chars > limit {
        preview.push('…');
    }
    json!({ "chars": chars, "preview": preview })
}

/// Read the last `last` non-empty lines from a JSONL trace file. `last == 0`
/// returns every line.
pub fn tail_lines(path: &Path, last: usize) -> Result<Vec<String>> {
    let raw = fs::read_to_string(path).map_err(|error| {
        HiloError::Config(format!(
            "cannot read trace file '{}': {error}",
            path.display()
        ))
    })?;
    let lines: Vec<String> = raw
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(str::to_string)
        .collect();
    if last == 0 || lines.len() <= last {
        return Ok(lines);
    }
    let start = lines.len() - last;
    Ok(lines[start..].to_vec())
}

/// Render one JSONL record as a compact, single-line human-readable entry.
pub fn format_line(line: &str) -> String {
    let Ok(Value::Object(record)) = serde_json::from_str::<Value>(line) else {
        return format!("! invalid trace record: {line}");
    };
    let ts = record
        .get("ts")
        .and_then(Value::as_str)
        .map(format_ts)
        .unwrap_or_default();
    let level = record
        .get("level")
        .and_then(Value::as_str)
        .unwrap_or("info")
        .to_ascii_uppercase();
    let event = record.get("event").and_then(Value::as_str).unwrap_or("?");
    let mut fields = Vec::new();
    for (key, value) in &record {
        if matches!(key.as_str(), "ts" | "level" | "event") {
            continue;
        }
        fields.push(format!("{key}={}", format_value(value)));
    }
    if fields.is_empty() {
        format!("{ts} {level:<5} {event}")
    } else {
        format!("{ts} {level:<5} {event} {}", fields.join(" "))
    }
}

fn format_ts(ts: &str) -> String {
    ts.trim_end_matches('Z').replace('T', " ")
}

fn format_value(value: &Value) -> String {
    match value {
        Value::String(text) => {
            if text.is_empty() {
                "\"\"".to_string()
            } else if text
                .chars()
                .any(|ch| ch.is_whitespace() || matches!(ch, '"' | '=' | '\\'))
            {
                Value::String(text.clone()).to_string()
            } else {
                text.clone()
            }
        }
        other => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_records_with_known_fields_first() {
        let line = json!({
            "ts": "2026-12-25T12:34:56.789Z",
            "level": "warn",
            "event": "assistant.empty",
            "finish_reason": "length",
            "notes": "no text here",
            "text": {"chars": 0},
        })
        .to_string();
        let formatted = format_line(&line);
        assert!(formatted.starts_with("2026-12-25 12:34:56.789 WARN  assistant.empty "));
        assert!(formatted.contains("finish_reason=length"));
        assert!(formatted.contains("notes=\"no text here\""));
    }

    #[test]
    fn invalid_records_are_preserved_for_inspection() {
        assert_eq!(format_line("not json"), "! invalid trace record: not json");
    }

    #[test]
    fn previews_are_capped_and_redact_credentials() {
        let value = preview_with("Authorization: Bearer super-secret-token sk-123456", 200);
        let preview = value["preview"].as_str().unwrap();
        assert!(!preview.contains("super-secret-token"));
        assert!(!preview.contains("sk-123456"));
        assert!(preview.contains("[REDACTED]"));

        let capped = preview_with("abcdefghij", 4);
        assert_eq!(capped["chars"], 10);
        assert_eq!(capped["preview"], "abcd…");
        assert_eq!(preview_with("abcdefghij", 0), json!({ "chars": 10 }));
    }

    #[test]
    fn tail_lines_keeps_the_end_of_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("trace.jsonl");
        std::fs::write(&path, "one\ntwo\nthree\n").unwrap();
        assert_eq!(tail_lines(&path, 2).unwrap(), vec!["two", "three"]);
        assert_eq!(tail_lines(&path, 0).unwrap(), vec!["one", "two", "three"]);
    }
}
