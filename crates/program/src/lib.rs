//! Code Mode: run one sandboxed JavaScript script that calls Hilo's tools as
//! functions.
//!
//! The model sees a single `execute` tool instead of the tool list. The script
//! runs in an embedded QuickJS engine with no filesystem, network, or clock of
//! its own: every effect goes through a host call that the caller resolves
//! through its own permission layer, exactly like a direct tool call.
//!
//! This crate owns only the interpreter and the host-call bridge. It has no
//! dependency on the agent, provider, configuration, or tool registry.

use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, AtomicUsize, Ordering},
        mpsc::{RecvTimeoutError, Sender},
    },
    time::{Duration, Instant},
};

use rquickjs::{Context, Ctx, Error as JsError, Exception, Function, Runtime, Value as JsValue};
use serde_json::{Value, json};
use tokio::sync::mpsc::UnboundedSender;

/// Name of the single tool advertised in Code Mode.
pub const TOOL_NAME: &str = "execute";

/// The script has no side effects of its own: every effect is a nested tool
/// call, so the caller classifies this tool as read-only and each nested call
/// carries its own risk.
pub fn parameters() -> Value {
    json!({
        "type": "object",
        "properties": {
            "code": {
                "type": "string",
                "description": "JavaScript (ES2020) script to run. Tool functions are available; the returned value is sent back."
            }
        },
        "required": ["code"]
    })
}

/// The `execute` tool definition, without tying this crate to the caller's
/// provider or registry types. `tools` are the tool names available to the
/// script, and the advertised API summary is generated from them.
#[derive(Debug, Clone)]
pub struct Definition {
    pub name: String,
    pub description: String,
    pub parameters: Value,
}

pub fn definition(tools: &[&str]) -> Definition {
    let mut description = String::from(
        "Run one JavaScript (ES2020) script that calls Hilo's tools as functions.\n\
         Prefer this over many separate tool calls when a task needs loops, \
         filtering, or several dependent steps: intermediate output stays in \
         the script and only the value you return is sent back.\n\n\
         Functions:\n",
    );
    for (name, signature, summary) in SIGNATURES {
        if !tools.contains(name) {
            continue;
        }
        description.push_str(&format!("  {signature:<38} {summary}\n"));
    }
    for name in tools {
        if !SIGNATURES.iter().any(|(tool, _, _)| tool == name) {
            description.push_str(&format!(
                "  {:<38} {}\n",
                format!("{name}(args)"),
                "call the tool with a JSON object argument"
            ));
        }
    }
    description.push_str(&format!(
        "  {:<38} {}\n",
        "tool(name, args)", "any tool above, by name, with a JSON object"
    ));
    description.push_str(
        "\nFunctions behave exactly like the corresponding tool call, including \
         permissions and output truncation. Every function also accepts one \
         JSON object with the tool's named arguments, for example \
         `read({ path: \"notes.txt\", limit: 40 })`. A failing tool throws a \
         JavaScript error: use `try { ... } catch (e) { ... }` when the \
         script should continue. `e.message` is the failure message.\n\
         The script is synchronous and has no filesystem, network, clock, or \
         Node.js APIs; `Date` is not available. Standard JavaScript strings, \
         arrays, objects, and `JSON` work normally, for example \
         `text.split(\"\\n\")` returns an array of lines and `s.trim()` stays a \
         string. `print(...)` and `console.log(...)` are collected as output. \
         Return a value with `return` or end with an expression; strings are \
         returned as-is and objects/arrays as JSON. Only the returned value \
         (plus anything you print) reaches you, so keep it small and relevant.",
    );

    Definition {
        name: TOOL_NAME.to_string(),
        description,
        parameters: parameters(),
    }
}

/// Documented script functions. Unknown tools get a generated object-call
/// signature, and the caller's consistency test checks that every registered
/// tool appears in the generated definition.
const SIGNATURES: &[(&str, &str, &str)] = &[
    (
        "read",
        "read(path) / read(path, limit)",
        "read a file with line numbers",
    ),
    ("write", "write(path, content)", "replace a file's contents"),
    (
        "edit",
        "edit(path, old, new)",
        "replace an exact string in a file",
    ),
    ("bash", "bash(command)", "run a shell command"),
    (
        "web_search",
        "web_search(query) / web_search(query, max_results)",
        "search the public web",
    ),
    (
        "web_fetch",
        "web_fetch(url) / web_fetch(url, format)",
        "fetch a URL as markdown, text, or html",
    ),
    (
        "ask_user",
        "ask_user({ questions: [...] })",
        "ask the user structured choice questions",
    ),
];

/// Budgets for one script run.
#[derive(Debug, Clone)]
pub struct Limits {
    /// Wall-clock budget, excluding time spent waiting on tool calls.
    pub timeout: Duration,
    /// How long a single nested call may block before the script gives up.
    /// Covers an approval prompt plus the tool's own timeout.
    pub reply_timeout: Duration,
    pub max_tool_calls: usize,
    pub max_output_bytes: usize,
    /// QuickJS heap limit. Exceeding it fails the script instead of letting it
    /// exhaust the host process.
    pub max_memory_bytes: usize,
}

/// A cooperative cancellation signal observed by the interpreter.
pub trait Cancellation: Send + Sync {
    fn is_cancelled(&self) -> bool;
}

/// A nested tool call the script asked for, plus the channel that answers it.
pub struct HostCall {
    pub name: String,
    pub arguments: Value,
    pub reply: Sender<HostReply>,
}

/// The result of one nested tool call, as the script sees it.
pub struct HostReply {
    pub content: String,
    pub is_error: bool,
}

impl HostReply {
    pub fn error(message: impl Into<String>) -> Self {
        Self {
            content: message.into(),
            is_error: true,
        }
    }
}

/// What a finished script produced.
#[derive(Debug, Clone)]
pub struct Output {
    pub text: String,
    pub calls: usize,
}

/// Why a script did not finish.
#[derive(Debug)]
pub enum ProgramError {
    /// The turn was cancelled; the caller reports its own cancelled error.
    Cancelled,
    /// The script failed to compile or run. Recoverable: the model sees this.
    Failed(String),
}

impl ProgramError {
    fn failed(message: impl Into<String>) -> Self {
        ProgramError::Failed(message.into())
    }
}

/// Run a script to completion. This is blocking: call it from a blocking
/// thread, never on an async worker.
pub fn run(
    code: &str,
    tools: &[&str],
    sender: UnboundedSender<HostCall>,
    limits: Limits,
    cancellation: Arc<dyn Cancellation>,
) -> Result<Output, ProgramError> {
    let script = code.trim();
    if script.is_empty() {
        return Err(ProgramError::failed("the script was empty"));
    }

    let started = Instant::now();
    let blocked_ms = Arc::new(AtomicU64::new(0));
    let bridge = Bridge {
        sender,
        calls: Arc::new(AtomicUsize::new(0)),
        blocked_ms: Arc::clone(&blocked_ms),
        max_calls: limits.max_tool_calls,
        reply_timeout: limits.reply_timeout,
    };

    let runtime = Runtime::new().map_err(|error| {
        ProgramError::failed(format!("failed to start script runtime: {error}"))
    })?;
    runtime.set_memory_limit(limits.max_memory_bytes.max(1024 * 1024));
    runtime.set_max_stack_size(512 * 1024);
    {
        let cancellation = Arc::clone(&cancellation);
        let blocked_ms = Arc::clone(&blocked_ms);
        let timeout = limits.timeout;
        runtime.set_interrupt_handler(Some(Box::new(move || {
            if cancellation.is_cancelled() {
                return true;
            }
            let blocked = Duration::from_millis(blocked_ms.load(Ordering::Relaxed));
            started.elapsed().saturating_sub(blocked) > timeout
        })));
    }

    let context = Context::full(&runtime).map_err(|error| {
        ProgramError::failed(format!("failed to create script context: {error}"))
    })?;
    let result = context.with(|ctx| {
        run_in_context(
            &ctx,
            script,
            tools,
            &bridge,
            &limits,
            &cancellation,
            started,
            &blocked_ms,
        )
    });

    // Dropping the context releases every JS value before the runtime does.
    drop(context);
    drop(runtime);
    result
}

#[allow(clippy::too_many_arguments)]
fn run_in_context<'js>(
    ctx: &Ctx<'js>,
    script: &str,
    tools: &[&str],
    bridge: &Bridge,
    limits: &Limits,
    cancellation: &Arc<dyn Cancellation>,
    started: Instant,
    blocked_ms: &Arc<AtomicU64>,
) -> Result<Output, ProgramError> {
    let named: Arc<Vec<String>> = Arc::new(tools.iter().map(|name| (*name).to_string()).collect());
    let printed = Arc::new(Mutex::new(String::new()));

    {
        let bridge = bridge.clone();
        let named = Arc::clone(&named);
        let call = Function::new(
            ctx.clone(),
            move |ctx: Ctx<'js>,
                  name: String,
                  arguments: JsValue<'js>|
                  -> rquickjs::Result<String> {
                if !named.iter().any(|tool| tool == &name) {
                    let message = format!("unknown tool '{name}'; available: {}", named.join(", "));
                    return Err(Exception::throw_message(&ctx, &message));
                }
                let arguments = js_to_json(&ctx, &arguments)
                    .map_err(|message| Exception::throw_message(&ctx, &message))?;
                if !arguments.is_object() {
                    return Err(Exception::throw_message(
                        &ctx,
                        "tool arguments must be a JSON object",
                    ));
                }
                bridge
                    .call(&name, arguments)
                    .map_err(|message| Exception::throw_message(&ctx, &message))
            },
        )
        .map_err(|error| ProgramError::failed(format!("failed to install tool bridge: {error}")))?;
        ctx.globals().set("__hilo_call", call).map_err(|error| {
            ProgramError::failed(format!("failed to install tool bridge: {error}"))
        })?;
    }

    {
        let printed = Arc::clone(&printed);
        let cap = limits.max_output_bytes.saturating_mul(2);
        let print = Function::new(ctx.clone(), move |text: String| {
            if let Ok(mut buffer) = printed.lock() {
                let room = cap.saturating_sub(buffer.len());
                if room > 0 {
                    let piece = truncate_prefix(&text, room);
                    buffer.push_str(piece);
                    if buffer.len() < cap {
                        buffer.push('\n');
                    }
                }
            }
        })
        .map_err(|error| {
            ProgramError::failed(format!("failed to install print handler: {error}"))
        })?;
        ctx.globals().set("__hilo_print", print).map_err(|error| {
            ProgramError::failed(format!("failed to install print handler: {error}"))
        })?;
    }

    let names_json = serde_json::to_string(tools)
        .map_err(|error| ProgramError::failed(format!("failed to describe tools: {error}")))?;
    let prelude = PRELUDE.replace("__HILO_TOOLS__", &names_json);
    if let Err(error) = ctx.eval::<JsValue, _>(prelude) {
        let failure = classify_js_error(ctx, error);
        return Err(ProgramError::failed(format!(
            "failed to initialise script runtime: {}",
            failure.message
        )));
    }

    let value = match ctx.eval::<JsValue, _>(script) {
        Ok(value) => value,
        Err(error) => {
            let failure = classify_js_error(ctx, error);
            if failure.syntax {
                // A bare script cannot use top-level `return`; a wrapped one
                // cannot end with a bare expression. Accept whichever style
                // the model wrote without re-running any side effects.
                let wrapped = format!("(function () {{\n{script}\n}})()");
                match ctx.eval::<JsValue, _>(wrapped) {
                    Ok(value) => value,
                    Err(inner) => {
                        let inner = classify_js_error(ctx, inner);
                        let message = if inner.syntax {
                            format!("script failed to compile:\n{}", failure.message)
                        } else {
                            inner.message
                        };
                        return Err(failure_error(
                            message,
                            cancellation,
                            started,
                            blocked_ms,
                            limits,
                        ));
                    }
                }
            } else {
                return Err(failure_error(
                    failure.message,
                    cancellation,
                    started,
                    blocked_ms,
                    limits,
                ));
            }
        }
    };

    let mut text = String::new();
    if let Ok(buffer) = printed.lock() {
        let buffer = buffer.trim_end();
        if !buffer.is_empty() {
            text.push_str(buffer);
            text.push('\n');
        }
    }
    let rendered = render_result(ctx, &value);
    if !rendered.trim().is_empty() {
        text.push_str(&rendered);
    }
    if text.trim().is_empty() {
        text.push_str("(the script returned no output)");
    }

    Ok(Output {
        text: truncate_bytes(&text, limits.max_output_bytes),
        calls: bridge.calls.load(Ordering::Relaxed),
    })
}

/// Script-side prelude. It removes the raw Rust bridge globals and the clock,
/// then installs only `tool`, the per-tool functions, and `print`/`console`.
/// Must run before model-authored code and must not fetch anything.
const PRELUDE: &str = r#"(function () {
  "use strict";
  const names = __HILO_TOOLS__;
  const known = new Set(names);
  const rawCall = globalThis.__hilo_call;
  const rawPrint = globalThis.__hilo_print;
  delete globalThis.__hilo_call;
  delete globalThis.__hilo_print;
  delete globalThis.Date;

  const format = (value) => {
    if (typeof value === "string") return value;
    try {
      const json = JSON.stringify(value);
      return json === undefined ? String(value) : json;
    } catch (_) {
      return String(value);
    }
  };
  const print = (...args) => rawPrint(args.map(format).join(" "));
  globalThis.print = print;
  globalThis.console = Object.freeze({
    log: print,
    info: print,
    warn: print,
    error: print,
    debug: print
  });

  const call = (name, args) => rawCall(name, args === undefined ? {} : args);
  globalThis.tool = function (name, args) {
    if (!known.has(name)) {
      throw new Error("unknown tool '" + String(name) + "'; available: " + names.join(", "));
    }
    return call(name, args);
  };

  const helpers = {
    read(path, limit) {
      const args = { path };
      if (limit !== undefined) args.limit = limit;
      return call("read", args);
    },
    write(path, content) {
      return call("write", { path, content });
    },
    edit(path, oldText, newText) {
      return call("edit", { path, old_string: oldText, new_string: newText });
    },
    bash(command) {
      return call("bash", { command });
    },
    web_search(query, max_results) {
      const args = { query };
      if (max_results !== undefined) args.max_results = max_results;
      return call("web_search", args);
    },
    web_fetch(url, format) {
      const args = { url };
      if (format !== undefined) args.format = format;
      return call("web_fetch", args);
    }
  };

  for (const name of names) {
    const helper = Object.prototype.hasOwnProperty.call(helpers, name) ? helpers[name] : null;
    if (helper) {
      globalThis[name] = function (first, ...rest) {
        if (
          rest.length === 0 &&
          first !== null &&
          typeof first === "object" &&
          !Array.isArray(first)
        ) {
          return call(name, first);
        }
        return helper(first, ...rest);
      };
    } else {
      globalThis[name] = function (args) {
        return call(name, args);
      };
    }
  }
})();"#;

/// The script-side bridge to the caller. Every call blocks the interpreter
/// thread and waits for the caller to approve and run the tool.
#[derive(Clone)]
struct Bridge {
    sender: UnboundedSender<HostCall>,
    calls: Arc<AtomicUsize>,
    blocked_ms: Arc<AtomicU64>,
    max_calls: usize,
    reply_timeout: Duration,
}

impl Bridge {
    fn call(&self, name: &str, arguments: Value) -> Result<String, String> {
        let issued = self.calls.fetch_add(1, Ordering::Relaxed);
        if issued >= self.max_calls {
            return Err(format!(
                "script exceeded its budget of {} tool calls",
                self.max_calls
            ));
        }

        let (reply, response) = std::sync::mpsc::channel();
        if self
            .sender
            .send(HostCall {
                name: name.to_string(),
                arguments,
                reply,
            })
            .is_err()
        {
            return Err("the agent stopped accepting tool calls".to_string());
        }

        let started = Instant::now();
        let result = response.recv_timeout(self.reply_timeout);
        self.blocked_ms
            .fetch_add(started.elapsed().as_millis() as u64, Ordering::Relaxed);

        match result {
            Ok(reply) if reply.is_error => Err(reply.content),
            Ok(reply) => Ok(reply.content),
            Err(RecvTimeoutError::Timeout) => Err(format!(
                "tool '{name}' did not answer within {} seconds",
                self.reply_timeout.as_secs()
            )),
            Err(RecvTimeoutError::Disconnected) => Err(format!("tool '{name}' was cancelled")),
        }
    }
}

struct JsFailure {
    syntax: bool,
    message: String,
}

fn classify_js_error<'js>(ctx: &Ctx<'js>, error: JsError) -> JsFailure {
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

fn error_parts<'js>(ctx: &Ctx<'js>, thrown: &JsValue<'js>) -> (Option<String>, String) {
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

fn failure_error(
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

fn js_to_json<'js>(ctx: &Ctx<'js>, value: &JsValue<'js>) -> Result<Value, String> {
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

fn render_result<'js>(ctx: &Ctx<'js>, value: &JsValue<'js>) -> String {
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

fn truncate_prefix(text: &str, max: usize) -> &str {
    if text.len() <= max {
        return text;
    }
    let mut end = max;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

/// Truncate on a UTF-8 boundary and append a marker, matching the caller's
/// tool-output truncation format so Code Mode and direct mode report the same.
fn truncate_bytes(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_string();
    }
    let end = truncate_prefix(text, max).len();
    format!(
        "{}\n...[truncated {} bytes]",
        &text[..end],
        text.len().saturating_sub(end)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn limits() -> Limits {
        Limits {
            timeout: Duration::from_secs(120),
            reply_timeout: Duration::from_secs(425),
            max_tool_calls: 64,
            max_output_bytes: 20_000,
            max_memory_bytes: 64 * 1024 * 1024,
        }
    }

    struct NeverCancel;

    impl Cancellation for NeverCancel {
        fn is_cancelled(&self) -> bool {
            false
        }
    }

    fn never() -> Arc<dyn Cancellation> {
        Arc::new(NeverCancel)
    }

    struct Flag(std::sync::atomic::AtomicBool);

    impl Cancellation for Flag {
        fn is_cancelled(&self) -> bool {
            self.0.load(Ordering::Relaxed)
        }
    }

    #[test]
    fn definition_documents_available_tools() {
        let names = [
            "read",
            "write",
            "edit",
            "bash",
            "web_search",
            "web_fetch",
            "custom",
        ];
        let definition = definition(&names);
        for name in names {
            assert!(
                definition.description.contains(name),
                "tool '{name}' has no documented script function"
            );
        }
        assert!(definition.description.contains("read(path)"));
        assert!(definition.description.contains("custom(args)"));
        assert!(definition.description.contains("JavaScript"));
        assert_eq!(definition.name, TOOL_NAME);
        assert_eq!(definition.parameters, parameters());
    }

    #[test]
    fn custom_tool_documentation_describes_its_object_form() {
        let definition = definition(&["custom"]);
        assert!(definition.description.contains("custom(args)"));
        assert!(!definition.description.contains("read(path)"));
    }

    #[test]
    fn rejects_an_empty_script() {
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let error = run("   ", &[], tx, limits(), never()).unwrap_err();
        assert!(matches!(error, ProgramError::Failed(message) if message.contains("empty")));
    }

    #[test]
    fn returns_the_last_expression() {
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let output = run("1 + 2", &[], tx, limits(), never()).unwrap();
        assert_eq!(output.text, "3");
        assert_eq!(output.calls, 0);
    }

    #[test]
    fn accepts_a_bare_return_statement() {
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let output = run("let x = 2; return x * 21;", &[], tx, limits(), never()).unwrap();
        assert_eq!(output.text, "42");
    }

    #[test]
    fn collects_printed_output_before_the_value() {
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let output = run(
            "print(\"working\"); console.log(\"also\"); \"done\"",
            &[],
            tx,
            limits(),
            never(),
        )
        .unwrap();
        assert_eq!(output.text, "working\nalso\ndone");
    }

    #[test]
    fn serialises_objects_and_arrays_as_json() {
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let output = run(
            "let files = [\"a.rs\", \"b.rs\"]; return { count: files.length, files };",
            &[],
            tx,
            limits(),
            never(),
        )
        .unwrap();
        assert!(output.text.contains("\"count\": 2"));
        assert!(output.text.contains("a.rs"));
    }

    #[test]
    fn branches_on_tool_results_with_native_strings() {
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let output = run(
            "let s = \"  hi  \"; `${s.trim().length}:${\"a\\nb\".split(\"\\n\").length}`",
            &[],
            tx,
            limits(),
            never(),
        )
        .unwrap();
        assert_eq!(output.text, "2:2");
    }

    #[test]
    fn reports_a_compile_error_to_the_model() {
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let error = run("let = ;", &[], tx, limits(), never()).unwrap_err();
        assert!(matches!(error, ProgramError::Failed(message) if message.contains("compile")));
    }

    #[test]
    fn exposes_no_clock_or_module_access() {
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let output = run(
            "return [typeof Date, typeof std, typeof os, typeof require].join(\",\");",
            &[],
            tx,
            limits(),
            never(),
        )
        .unwrap();
        assert_eq!(output.text, "undefined,undefined,undefined,undefined");
    }

    #[test]
    fn enforces_a_memory_budget() {
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let mut budget = limits();
        budget.max_memory_bytes = 2 * 1024 * 1024;
        budget.timeout = Duration::from_secs(10);
        let error = run(
            "const held = []; while (true) { held.push(\"x\".repeat(4096)); }",
            &[],
            tx,
            budget,
            never(),
        )
        .unwrap_err();
        assert!(matches!(error, ProgramError::Failed(message) if message.contains("memory")));
    }

    /// Stands in for Agent Core: answers host calls from a table.
    fn serve(
        mut rx: tokio::sync::mpsc::UnboundedReceiver<HostCall>,
        answer: impl Fn(&HostCall) -> HostReply + Send + 'static,
    ) -> std::thread::JoinHandle<()> {
        std::thread::spawn(move || {
            while let Some(call) = rx.blocking_recv() {
                let reply = answer(&call);
                let _ = call.reply.send(reply);
            }
        })
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn nested_calls_reach_the_host_and_return_text() {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let server = serve(rx, |call| {
            assert_eq!(call.name, "read");
            assert_eq!(call.arguments["path"], "a.txt");
            HostReply {
                content: "line one\nline two".to_string(),
                is_error: false,
            }
        });

        let output = tokio::task::spawn_blocking(move || {
            run(
                "const text = read(\"a.txt\"); return text.split(\"\\n\").length;",
                &["read"],
                tx,
                limits(),
                never(),
            )
        })
        .await
        .unwrap()
        .unwrap();

        server.join().unwrap();
        assert_eq!(output.text, "2");
        assert_eq!(output.calls, 1);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn object_helpers_forward_json_arguments() {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let server = serve(rx, |call| {
            assert_eq!(call.name, "edit");
            assert_eq!(call.arguments["path"], "a.txt");
            assert_eq!(call.arguments["old_string"], "old");
            assert_eq!(call.arguments["new_string"], "new");
            HostReply {
                content: "edited".to_string(),
                is_error: false,
            }
        });

        let output = tokio::task::spawn_blocking(move || {
            run(
                "return edit({ path: \"a.txt\", old_string: \"old\", new_string: \"new\" });",
                &["edit"],
                tx,
                limits(),
                never(),
            )
        })
        .await
        .unwrap()
        .unwrap();

        server.join().unwrap();
        assert_eq!(output.text, "edited");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_failing_tool_throws_and_can_be_caught() {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let server = serve(rx, |_| HostReply::error("permission denied by user"));

        let output = tokio::task::spawn_blocking(move || {
            run(
                "let value = \"\";\n\
                 try { value = read(\"secret\"); } catch (e) { value = \"blocked: \" + e.message; }\n\
                 value",
                &["read"],
                tx,
                limits(),
                never(),
            )
        })
        .await
        .unwrap()
        .unwrap();

        server.join().unwrap();
        assert!(output.text.contains("blocked"));
        assert!(output.text.contains("permission denied"));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn unknown_tool_names_are_reported() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let output = tokio::task::spawn_blocking(move || {
            run(
                "let message = \"\";\n\
                 try { tool(\"nope\", {}); } catch (e) { message = e.message; }\n\
                 message",
                &["read"],
                tx,
                limits(),
                never(),
            )
        })
        .await
        .unwrap()
        .unwrap();
        assert!(rx.try_recv().is_err(), "nothing reached the host");
        assert!(output.text.contains("unknown tool"));
        assert!(output.text.contains("read"));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn enforces_the_tool_call_budget() {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let server = serve(rx, |_| HostReply {
            content: "ok".to_string(),
            is_error: false,
        });

        let mut budget = limits();
        budget.max_tool_calls = 2;
        let error = tokio::task::spawn_blocking(move || {
            run(
                "for (let i = 0; i < 5; i++) { read(\"a\"); }",
                &["read"],
                tx,
                budget,
                never(),
            )
        })
        .await
        .unwrap()
        .unwrap_err();

        server.join().unwrap();
        assert!(matches!(error, ProgramError::Failed(message) if message.contains("budget")));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn stops_a_runaway_script_on_the_wall_clock() {
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let mut budget = limits();
        budget.timeout = Duration::from_millis(50);
        let error = tokio::task::spawn_blocking(move || {
            run(
                "let i = 0; while (true) { i += 1; }",
                &[],
                tx,
                budget,
                never(),
            )
        })
        .await
        .unwrap()
        .unwrap_err();
        assert!(matches!(error, ProgramError::Failed(message) if message.contains("budget")));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn reports_cancellation_to_the_agent() {
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let cancellation = Arc::new(Flag(std::sync::atomic::AtomicBool::new(false)));
        let cancel = Arc::clone(&cancellation);

        let handle = tokio::task::spawn_blocking(move || {
            run(
                "let i = 0; while (true) { i += 1; }",
                &[],
                tx,
                limits(),
                cancellation,
            )
        });
        tokio::time::sleep(Duration::from_millis(30)).await;
        cancel.0.store(true, Ordering::Relaxed);

        assert!(matches!(
            handle.await.unwrap().unwrap_err(),
            ProgramError::Cancelled
        ));
    }
}
