//! Code Mode tool definition and generated JavaScript API documentation.

use serde_json::{Value, json};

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
