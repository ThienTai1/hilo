//! Code Mode: run one sandboxed script that calls Hilo's tools as functions.
//!
//! The model sees a single `execute` tool instead of the tool list. The script
//! runs in a Rhai engine with no filesystem, network, or clock of its own:
//! every effect goes through a host call that Agent Core resolves through the
//! central permission layer, exactly like a direct tool call.
//!
//! Presentation and approval stay in Agent Core. This module only knows how to
//! interpret a script and how to ask the host to run a tool.

use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, AtomicUsize, Ordering},
        mpsc::{RecvTimeoutError, Sender},
    },
    time::{Duration, Instant},
};

use rhai::{Array, Dynamic, Engine, EvalAltResult, ImmutableString, Map, Position};
use serde_json::{Value, json};
use tokio::sync::mpsc::UnboundedSender;

use crate::agent::Cancellation;
use crate::config::RuntimeConfig;
use crate::provider::ToolDefinition;
use crate::tools::ToolRegistry;

/// Name of the single tool advertised in Code Mode.
pub const TOOL_NAME: &str = "execute";

/// The script has no side effects of its own: every effect is a nested tool
/// call, so this tool is classified as read-only and each nested call carries
/// its own risk.
pub fn risk() -> crate::tools::Risk {
    crate::tools::Risk::ReadOnly
}

/// JSON schema for the `execute` tool.
pub fn parameters() -> Value {
    json!({
        "type": "object",
        "properties": {
            "code": {
                "type": "string",
                "description": "Rhai script to run. Tool functions are available; the returned value is sent back."
            }
        },
        "required": ["code"]
    })
}

/// The `execute` tool definition, with an API summary generated from the
/// registry so the advertised functions cannot drift from the real tools.
pub fn definition(tools: &ToolRegistry) -> ToolDefinition {
    let mut description = String::from(
        "Run one Rhai script that calls Hilo's tools as functions.\n\
         Prefer this over many separate tool calls when a task needs loops, \
         filtering, or several dependent steps: intermediate output stays in \
         the script and only the value you return is sent back.\n\n\
         Functions:\n",
    );
    for (name, signature, summary) in SIGNATURES {
        description.push_str(&format!("  {signature:<38} {summary}\n"));
        debug_assert!(
            tools.get(name).is_some(),
            "documented function '{name}' is not a registered tool"
        );
    }
    description.push_str(&format!(
        "  {:<38} {}\n",
        "tool(name, #{ ... })", "any tool above, by name, with JSON arguments"
    ));
    description.push_str(
        "\nFunctions behave exactly like the corresponding tool call, including \
         permissions and output truncation. A failing tool throws a runtime \
         error: wrap it in try/catch when the script should continue. In Rhai \
         try/catch is a statement, so assign inside it, for example:\n\
         let text = \"\";\n\
         try { text = read(\"missing\"); } catch (e) { text = \"\"; }\n\
         Strings are Rhai strings: `s.split(\"\\n\")` or `lines(s)` returns an \
         array of lines, and `s.trim()` stays a string.\n\
         Return a string, or another value: arrays and maps are returned as \
         JSON. Only the returned value (plus anything you print) reaches you, so \
         keep it small and relevant.",
    );

    ToolDefinition {
        name: TOOL_NAME.to_string(),
        description,
        parameters: parameters(),
    }
}

/// Documented script functions. Every registered tool must appear here; the
/// `definition` test enforces that.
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
    ("ls", "ls() / ls(path)", "list a directory"),
    (
        "grep",
        "grep(pattern) / grep(pattern, path)",
        "search file contents",
    ),
    ("find", "find(glob)", "find files by path glob"),
    ("bash", "bash(command)", "run a shell command"),
    ("git_status", "git_status()", "show working tree status"),
    ("git_diff", "git_diff()", "show the unstaged diff"),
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
    /// Interpreter operations, a backstop against runaway scripts.
    pub max_operations: u64,
}

impl Limits {
    pub fn from_runtime(runtime: &RuntimeConfig) -> Self {
        Self {
            timeout: Duration::from_secs(runtime.program_timeout_secs.max(1)),
            reply_timeout: Duration::from_secs(
                runtime.approval_timeout_secs + runtime.tool_timeout_secs + 60,
            ),
            max_tool_calls: runtime.program_max_tool_calls.max(1),
            max_output_bytes: runtime.program_max_output_bytes.max(1),
            max_operations: 50_000_000,
        }
    }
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
    /// The turn was cancelled; the caller reports `HiloError::Cancelled`.
    Cancelled,
    /// The script failed to compile or run. Recoverable: the model sees this.
    Failed(String),
}

impl ProgramError {
    fn failed(message: impl Into<String>) -> Self {
        ProgramError::Failed(message.into())
    }
}

/// Run a script to completion. This is blocking: call it from
/// `spawn_blocking`, never on a Tokio worker.
pub fn run(
    code: &str,
    tools: &[&'static str],
    sender: UnboundedSender<HostCall>,
    limits: Limits,
    cancellation: Cancellation,
) -> Result<Output, ProgramError> {
    let script = code.trim();
    if script.is_empty() {
        return Err(ProgramError::failed("the script was empty"));
    }

    let blocked_ms = Arc::new(AtomicU64::new(0));
    let bridge = Bridge {
        sender,
        calls: Arc::new(AtomicUsize::new(0)),
        blocked_ms: Arc::clone(&blocked_ms),
        max_calls: limits.max_tool_calls,
        reply_timeout: limits.reply_timeout,
    };

    let printed = Arc::new(Mutex::new(String::new()));
    let mut engine = Engine::new();
    engine.set_max_operations(limits.max_operations);
    engine.set_max_call_levels(16);
    engine.set_max_expr_depths(64, 64);

    {
        let printed = Arc::clone(&printed);
        let cap = limits.max_output_bytes.saturating_mul(2);
        engine.on_print(move |text| {
            if let Ok(mut buffer) = printed.lock()
                && buffer.len() < cap
            {
                buffer.push_str(text);
                buffer.push('\n');
            }
        });
    }
    {
        let printed = Arc::clone(&printed);
        let cap = limits.max_output_bytes.saturating_mul(2);
        engine.on_debug(move |text, _source, _position| {
            if let Ok(mut buffer) = printed.lock()
                && buffer.len() < cap
            {
                buffer.push_str(text);
                buffer.push('\n');
            }
        });
    }

    let started = Instant::now();
    let timeout = limits.timeout;
    {
        let cancellation = cancellation.clone();
        let blocked_ms = Arc::clone(&blocked_ms);
        engine.on_progress(move |_| {
            if cancellation.is_cancelled() {
                return Some(Dynamic::from("cancelled"));
            }
            let blocked = Duration::from_millis(blocked_ms.load(Ordering::Relaxed));
            if started.elapsed().saturating_sub(blocked) > timeout {
                return Some(Dynamic::from("timeout"));
            }
            None
        });
    }

    register_tools(&mut engine, &bridge, tools);

    let ast = match engine.compile(script) {
        Ok(ast) => ast,
        Err(first) => {
            // A bare script cannot use `return`, and a wrapped one cannot
            // declare top-level `fn`s. Accept whichever style the model wrote.
            let wrapped = format!("fn __hilo_main() {{\n{script}\n}}\n__hilo_main()");
            match engine.compile(&wrapped) {
                Ok(ast) => ast,
                Err(_) => {
                    return Err(ProgramError::failed(format!(
                        "script failed to compile:\n{first}"
                    )));
                }
            }
        }
    };

    let value: Dynamic = match engine.eval_ast(&ast) {
        Ok(value) => value,
        Err(error) => {
            return Err(describe(
                error,
                &cancellation,
                started,
                &blocked_ms,
                timeout,
            ));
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
    let rendered = render_value(value);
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

/// Map an interpreter error to a result the model can act on. Cancellation and
/// timeouts terminate the interpreter through the progress callback, so they
/// arrive here as ordinary errors and must be recognised.
fn describe(
    error: Box<EvalAltResult>,
    cancellation: &Cancellation,
    started: Instant,
    blocked_ms: &AtomicU64,
    timeout: Duration,
) -> ProgramError {
    if cancellation.is_cancelled() {
        return ProgramError::Cancelled;
    }
    let blocked = Duration::from_millis(blocked_ms.load(Ordering::Relaxed));
    if started.elapsed().saturating_sub(blocked) > timeout {
        return ProgramError::failed(format!(
            "script exceeded its {} second budget",
            timeout.as_secs()
        ));
    }
    ProgramError::failed(error.to_string())
}

fn register_tools(engine: &mut Engine, bridge: &Bridge, tools: &[&'static str]) {
    register_string_helpers(engine);

    let known: Vec<String> = tools.iter().map(|name| name.to_string()).collect();

    // Universal form: `tool("grep", #{ pattern: "TODO", include: "*.rs" })`.
    // Not named `call`: Rhai reserves that for function pointers.
    {
        let bridge = bridge.clone();
        let known = known.clone();
        engine.register_fn("tool", move |name: ImmutableString, args: Map| {
            let name = name.to_string();
            if !known.iter().any(|tool| tool == &name) {
                return Err(script_error(format!(
                    "unknown tool '{name}'; available: {}",
                    known.join(", ")
                )));
            }
            bridge.call(&name, Value::Object(to_object(&args)))
        });
    }

    // One map-argument form per tool, so a new tool needs no new binding.
    for tool in tools {
        let bridge = bridge.clone();
        let name = *tool;
        engine.register_fn(name, move |args: Map| {
            bridge.call(name, Value::Object(to_object(&args)))
        });
    }

    // Ergonomic positional forms for the common calls.
    let b = bridge.clone();
    engine.register_fn("read", move |path: ImmutableString| {
        b.call("read", json!({ "path": path.to_string() }))
    });
    let b = bridge.clone();
    engine.register_fn("read", move |path: ImmutableString, limit: i64| {
        b.call("read", json!({ "path": path.to_string(), "limit": limit }))
    });
    let b = bridge.clone();
    engine.register_fn(
        "write",
        move |path: ImmutableString, content: ImmutableString| {
            b.call(
                "write",
                json!({ "path": path.to_string(), "content": content.to_string() }),
            )
        },
    );
    let b = bridge.clone();
    engine.register_fn(
        "edit",
        move |path: ImmutableString, old: ImmutableString, new: ImmutableString| {
            b.call(
                "edit",
                json!({
                    "path": path.to_string(),
                    "old_string": old.to_string(),
                    "new_string": new.to_string(),
                }),
            )
        },
    );
    let b = bridge.clone();
    engine.register_fn("ls", move || b.call("ls", json!({})));
    let b = bridge.clone();
    engine.register_fn("ls", move |path: ImmutableString| {
        b.call("ls", json!({ "path": path.to_string() }))
    });
    let b = bridge.clone();
    engine.register_fn("grep", move |pattern: ImmutableString| {
        b.call("grep", json!({ "pattern": pattern.to_string() }))
    });
    let b = bridge.clone();
    engine.register_fn(
        "grep",
        move |pattern: ImmutableString, path: ImmutableString| {
            b.call(
                "grep",
                json!({ "pattern": pattern.to_string(), "path": path.to_string() }),
            )
        },
    );
    let b = bridge.clone();
    engine.register_fn("find", move |pattern: ImmutableString| {
        b.call("find", json!({ "pattern": pattern.to_string() }))
    });
    let b = bridge.clone();
    engine.register_fn("bash", move |command: ImmutableString| {
        b.call("bash", json!({ "command": command.to_string() }))
    });
    let b = bridge.clone();
    engine.register_fn("git_status", move || b.call("git_status", json!({})));
    let b = bridge.clone();
    engine.register_fn("git_diff", move || b.call("git_diff", json!({})));
}

/// The script-side bridge to Agent Core. Every call blocks the interpreter
/// thread and waits for the agent task to approve and run the tool.
#[derive(Clone)]
struct Bridge {
    sender: UnboundedSender<HostCall>,
    calls: Arc<AtomicUsize>,
    blocked_ms: Arc<AtomicU64>,
    max_calls: usize,
    reply_timeout: Duration,
}

impl Bridge {
    fn call(&self, name: &str, arguments: Value) -> Result<String, Box<EvalAltResult>> {
        let issued = self.calls.fetch_add(1, Ordering::Relaxed);
        if issued >= self.max_calls {
            return Err(script_error(format!(
                "script exceeded its budget of {} tool calls",
                self.max_calls
            )));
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
            return Err(script_error("the agent stopped accepting tool calls"));
        }

        let started = Instant::now();
        let result = response.recv_timeout(self.reply_timeout);
        self.blocked_ms
            .fetch_add(started.elapsed().as_millis() as u64, Ordering::Relaxed);

        match result {
            Ok(reply) if reply.is_error => Err(script_error(reply.content)),
            Ok(reply) => Ok(reply.content),
            Err(RecvTimeoutError::Timeout) => Err(script_error(format!(
                "tool '{name}' did not answer within {} seconds",
                self.reply_timeout.as_secs()
            ))),
            Err(RecvTimeoutError::Disconnected) => {
                Err(script_error(format!("tool '{name}' was cancelled")))
            }
        }
    }
}

fn script_error(message: impl Into<String>) -> Box<EvalAltResult> {
    EvalAltResult::ErrorRuntime(Dynamic::from(message.into()), Position::NONE).into()
}

/// Rhai's standard library returns `&str` from the trim family, which loses the
/// string type and breaks the obvious `text.trim().len()`. Models write that
/// constantly, so keep the value a string, and add a `lines` splitter.
fn register_string_helpers(engine: &mut Engine) {
    engine.register_fn("trim", |text: ImmutableString| {
        ImmutableString::from(text.trim())
    });
    engine.register_fn("trim_start", |text: ImmutableString| {
        ImmutableString::from(text.trim_start())
    });
    engine.register_fn("trim_end", |text: ImmutableString| {
        ImmutableString::from(text.trim_end())
    });
    engine.register_fn("lines", |text: ImmutableString| {
        text.lines()
            .map(|line| Dynamic::from(line.to_string()))
            .collect::<Array>()
    });
}

fn to_object(map: &Map) -> serde_json::Map<String, Value> {
    map.iter()
        .map(|(key, value)| (key.to_string(), dynamic_to_json(value)))
        .collect()
}

/// Convert an interpreter value into JSON without pulling in a serde bridge.
fn dynamic_to_json(value: &Dynamic) -> Value {
    if value.is_unit() {
        return Value::Null;
    }
    if let Some(boolean) = value.clone().try_cast::<bool>() {
        return Value::Bool(boolean);
    }
    if let Some(integer) = value.clone().try_cast::<i64>() {
        return Value::from(integer);
    }
    if let Some(float) = value.clone().try_cast::<f64>() {
        return Value::from(float);
    }
    if let Some(text) = value.clone().try_cast::<ImmutableString>() {
        return Value::String(text.to_string());
    }
    if let Some(array) = value.clone().try_cast::<Array>() {
        return Value::Array(array.iter().map(dynamic_to_json).collect());
    }
    if let Some(map) = value.clone().try_cast::<Map>() {
        return Value::Object(to_object(&map));
    }
    Value::String(value.to_string())
}

fn render_value(value: Dynamic) -> String {
    if let Some(text) = value.clone().try_cast::<ImmutableString>() {
        return text.to_string();
    }
    match dynamic_to_json(&value) {
        Value::Null => String::new(),
        Value::String(text) => text,
        other => serde_json::to_string_pretty(&other).unwrap_or_else(|_| other.to_string()),
    }
}

/// Truncate on a UTF-8 boundary, reusing the tool-output helper so code mode
/// and direct mode report truncation the same way.
fn truncate_bytes(text: &str, max: usize) -> String {
    crate::tools::types::truncate_bytes(text, max)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::RuntimeConfig;
    use crate::tools::default_registry;

    fn limits() -> Limits {
        Limits::from_runtime(&RuntimeConfig::default())
    }

    #[test]
    fn documents_every_registered_tool() {
        let registry = default_registry();
        let definition = definition(&registry);
        for name in registry.names() {
            assert!(
                SIGNATURES.iter().any(|(tool, _, _)| *tool == name),
                "tool '{name}' has no documented script function"
            );
        }
        assert!(definition.description.contains("read(path)"));
        assert!(definition.description.contains("Rhai script"));
        assert_eq!(definition.name, TOOL_NAME);
    }

    #[test]
    fn rejects_an_empty_script() {
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let error = run("   ", &[], tx, limits(), Cancellation::new()).unwrap_err();
        assert!(matches!(error, ProgramError::Failed(message) if message.contains("empty")));
    }

    #[test]
    fn returns_the_last_expression() {
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let output = run("1 + 2", &[], tx, limits(), Cancellation::new()).unwrap();
        assert_eq!(output.text, "3");
        assert_eq!(output.calls, 0);
    }

    #[test]
    fn accepts_a_bare_return_statement() {
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let output = run(
            "let x = 2; return x * 21;",
            &[],
            tx,
            limits(),
            Cancellation::new(),
        )
        .unwrap();
        assert_eq!(output.text, "42");
    }

    #[test]
    fn collects_printed_output_before_the_value() {
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let output = run(
            "print(\"working\"); \"done\"",
            &[],
            tx,
            limits(),
            Cancellation::new(),
        )
        .unwrap();
        assert_eq!(output.text, "working\ndone");
    }

    #[test]
    fn serialises_maps_and_arrays_as_json() {
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let output = run(
            "let files = [\"a.rs\", \"b.rs\"]; #{ count: files.len(), files: files }",
            &[],
            tx,
            limits(),
            Cancellation::new(),
        )
        .unwrap();
        assert!(output.text.contains("\"count\": 2"));
        assert!(output.text.contains("a.rs"));
    }

    #[test]
    fn string_helpers_keep_values_usable() {
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let output = run(
            "let s = \"  hi  \"; `${s.trim().len()}:${lines(\"a\\nb\").len()}`",
            &[],
            tx,
            limits(),
            Cancellation::new(),
        )
        .unwrap();
        assert_eq!(output.text, "2:2");
    }

    #[test]
    fn reports_a_compile_error_to_the_model() {
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let error = run("let = ;", &[], tx, limits(), Cancellation::new()).unwrap_err();
        assert!(matches!(error, ProgramError::Failed(message) if message.contains("compile")));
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
                "let text = read(\"a.txt\"); text.split(\"\\n\").len()",
                &["read"],
                tx,
                limits(),
                Cancellation::new(),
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
    async fn a_failing_tool_throws_and_can_be_caught() {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let server = serve(rx, |_| HostReply::error("permission denied by user"));

        let output = tokio::task::spawn_blocking(move || {
            run(
                "let value = \"\";\n\
                 try { value = read(\"secret\"); } catch (e) { value = \"blocked: \" + e; }\n\
                 value",
                &["read"],
                tx,
                limits(),
                Cancellation::new(),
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
                 try { tool(\"nope\", #{}); } catch (e) { message = e; }\n\
                 message",
                &["read"],
                tx,
                limits(),
                Cancellation::new(),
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
                "for i in 0..5 { read(\"a\"); }",
                &["read"],
                tx,
                budget,
                Cancellation::new(),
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
                "let i = 0; while true { i += 1; }",
                &[],
                tx,
                budget,
                Cancellation::new(),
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
        let cancellation = Cancellation::new();
        let cancel = cancellation.clone();

        let handle = tokio::task::spawn_blocking(move || {
            run(
                "let i = 0; while true { i += 1; }",
                &[],
                tx,
                limits(),
                cancellation,
            )
        });
        tokio::time::sleep(Duration::from_millis(30)).await;
        cancel.cancel();

        assert!(matches!(
            handle.await.unwrap().unwrap_err(),
            ProgramError::Cancelled
        ));
    }
}
