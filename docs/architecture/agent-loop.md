# The agent loop in Hilo

This document explains how one user prompt becomes model requests, tool calls,
and persisted session entries in the current codebase. The loop lives in
`crates/core/src/agent/core.rs`; everything else (CLI, TUI, providers, tools,
sessions) plugs into it through narrow interfaces.

For the surrounding module boundaries, see
[the architecture overview](./overview.md).

## 1. The mental model

A **session** is an append-only list of entries attached to one project
directory (the workspace), endpoint, and model. Nothing about the loop mutates
past entries.

A **turn** is everything the agent does for one user prompt:

1. Record the user message.
2. Ask the model for the next step.
3. If the model requested tools, run them and record their results.
4. Ask the model again with the updated history.
5. Repeat until the model answers with no tool calls, a limit is reached, or
   the turn is cancelled or fails.

One turn can therefore contain **many model requests**. Each model request is
one pass through the `for` loop in `Agent::run_turn_with_cancel`; each tool call
from a response is executed in order before the next model request is built.

```text
one user prompt
└── turn
    ├── model request 1 ──► assistant says "call read" ──► execute read
    ├── model request 2 ──► assistant says "call edit" ──► execute edit
    └── model request 3 ──► assistant gives final answer (no tool calls) ──► done
```

## 2. Who calls the loop

Both clients go through the same `App` method, which constructs an `Agent` and
calls `Agent::run_turn_with_cancel`:

```text
CLI (src/cli.rs) ─┐
                  ├─► App::run_turn_with_cancel (crates/core/src/app.rs)
TUI (src/tui) ────┘        │
                           ├─ resolve endpoint/provider from session metadata
                           ├─ read current config and project instructions
                           ├─ share session-scoped permission grants
                           ▼
                    Agent::run_turn_with_cancel (crates/core/src/agent/core.rs)
```

- `App` owns config, the provider registry, the session store, project
  instructions, and the shared `PermissionGrants`. A turn builds a fresh
  `Agent` from the current config, so config edits and `/model` switches take
  effect on the next turn.
- The CLI awaits the turn directly and renders through its own UI.
- The TUI spawns the turn as a Tokio task. `ChannelUi` forwards
  `AgentUi` callbacks as `UiEvent` messages; an approval is a `oneshot` from
  the TUI back to the agent task. When the turn ends, the task sends
  `UiEvent::Finished` carrying the updated session and result. The TUI clones
  the session before starting the task and adopts the returned session when the
  task finishes.

The `Agent` itself has no terminal or TUI dependency. Its collaborators are:

```text
Agent
├── provider: Arc<dyn Provider>       streams model output as StreamEvents
├── tools: Arc<ToolRegistry>          enabled tool definitions and lookup
├── permissions: PermissionLayer      policy + shared session/persistent grants
├── context: ContextBuilder           session entries → provider messages
├── runtime: RuntimeConfig            limits, timeouts, direct vs Code Mode
└── tool_context: ToolContext         working directory, output/read limits
```

Presentation and approval happen only through the `AgentUi` trait
(`crates/core/src/agent/ui.rs`).

## 3. Step by step through one turn

The implementation is `Agent::run_turn_with_cancel` in
`crates/core/src/agent/core.rs`.

### Step 0 — Validate and record the user input

The input is rejected if it is empty/whitespace-only, and the turn exits
immediately if cancellation was already requested. Otherwise the user message
is appended to the session through `SessionStore::append`, which writes one
`user` entry to the append-only JSONL log and returns the updated session.

### Step 1 — Choose the advertised tools

`Agent::tool_definitions()` asks the runtime mode:

- **Direct mode** (`runtime.tool_mode = "direct"`, default): advertise every
  registered built-in tool (`ask_user`, `read`, `write`, `edit`, `bash`,
  `web_search`, `web_fetch`).
- **Code Mode** (`runtime.tool_mode = "code"`): advertise only `execute`, whose
  description is generated from the registry so the documented script
  functions cannot drift from the real tools.

The same definitions are sent to the provider and passed to the context
builder (which lists their names in the system prompt).

### Step 2 — Build the request from persisted history

At the start of every model round the agent calls:

```rust
self.context.build(session, project_instructions, &definitions)
```

The context builder (`crates/core/src/context/builder.rs`) produces a fresh
message list:

1. A `system` message containing:
   - the base system prompt (how to work in a repository),
   - the session's working directory,
   - the advertised tool names (when there are tools),
   - discovered project instructions, if any,
   - optional step-by-step reasoning guidance when the endpoint's `thinking`
     setting is on.
2. The active session history, starting at the **latest** `Note` entry (or
   entry 0 when there is none). Entry mapping:
   - `User` → provider `user` message,
   - `Assistant` → provider `assistant` message including its tool calls,
   - `ToolResult` → provider `tool` message with `tool_call_id` and name,
   - `Reasoning` → **skipped**; it is display-only and never replayed,
   - `Note` → a system message introducing the compaction summary.

This is why compaction is non-destructive: old entries stay in the log, but
only the latest summary note and later entries are replayed. The request is:

```rust
ChatRequest {
    messages,
    tools: definitions.clone(),
    temperature: None,
}
```

### Step 3 — Stream the model response

`stream_response` calls `provider.stream_chat(request)` and consumes events
while watching the cancellation signal:

| `StreamEvent` | What the agent does |
|---------------|---------------------|
| `Reasoning(delta)` | Accumulate reasoning; forward to `ui.on_reasoning` |
| `Text(delta)` | Accumulate answer text; forward to `ui.on_text` |
| `ToolCall(call)` | Collect the complete tool call |
| `Usage(usage)` | Remember token usage for this request |
| `Done` | No-op; stream end also finishes the response |

After the stream ends, the agent reports usage (`ui.on_usage`) and appends
entries to the session in this order:

1. `Reasoning`, only if non-empty. This entry is for display and history
   inspection; the context builder will not send it back to the model.
2. `Assistant` with the accumulated text **and** the collected tool calls.
   This entry mirrors what the provider returned, including an empty-content
   assistant message whose only purpose is carrying tool calls.

### Step 4 — Finish or execute tools

- If the assistant response has **no tool calls**, the turn is complete. The
  agent returns `TurnOutcome` with the final text, tool-call count, final
  request usage, accumulated usage across every request in the turn, context
  token count, and elapsed wall time.
- If there **are tool calls**, each call is executed sequentially in the order
  received. For every call the agent:
  1. checks cancellation,
  2. executes it through `execute_call` (see next section),
  3. appends either a `ToolResult` from the returned `ToolOutcome`, or handles
     cancellation/fatal errors.

Tool execution failures are **data**. A missing file, denied approval, bad
argument, or tool timeout comes back as `ToolOutcome { is_error: true, ... }`,
is appended as a tool result, and lets the model see the error and recover on
the next round. Fatal errors (`Cancelled`, provider failure and similar) abort
the turn instead.

After all tool results are recorded, the loop starts the next model round.

### Step 5 — Stop conditions

The loop ends when any of these happens:

- the model answers without tool calls → `Ok(TurnOutcome)`,
- an explicitly configured iteration budget is exhausted →
  `HiloError::IterationLimit` (disabled by default),
- an explicitly configured turn wall-clock budget has elapsed at the start of a
  round → `HiloError::Timeout` (disabled by default),
- the user cancels → `HiloError::Cancelled`,
- a provider/configuration/session error is fatal → `Err(...)`.

## 4. What happens inside one tool call

`Agent::execute_call` is the single path used by direct tool calls **and** by
nested tool calls from Code Mode scripts.

```text
ToolCall from assistant
        │
        ▼
Is the tool known? (or is this Code Mode's `execute`?)
        │ no ──► ToolOutcome::error("unknown tool …") ──► on_tool_result
        ▼ yes
Classify risk via Tool::risk(args)   (execute itself is ReadOnly)
        │
        ▼
ui.on_tool_pending(call)
        │
        ▼
PermissionLayer::decide_for(name, risk)
        │
        ├── Allow ───────────────────────────────────────────┐
        ├── Deny ──► error outcome ──► on_tool_result         │
        └── Ask ──► ui.approve(request)                       │
                      (with approval timeout + cancellation)  │
                      ├── Allow / AlwaysAllow ────────────────┤
                      │      AlwaysAllow grants (name, risk)  │
                      │      for this app session             │
                      └── Reject / timeout ──► error outcome  │
        │                                                     │
        ▼                                                     ▼
ui.on_tool_start(call, scope)
        │
        ▼
execute with timeout: tool.execute(&tool_context, args)
   (or run_program for Code Mode's `execute`)
        │
        ▼
ui.on_tool_result(call, outcome, scope)
```

Important details:

- **Code Mode calls form a tree.** `ToolScope` identifies the parent call and
  nesting depth on every `AgentUi` tool callback, so TUI cards can render
  nested host calls beneath their `execute` parent.
- **Unknown tools never panic.** The model gets an error listing the available
  tools, and the turn can continue.
- **Risk classification comes from the tool and its arguments.** For example,
  `bash` can be `Shell` or `Destructive` depending on the command. See
  [tools and permissions](../guides/tools-and-permissions.md).
- **Approval decisions belong to core, not the UI.** The TUI only displays the
  request and returns an `ApprovalDecision`. Tools may provide a
  presentation-only `approval_preview` (for example a unified diff from `edit`
  or `write`) that is included in the `ApprovalRequest` and rendered in the TUI
  approval modal. `AlwaysAllow` calls
  `PermissionLayer::grant(name, risk)`. Grants are shared across turns in the
  same running app session through `App`'s `Arc<Mutex<PermissionGrants>>` and
  are not persisted across restarts.
- **Every call has an outer timeout** of `tool_timeout_secs + 5` seconds around
  `tool.execute`. Exceeding it becomes an error outcome for the model. Web
  tools also enforce their own HTTP timeout.
- **Interactive questions use the same UI boundary.** `Tool::question` lets a
  tool (currently `ask_user`) return a validated `QuestionRequest` instead of
  executing directly. The agent awaits `AgentUi::ask_user` under
  `approval_timeout_secs` and cancellation, then serializes the structured
  `QuestionResponse` as the tool result. A dismissed or timed-out prompt
  becomes a recoverable error result; timeout/cancellation closes the modal via
  `on_question_closed`. The TUI renders choices, multi-select toggles, and a
  custom/follow-up answer field; the CLI prints numbered choices and accepts a
  number, label, or custom text. `ask_user` is `ReadOnly`, so it needs no
  approval and works through Code Mode as a nested host call.
- **Cancellation is cooperative and has two scopes.** Turn cancellation
  (`Ctrl+C`, quitting, or an explicit `Cancellation::cancel`) returns
  `HiloError::Cancelled`; before execution and while waiting for approval or a
  question answer it stops immediately. The approval prompt is closed with
  `on_approval_closed` and question prompts with `on_question_closed` when
  they time out or are cancelled. During a tool call, the select drops the
  execution future when cancellation fires; tools remain responsible for their
  own bounded work. If a response contained several tool calls and turn
  cancellation happens partway through, every remaining unexecuted call is
  still appended as a `ToolResult` with `"tool call cancelled by user"` so the
  session never has an assistant tool call without a matching result. This
  keeps replayed provider conversations structurally valid.
- **Cancelling a single tool keeps the turn alive.** `Cancellation::cancel_tool`
  is a separate generation-based signal, used by the TUI's double-`Esc`
  confirmation. The running tool future is dropped (bash kills its process
  group), the call is recorded as an error `ToolResult` containing
  `"tool call cancelled by user"`, and the agent immediately continues the
  loop so the model sees the cancellation and can respond. Code Mode bridges
  both signals into the interpreter's script-local cancellation flag.

## 5. Compaction is a separate operation

Compaction always runs as an appended summary note, never as part of the tool
loop. It can be requested manually with `/compact` or triggered automatically
when a request reported at least 90% of the model's known context window
(`input_tokens + output_tokens`). The agent stores the latest request's total
in session metadata so a resumed turn can also compact before its first request.
Automatic compaction (and the `compacting…` TUI status / transcript divider) is
implemented through `AgentUi` callbacks; a recoverable summarization failure is
reported to the UI and the turn continues, while cancellation still aborts.

`Agent::compact_with_cancel`:

1. Finds the latest `Note` entry (or the beginning of the session).
2. Refuses with `nothing new to compact since the last summary` unless there is
   at least one non-reasoning entry after it.
3. Builds a one-off summarization request with a dedicated system prompt and
   the active history, with no tools advertised.
4. Calls `provider.chat` under the turn timeout and cancellation signal.
5. Rejects an empty summary.
6. Appends the summary as an `EntryKind::Note` and clears the stored context
   usage.

The old history remains on disk. The next turn's context builder starts replay
at that newest `Note`, so older entries are no longer sent to the model. A
later compaction summarizes from the previous note onward, producing a rolling
handoff.

## 6. Code Mode: still the same loop

With `runtime.tool_mode = "code"`, the model sees only one tool, `execute`,
whose argument is a JavaScript (ES2020) script. The outer turn loop is
unchanged: the model calls `execute`, the agent records one assistant tool call
and one tool result.

Inside that single call, `run_program`:

1. Runs the script in embedded QuickJS inside the standalone `hilo-program`
   crate on a `spawn_blocking` thread, with no filesystem, network, or clock
   APIs of its own (`Date` is removed and no Node.js or QuickJS modules are
   loaded).
2. The script calls functions such as `read("src/lib.rs")`, `bash("cargo test")`,
   `web_search("...")`, or the generic `tool("name", { ... })`.
3. Each script call sends a `HostCall` back to the agent task over a Tokio
   channel.
4. The agent task creates a nested `ToolCall` and awaits `execute_call` for it.
   That means the nested call goes through the **same** unknown-tool check, risk
   classification, approval prompt, timeout, UI events, and result handling as a
   direct call.
5. The result is sent back through a reply channel. A tool error becomes a
   JavaScript error, which the script can catch with `try`/`catch`.
6. The script's printed output and final return value become the single
   `execute` tool result appended to the session.

Only the outer `execute` call and its result are replayed to the model on the
next round; intermediate nested results stay inside the script's runtime.
Script budgets independently cap wall-clock time (excluding time blocked in
tool calls), tool call count, QuickJS heap size, and output bytes. The script
cannot call `execute` recursively.

## 7. Limits and defaults

All values come from `RuntimeConfig` (`crates/core/src/config.rs`) and can be
changed in `config.toml` or through TUI settings. By default the turn loop has
no iteration or wall-clock cap (`0`), matching Pi and OpenCode; set positive
values to opt into a hard stop:

| Setting | Default | Where it applies |
|---------|---------|------------------|
| `max_tool_iterations` | 0 (unlimited) | Optional maximum model requests in one turn |
| `max_turn_secs` | 0 (unlimited) | Optional turn wall-clock budget checked at each model round and used as compaction request timeout |
| `tool_timeout_secs` | 60 | Per-tool budget in `ToolContext`; outer wrapper adds 5s |
| `max_tool_output_bytes` | 100000 | Output truncation passed to tools |
| `read_limit_lines` | 400 | Maximum lines returned by `read` by default |
| `approval_timeout_secs` | 300 | How long an approval or `ask_user` question prompt can wait before rejection/dismissal |
| `program_timeout_secs` | 120 | Code Mode script wall-clock budget, excluding blocked tool time |
| `program_max_tool_calls` | 64 | Code Mode nested tool-call budget |
| `program_max_output_bytes` | 20000 | Code Mode result/output cap |

Permission defaults live in `PermissionConfig`: repository reads and writes are
allowed, shell and destructive actions ask unless auto-approved. Code Mode's
outer `execute` tool is classified read-only because it has no side effects of
its own; every nested call is classified and approved individually.

## 8. A worked example

Prompt: “Rename the helper in `math.py` and show me the latest Python docs.”

1. `App` loads config and project instructions, resolves the provider for the
   session's endpoint/model, builds `Agent`, and calls
   `run_turn_with_cancel`.
2. `User` entry is appended.
3. Model round 1: context is system prompt + project notes + the user message;
   tools are advertised. The model streams a short reasoning block and a tool
   call `read({ "path": "math.py" })`.
4. Core appends `Reasoning` (if any) and `Assistant { tool_calls: [read] }`.
5. `read` is classified `ReadOnly` → allowed → executed → result appended as
   `ToolResult { tool_call_id: …, tool_name: "read", content: "1: ...", is_error: false }`.
6. Model round 2 sees the user message, assistant tool call, and tool result.
   It requests `edit` and `web_search`. The `edit` is allowed as a repository
   write; the web search is allowed as read-only. Both results are appended.
7. Model round 3 sees everything and streams the final answer with no tool
   calls. Core appends `Assistant { content: answer, tool_calls: [] }` and
   returns `TurnOutcome`.

If the user pressed `Esc` while model round 2 was streaming, the stream would
stop with `Cancelled`; no partial assistant entry would be appended for that
round, and the turn would end with the session as recorded so far. If the user
pressed `Esc` after the assistant tool-call entry was appended but before all
calls ran, the remaining calls would get synthetic cancelled tool results so
the next turn still has a valid conversation.

## 9. Where to read the code

| Concern | File |
|---------|------|
| Turn loop, streaming, tool execution, compaction, cancellation cleanup | `crates/core/src/agent/core.rs` |
| `AgentUi` contract and non-interactive UI | `crates/core/src/agent/ui.rs` |
| Cooperative cancellation signal | `crates/core/src/agent/cancel.rs` |
| Context assembly and compaction replay | `crates/core/src/context/builder.rs` |
| Session entries and store | `crates/core/src/session/{model,store}.rs` |
| Risk policy and session/persistent grants | `crates/core/src/permission/policy.rs` |
| Tool contract, registry, built-in tools | `crates/core/src/tools/` |
| Code Mode interpreter and bridge | `crates/program/src/lib.rs` |
| Code Mode core adapter | `crates/core/src/program.rs` |
| Shared provider contract and stream events | `crates/core/src/provider/types.rs` |
| App wiring, provider selection, shared grants | `crates/core/src/app.rs` |
| TUI channel UI and turn task | `crates/tui/src/{channel,app}.rs` |

Tests that exercise the loop with a mocked provider and temporary directories
live in `tests/agent_loop.rs`; tool behaviour is covered in `tests/tools.rs`.
They never call live model endpoints.
