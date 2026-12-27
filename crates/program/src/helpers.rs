//! JavaScript-to-JSON conversion, error classification, and failure labelling.

use std::{
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use rquickjs::{Ctx, Error as JsError, Value as JsValue};
use serde_json::Value;

use super::{Cancellation, Limits, ProgramError};

pub(super) struct JsFailure {
    pub(super) syntax: bool,
    pub(super) message: String,
}

pub(super) fn classify_js_error<'js>(ctx: &Ctx<'js>, error: JsError) -> JsFailure {
    if matches!(error, JsError::Exception) {
        let thrown = ctx.catch();
        let (name, message) = error_parts(ctx, &thrown);
        let syntax = name.as_deref() == Some("SyntaxError");
        let message = match name.as_deref() {
            Some(name) if !name.is_empty() && name != "Error" && !syntax => {
                format!("{name}: {message}")
            }
            _ => message,
        };
        return JsFailure { syntax, message };
    }
    JsFailure {
        syntax: false,
        message: error.to_string(),
    }
}

pub(super) fn error_parts<'js>(ctx: &Ctx<'js>, thrown: &JsValue<'js>) -> (Option<String>, String) {
    if let Some(object) = thrown.as_object() {
        let name: Option<String> = object.get("name").ok().flatten();
        let message: Option<String> = object.get("message").ok().flatten();
        if name.is_some() || message.is_some() {
            return (name, message.unwrap_or_default());
        }
    }
    if let Some(text) = thrown.as_string() {
        return (
            None,
            text.to_string_lossy()
                .unwrap_or_else(|_| "uncaught exception".to_string()),
        );
    }
    if let Ok(Some(text)) = ctx.json_stringify(thrown.clone())
        && let Ok(text) = text.to_string()
    {
        return (None, text);
    }
    let _ = ctx.catch();
    (None, "uncaught exception".to_string())
}

pub(super) fn failure_error(
    message: String,
    cancellation: &Arc<dyn Cancellation>,
    started: Instant,
    blocked_ms: &AtomicU64,
    limits: &Limits,
) -> ProgramError {
    if cancellation.is_cancelled() {
        return ProgramError::Cancelled;
    }
    let blocked = Duration::from_millis(blocked_ms.load(Ordering::Relaxed));
    if started.elapsed().saturating_sub(blocked) > limits.timeout {
        return ProgramError::failed(format!(
            "script exceeded its {} second budget",
            limits.timeout.as_secs()
        ));
    }
    if message.contains("out of memory") {
        return ProgramError::failed(format!(
            "script exceeded its {} MiB memory budget",
            limits.max_memory_bytes.max(1024 * 1024) / (1024 * 1024)
        ));
    }
    ProgramError::failed(message)
}

pub(super) fn js_to_json<'js>(ctx: &Ctx<'js>, value: &JsValue<'js>) -> Result<Value, String> {
    if value.is_undefined() {
        return Ok(Value::Null);
    }
    let text = ctx
        .json_stringify(value.clone())
        .map_err(|error| format!("failed to read tool arguments: {error}"))?;
    let Some(text) = text else {
        return Ok(Value::Null);
    };
    let text = text
        .to_string()
        .map_err(|error| format!("failed to read tool arguments: {error}"))?;
    serde_json::from_str(&text).map_err(|error| format!("failed to read tool arguments: {error}"))
}

pub(super) fn render_result<'js>(ctx: &Ctx<'js>, value: &JsValue<'js>) -> String {
    if value.is_undefined() {
        return String::new();
    }
    match ctx.json_stringify(value.clone()) {
        Ok(Some(text)) => {
            let text = text.to_string_lossy().unwrap_or_default();
            match serde_json::from_str::<Value>(&text) {
                Ok(Value::String(text)) => text,
                Ok(other) => serde_json::to_string_pretty(&other).unwrap_or(text),
                Err(_) => text,
            }
        }
        Ok(None) => String::new(),
        Err(error) => {
            let failure = classify_js_error(ctx, error);
            format!("[unserialisable return value: {}]", failure.message)
        }
    }
}
