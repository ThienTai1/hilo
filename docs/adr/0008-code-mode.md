# ADR 0008: Code Mode — one scripted tool instead of a tool list

## Status
Accepted

## Context
Every tool definition is sent on every request, and every tool result is
appended to history and re-read on later turns. Cloudflare ("Code Mode") and
Anthropic ("Code execution with MCP") independently showed large token savings
by letting the model write code against a typed API instead of making one call
per turn: the code loops and filters, and only its return value enters context.

Hilo has six tools, so definition bloat is small. The actual cost is result
churn on loop-shaped work: `web_search` → `web_fetch` → `read` → `edit` chains
send every intermediate payload back through the model.

Constraints from this repository:

- Rust only, no runtime bridge or agent framework.
- Every tool call must pass through `crates/core/src/permission/` before
  execution.
- Session history is append-only and must stay a valid provider conversation.
- Cancellation is cooperative and must reach inside long-running work.
- Code Mode scripts must not receive filesystem, network, or clock access of
  their own.

## Decision
Add an opt-in Code Mode: `runtime.tool_mode = "code"` (or `--code-mode`)
advertises a single `execute` tool.

- The interpreter is **JavaScript (ES2020)** embedded through **QuickJS**
  (`rquickjs`). Models write JavaScript reliably, and QuickJS provides heap,
  stack, and interrupt limits needed to bound execution.
- The interpreter and host bridge live in a standalone `hilo-program` crate
  (`crates/program/`) with no dependency on `hilo-core`. The crate owns the
  QuickJS runtime, script description, limits, host-call types, and evaluation.
  `hilo-core` adapts its runtime configuration, provider tool definition, risk
  classification, and `Cancellation` in `crates/core/src/program.rs`.
- The agent creates a fresh QuickJS runtime per script and exposes only the
  tool functions Hilo chooses. `Date` is deleted, the raw bridge globals are
  removed after installing the prelude, and no Node.js or QuickJS `std`/`os`
  modules are loaded, so scripts have no filesystem, network, or clock access.
  `print`/`console.log` are captured into the returned text.
- Each registered tool is exposed as a function (`read(path)`,
  `web_search(query)`, `edit(path, old, new)`, …) plus a universal
  `tool(name, args)`. The tool description is generated from the registry's
  names, and a test fails if a registered tool has no documented function.
- The interpreter runs on `spawn_blocking`. Each tool call is posted over an
  unbounded channel to the agent task, which handles it with the existing
  `execute_call`: risk classification, approval, activity events, timeout, and
  cancellation are all unchanged. The script thread blocks on a reply.
- `execute` itself is classified read-only and goes through the permission layer
  like any other call; the nested calls it triggers are approved individually,
  so `AlwaysAllow` and policy `Deny` keep their existing meaning.
- Context and persistence keep one assistant tool call (`execute`) and one tool
  result (its return value). Nested calls are presentation-only, visible live in
  the CLI/TUI and not replayed to the model.
- Budgets: `program_timeout_secs` (wall clock, excluding time blocked inside a
  tool call or approval prompt), `program_max_tool_calls`,
  `program_max_output_bytes`, plus a QuickJS heap limit (64 MiB), stack limit,
  and an interrupt handler checked during execution.
- Cancellation flows through the shared `Cancellation` token adapted behind the
  `hilo-program` cancellation trait: the interrupt handler terminates the
  interpreter, and a blocked tool call is released by the agent task.

## Alternatives
- **Rhai**: initially chosen for a pure-Rust engine with no C dependency, then
  replaced. Its language is less familiar to models than JavaScript, requiring
  extra prompt guidance and error recovery.
- **Boa (pure-Rust JavaScript)**: rejected because it is still experimental and
  slower, with no reliable heap limit for sandboxing.
- **Starlark**: rejected because it lacks `while` loops and `try`/`catch`, which
  scripts commonly need for tool-error recovery.
- **Lua (`mlua`)**: rejected because it is less familiar to models than
  JavaScript.
- **No interpreter (JSON step list)**: rejected; without loops or composition
  the token win disappears.
- **Replace direct mode entirely**: rejected. Code Mode changes what the model
  sees, not what it may do, and a bad script has no fallback. Direct mode stays
  the default.
- **Fail nested calls that need approval**: rejected. It would force a wasted
  model turn on the common "read a file, then run a check" path. Prompting
  mid-script preserves the invariant that every call is reviewed.
- **Pre-approve the whole script by static analysis**: rejected. "Which tools
  might this code call" is not reliably decidable, so it would be weaker than
  per-call approval.

## Consequences
- Loop-shaped work keeps intermediate output out of the context window.
- The permission model is unchanged: no tool gains an approval shortcut.
- The transcript shows the `execute` call plus each nested call as it happens,
  so a script is auditable while it runs.
- Two failure surfaces are new: script compile/runtime errors (returned to the
  model as a failed `execute` result) and interpreter limits (surfaced the same
  way). Neither aborts the turn.
- `rquickjs` adds a bundled C engine dependency and native build surface, but
  no external runtime is required.
- Code Mode is not a sandbox for the tools themselves: `bash` still runs with
  the user's OS permissions, exactly as in direct mode.
- The interpreter is isolated in `hilo-program`, so future engine changes do not
  touch the agent loop or permission layer.
