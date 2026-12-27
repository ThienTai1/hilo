//! Interpreter, bridge, and sandbox behaviour tests.

use std::sync::{Arc, atomic::Ordering};
use std::time::Duration;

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
