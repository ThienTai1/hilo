//! Opt-in diagnostic trace log and live trace bus.
//!
//! Events are appended as JSON Lines to a single file when file tracing is
//! enabled, and are also broadcast in memory to active subscribers (for example
//! the TUI `/trace` overlay) without persisting anything. Tracing is disabled
//! by default and only records metadata (counts, token usage, finish reasons,
//! durations) plus short, capped previews of text. API keys, authorization
//! headers, and full tool payloads are never written.

use std::{
    fs::{self, File, OpenOptions},
    future::Future,
    io::{Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    sync::{
        Mutex, OnceLock,
        atomic::{AtomicUsize, Ordering},
    },
};

use chrono::{SecondsFormat, Utc};
use serde_json::{Map, Value, json};
use tokio::sync::broadcast;

use crate::error::{HiloError, Result};

/// Preview budget used when only live subscribers are active (no trace file).
const DEFAULT_PREVIEW_CHARS: usize = 160;
/// Number of live records buffered for slow subscribers before they lag.
const LIVE_BUFFER: usize = 2048;

struct Sink {
    path: PathBuf,
    preview_chars: usize,
    file: Mutex<File>,
}

static SINK: OnceLock<Option<Sink>> = OnceLock::new();
static LIVE_TX: OnceLock<broadcast::Sender<TraceRecord>> = OnceLock::new();
static LIVE_SUBSCRIBERS: AtomicUsize = AtomicUsize::new(0);

tokio::task_local! {
    static CONTEXT: TraceContext;
}

/// Correlation fields attached to events recorded inside a scoped async task.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TraceContext {
    pub session: Option<String>,
    pub turn: Option<String>,
}

impl TraceContext {
    pub fn new(session: impl Into<String>, turn: impl Into<String>) -> Self {
        Self {
            session: Some(session.into()),
            turn: Some(turn.into()),
        }
    }

    pub fn for_session(session: impl Into<String>) -> Self {
        Self {
            session: Some(session.into()),
            turn: None,
        }
    }
}

/// Run `future` with trace correlation fields applied to every event it emits.
pub async fn scope<F: Future>(context: TraceContext, future: F) -> F::Output {
    CONTEXT.scope(context, future).await
}

/// One decoded trace record, delivered to live subscribers.
#[derive(Debug, Clone, PartialEq)]
pub struct TraceRecord {
    /// Canonical JSON line as written to the trace file.
    pub line: String,
    pub ts: String,
    pub level: String,
    pub event: String,
    /// Event fields excluding `ts`, `level`, and `event`.
    pub fields: Map<String, Value>,
}

impl TraceRecord {
    /// Render this record as a compact, single-line human-readable entry.
    pub fn formatted(&self) -> String {
        format_line(&self.line)
    }
}

/// A live trace subscription. Dropping it releases the in-memory trace bus
/// when no trace file is enabled.
pub struct TraceSubscription {
    rx: broadcast::Receiver<TraceRecord>,
}

impl TraceSubscription {
    /// Wait for the next live trace record. Lagged records are skipped so the
    /// subscriber resumes at the newest available event.
    pub async fn recv(&mut self) -> Option<TraceRecord> {
        loop {
            match self.rx.recv().await {
                Ok(record) => return Some(record),
                Err(broadcast::error::RecvError::Lagged(_)) => continue,
                Err(broadcast::error::RecvError::Closed) => return None,
            }
        }
    }

    /// Return the next buffered record without waiting.
    pub fn try_recv(&mut self) -> Option<TraceRecord> {
        loop {
            match self.rx.try_recv() {
                Ok(record) => return Some(record),
                Err(broadcast::error::TryRecvError::Lagged(_)) => continue,
                Err(
                    broadcast::error::TryRecvError::Empty | broadcast::error::TryRecvError::Closed,
                ) => return None,
            }
        }
    }
}

impl Drop for TraceSubscription {
    fn drop(&mut self) {
        LIVE_SUBSCRIBERS.fetch_sub(1, Ordering::AcqRel);
    }
}

fn live_sender() -> &'static broadcast::Sender<TraceRecord> {
    LIVE_TX.get_or_init(|| broadcast::channel(LIVE_BUFFER).0)
}

/// Subscribe to trace events in real time. While at least one subscription is
/// active, trace events are emitted in memory even when no trace file is
/// configured. Events are never persisted unless `init` enabled a file sink.
pub fn subscribe() -> TraceSubscription {
    LIVE_SUBSCRIBERS.fetch_add(1, Ordering::AcqRel);
    TraceSubscription {
        rx: live_sender().subscribe(),
    }
}

/// Number of live trace subscriptions currently active.
pub fn subscriber_count() -> usize {
    LIVE_SUBSCRIBERS.load(Ordering::Acquire)
}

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

/// Whether tracing is enabled for this process. True when a trace file sink is
/// configured or at least one live subscriber is listening.
pub fn enabled() -> bool {
    SINK.get().is_some_and(Option::is_some) || subscriber_count() > 0
}

/// Whether events are currently being persisted to a trace file.
pub fn file_enabled() -> bool {
    SINK.get().is_some_and(Option::is_some)
}

/// Path of the active trace file, if file tracing is enabled.
pub fn path() -> Option<PathBuf> {
    SINK.get()
        .and_then(|sink| sink.as_ref())
        .map(|sink| sink.path.clone())
}

/// Maximum characters included in a preview when tracing is enabled.
pub fn preview_chars() -> usize {
    SINK.get().and_then(|sink| sink.as_ref()).map_or_else(
        || {
            if subscriber_count() > 0 {
                DEFAULT_PREVIEW_CHARS
            } else {
                0
            }
        },
        |sink| sink.preview_chars,
    )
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
    if !enabled() {
        return;
    }
    let mut record = match fields {
        Value::Object(map) => map,
        _ => Map::new(),
    };
    inject_context(&mut record);
    for value in record.values_mut() {
        sanitize_value(value);
    }
    let ts = Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true);
    record.insert("ts".to_string(), json!(ts));
    record.insert("level".to_string(), json!(level));
    record.insert("event".to_string(), json!(event));
    let value = Value::Object(record);
    let line = value.to_string();

    if let Some(sink) = SINK.get().and_then(Option::as_ref)
        && let Ok(mut file) = sink.file.lock()
    {
        let _ = writeln!(file, "{line}");
    }

    if subscriber_count() > 0 {
        let record = TraceRecord {
            line: line.clone(),
            ts,
            level: level.to_string(),
            event: event.to_string(),
            fields: trace_fields(&value),
        };
        // Sending fails when there are no subscribers, which is harmless.
        let _ = live_sender().send(record);
    }
}

fn inject_context(record: &mut Map<String, Value>) {
    let _ = CONTEXT.try_with(|context| {
        if let Some(session) = &context.session {
            record
                .entry("session".to_string())
                .or_insert_with(|| json!(session));
        }
        if let Some(turn) = &context.turn {
            record
                .entry("turn".to_string())
                .or_insert_with(|| json!(turn));
        }
    });
}

fn trace_fields(value: &Value) -> Map<String, Value> {
    let mut fields = match value {
        Value::Object(map) => map.clone(),
        _ => Map::new(),
    };
    fields.remove("ts");
    fields.remove("level");
    fields.remove("event");
    fields
}

/// Parse one JSONL trace line into a [`TraceRecord`].
pub fn parse_line(line: &str) -> Option<TraceRecord> {
    let value: Value = serde_json::from_str(line).ok()?;
    let Value::Object(map) = &value else {
        return None;
    };
    let text = |key: &str| {
        map.get(key)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    };
    Some(TraceRecord {
        line: line.to_string(),
        ts: text("ts"),
        level: text("level"),
        event: text("event"),
        fields: trace_fields(&value),
    })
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

/// Incrementally reads complete new lines appended to a JSONL trace file.
/// Handles partial writes, truncation, and file rotation.
#[derive(Debug)]
pub struct TraceFollower {
    path: PathBuf,
    offset: u64,
    pending: Vec<u8>,
    #[cfg(unix)]
    identity: Option<(u64, u64)>,
}

impl TraceFollower {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            offset: 0,
            pending: Vec::new(),
            #[cfg(unix)]
            identity: None,
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn offset(&self) -> u64 {
        self.offset
    }

    /// Move to an explicit byte offset and discard any partial line buffer.
    pub fn seek(&mut self, offset: u64) {
        self.offset = offset;
        self.pending.clear();
    }

    /// Move to the current end of the trace file so only new records are read.
    pub fn seek_to_end(&mut self) -> Result<()> {
        match fs::metadata(&self.path) {
            Ok(metadata) => {
                self.offset = metadata.len();
                self.pending.clear();
                #[cfg(unix)]
                {
                    self.identity = Some(metadata_identity(&metadata));
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                self.offset = 0;
                self.pending.clear();
                #[cfg(unix)]
                {
                    self.identity = None;
                }
            }
            Err(error) => {
                return Err(HiloError::Config(format!(
                    "cannot read trace file '{}': {error}",
                    self.path.display()
                )));
            }
        }
        Ok(())
    }

    /// Read complete lines appended since the last poll. Incomplete trailing
    /// data stays buffered until its newline arrives.
    pub fn poll(&mut self) -> Result<Vec<String>> {
        let metadata = match fs::metadata(&self.path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                self.offset = 0;
                self.pending.clear();
                #[cfg(unix)]
                {
                    self.identity = None;
                }
                return Ok(Vec::new());
            }
            Err(error) => {
                return Err(HiloError::Config(format!(
                    "cannot read trace file '{}': {error}",
                    self.path.display()
                )));
            }
        };
        #[cfg(unix)]
        {
            let identity = metadata_identity(&metadata);
            if self.offset > 0 && self.identity.is_some_and(|old| old != identity) {
                self.offset = 0;
                self.pending.clear();
            }
            self.identity = Some(identity);
        }
        if metadata.len() < self.offset {
            self.offset = 0;
            self.pending.clear();
        }
        if metadata.len() == self.offset {
            return Ok(Vec::new());
        }

        let mut file = File::open(&self.path).map_err(|error| {
            HiloError::Config(format!(
                "cannot read trace file '{}': {error}",
                self.path.display()
            ))
        })?;
        file.seek(SeekFrom::Start(self.offset)).map_err(|error| {
            HiloError::Config(format!(
                "cannot seek trace file '{}': {error}",
                self.path.display()
            ))
        })?;
        let mut chunk = Vec::new();
        file.read_to_end(&mut chunk).map_err(|error| {
            HiloError::Config(format!(
                "cannot read trace file '{}': {error}",
                self.path.display()
            ))
        })?;
        self.offset = self.offset.saturating_add(chunk.len() as u64);
        self.pending.extend_from_slice(&chunk);

        let mut lines = Vec::new();
        while let Some(index) = self.pending.iter().position(|byte| *byte == b'\n') {
            let mut line: Vec<u8> = self.pending.drain(..=index).collect();
            line.pop();
            if line.last() == Some(&b'\r') {
                line.pop();
            }
            if line.iter().all(|byte| byte.is_ascii_whitespace()) {
                continue;
            }
            lines.push(String::from_utf8_lossy(&line).into_owned());
        }
        Ok(lines)
    }
}

#[cfg(unix)]
fn metadata_identity(metadata: &fs::Metadata) -> (u64, u64) {
    use std::os::unix::fs::MetadataExt;
    (metadata.dev(), metadata.ino())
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

    #[test]
    fn follower_reads_appended_lines_and_buffers_partial_writes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("trace.jsonl");
        fs::write(&path, "one\n").unwrap();
        let mut follower = TraceFollower::new(&path);
        assert_eq!(follower.poll().unwrap(), vec!["one"]);

        // Partial write: no newline yet, so nothing is returned.
        let mut file = OpenOptions::new().append(true).open(&path).unwrap();
        file.write_all(b"two\nthr").unwrap();
        assert_eq!(follower.poll().unwrap(), vec!["two"]);

        file.write_all(b"ee\n").unwrap();
        assert_eq!(follower.poll().unwrap(), vec!["three"]);
        assert!(follower.poll().unwrap().is_empty());
    }

    #[test]
    fn follower_handles_truncation_and_rotation() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("trace.jsonl");
        fs::write(&path, "one\ntwo\n").unwrap();
        let mut follower = TraceFollower::new(&path);
        assert_eq!(follower.poll().unwrap(), vec!["one", "two"]);

        // Truncate/rewrite to a shorter file.
        fs::write(&path, "new\n").unwrap();
        assert_eq!(follower.poll().unwrap(), vec!["new"]);

        // Rotate to a new inode that is longer than the previous offset.
        fs::rename(&path, dir.path().join("trace.jsonl.1")).unwrap();
        fs::write(&path, "rotated-one\nrotated-two\n").unwrap();
        assert_eq!(follower.poll().unwrap(), vec!["rotated-one", "rotated-two"]);
    }

    #[test]
    fn follower_can_start_at_the_end() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("trace.jsonl");
        fs::write(&path, "old\n").unwrap();
        let mut follower = TraceFollower::new(&path);
        follower.seek_to_end().unwrap();
        assert!(follower.poll().unwrap().is_empty());
        let mut file = OpenOptions::new().append(true).open(&path).unwrap();
        file.write_all(b"new\n").unwrap();
        assert_eq!(follower.poll().unwrap(), vec!["new"]);
    }

    #[test]
    fn parse_line_extracts_metadata_and_fields() {
        let record = parse_line(
            r#"{"ts":"2026-12-25T12:34:56.789Z","level":"warn","event":"tool.end","tool":"bash","elapsed_ms":12}"#,
        )
        .unwrap();
        assert_eq!(record.level, "warn");
        assert_eq!(record.event, "tool.end");
        assert_eq!(record.fields["tool"], "bash");
        assert_eq!(record.fields["elapsed_ms"], 12);
        assert!(!record.fields.contains_key("event"));
        assert!(record.formatted().contains("tool.end"));
    }
}
