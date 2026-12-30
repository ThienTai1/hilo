# Architecture overview

Hilo is a modular monolith. The goal is a small, debuggable agent runtime with
clear boundaries rather than a framework. The design follows
`hilo-product-requirements-v0.2-pi-inspired.md`.

## Runtime flow

```text
CLI                       TUI
 │  line input/display     │  full-screen transcript, approvals
 └───────────┬─────────────┘
             ▼
App (application/session runtime)
 │  loads config, builds providers, opens a session, wires dependencies
 ▼
Agent core
 │  builds a request, streams a response, records events, executes tools
 ├──────────────► Context builder
 │                  system prompt + project instructions + session history
 ├──────────────► Provider adapter
 │                  protocol streaming + model listing
 │                  auth resolved per request via AuthManager
 └──────────────► Tool registry
                    │
                    ▼
                  Permission layer
                    │
                    ▼
                  Tool execution
```

## Components

| Component | Location | Responsibility |
|-----------|----------|----------------|
| CLI | `src/cli.rs` | Line-based input, output, streamed display, approvals |
| TUI | `src/tui/` | Ratatui client: state, commands, Markdown, rendering |
| App runtime | `src/app.rs` | Config, provider registry, sessions, wiring |
| Agent core | `src/agent/core.rs` | The model/tool loop, cancellation, run limits |
| UI boundary | `src/agent/ui.rs` | `AgentUi` trait; keeps the core terminal-free |
| Cancellation | `src/agent/cancel.rs` | Cooperative `watch` signal shared by client and core |
| Context builder | `src/context/builder.rs` | Persisted entries → provider messages |
| Auth | `src/auth/` | `auth.json` store, login/logout/status, OAuth/PKCE/device flows, token refresh |
| Provider contract | `src/provider/types.rs` | `Provider`, requests, stream events, model listing |
| Adapters | `src/provider/{ollama,openai,openrouter,anthropic,openai_codex,google,github_copilot}.rs` | Protocol, auth headers, streaming, model lists; Ollama URLs may target other devices and optionally use bearer auth for reverse proxies |
| Tool registry | `src/tools/registry.rs` | Enabled tools and their schemas |
| Built-in tools | `src/tools/*.rs` | File, shell, web, and `ask_user` interactive question capability |
| Permission layer | `src/permission/policy.rs` | Allow/ask decisions plus session grants and persistent rules |
| Project info | `src/project/mod.rs` | Read-only project name, Git branch/worktree |
| Code Mode | `crates/program/src/lib.rs` (interpreter) and `crates/core/src/program.rs` (adapter) | Sandboxed QuickJS JavaScript interpreter, host bridge, and core adapter |
| Session store | `src/session/store.rs` | JSON metadata + append-only JSONL |
| Resources | `src/resources/mod.rs` | Project instruction discovery |

## UI clients

Both interfaces are clients of `App` and `AgentUi`:

- **CLI** awaits each turn directly and renders deltas inline.
- **TUI** runs the turn in a Tokio task. A `ChannelUi` forwards agent events over
  an unbounded channel; approvals travel back through a `oneshot` carrying an
  `ApprovalDecision` (`Allow`, `AlwaysAllow`, `Reject`), and `ask_user`
  questions travel through a `oneshot` carrying structured
  `QuestionResponse` values (or `None` when dismissed). The event loop owns the
  terminal and redraws on streamed reasoning/text, tool activity, approvals,
  question modals, and a spinner tick.
- The TUI keeps a typed `TuiCommand` boundary for key actions, and a typed
  `UiEvent` boundary for agent events. Input is multiline with history,
  bracketed multi-line paste, collapsed placeholder tokens for large pastes
  that expand before submission, bounded undo/redo with coalesced typing runs,
  and word-wise cursor movement/deletion; the transcript supports basic
  Markdown and fenced code blocks. Every color (text, badges, search hits,
  card/selection/code/diff/tool surfaces) comes from a central palette: built-in
  dark/light/high-contrast presets or a custom theme that inherits a preset and
  overrides individual tokens from `[settings.custom_theme]`.
- Slash commands are presentation commands handled by the TUI state: `/help`,
  `/model`, `/login`, `/logout`, `/settings`, `/clear`, and `/quit`. `/model <name>` switches the session metadata to another configured
  endpoint through `App`; `/model` fetches the active endpoint's model list via
  `Provider::list_models` and opens a picker that updates only the session model;
  `/login` and `/logout` run auth through `App`'s shared `AuthManager` with
  channel-based prompt/event plumbing; `/settings` edits runtime and permission
  values, then validates and writes the TOML config atomically through `App`. An
  inline palette completes commands, endpoint names, and provider IDs.
- Tool activity has an explicit lifecycle: Pending, Running, Completed, Failed,
  and Cancelled. The TUI renders both a transcript row and an activity panel.
  Completed turns fold usage and timing into `SessionMeta.metrics`, which is
  persisted for `/status`; the footer shows live elapsed time/tokens while a
  turn runs.
  `AgentUi` carries a `ToolScope` (parent call id and depth) so Code Mode host
  calls appear as an indented call tree beneath their `execute` card.
  `edit`/`write` results include a bounded unified diff: the approval prompt
  previews it, and the collapsed tool card shows it once expanded. `bash` cards
  keep the command on their header row and show the command result on expand.
- `Ctrl+C` aborts the whole turn with cooperative cancellation. The agent
  observes it during streaming, approval, question prompts, and tool
  execution, persists cancelled tool results so history stays valid, and
  returns `HiloError::Cancelled`. `Esc` inside a question modal dismisses only
  that question (an error tool result).
- Pressing `Esc` twice while a tool is running cancels only that tool: the
  footer first prompts for confirmation, the tool's process group is stopped,
  and a `"tool call cancelled by user"` error result is returned so the model
  can react and continue the turn.
- Quitting the TUI cancels and aborts the task; ordinary completion/error paths
  return the updated session to the event loop.
- Reasoner output is hidden by default and can be opened with `Ctrl+T`.
- Terminal restoration is guaranteed by a `Drop`-based session, including the
  keyboard-enhancement flag used for `Shift+Enter` and bracketed paste.
  Rendering is responsive: the header and
  footer compact on narrow widths, the composer caps its height on short
  terminals to preserve transcript rows, and screens below 40×10 show a resize
  prompt.

## The agent loop

For the full walkthrough of the current implementation—including context
replay, tool approval, cancellation, limits, Code Mode, and compaction—see
[the agent loop guide](./agent-loop.md).

In short, for each user turn:

1. Append the user message to the session.
2. Build messages from the system prompt, project instructions, and history.
3. Send the request and consume stream events
   (`Reasoning`, `Text`, `ToolCall`, `Usage`).
4. Append reasoning as a display-only entry, then the assistant message
   (including any tool calls). Reasoning is never replayed as assistant content.
5. If there are no tool calls, finish the turn.
6. For each call: resolve the tool, classify risk, ask for approval if needed,
   execute with a timeout, and append a structured tool result. `ask_user`
   instead blocks on `AgentUi::ask_user` (bounded by `approval_timeout_secs`)
   and returns structured answers as the tool result. `AlwaysAllow` adds a
   session-scoped grant for that tool and risk; policy `Deny` still wins.
7. Repeat until the model answers without tools, a limit is hit, or a fatal
   error occurs. Cancellation is observed during streaming, approval, question
   prompts, and tool execution; cancelled tool calls are appended as error
   results.

Optional loop caps can be enabled with `max_tool_iterations` and `max_turn_secs`
(both unlimited by default); per-tool timeouts, approval timeouts, and output
byte caps remain explicit.

### Code Mode

`runtime.tool_mode = "code"` advertises one `execute` tool instead of the list.
The model writes a sandboxed JavaScript (ES2020) script; the standalone
`hilo-program` crate runs it in embedded QuickJS on a blocking thread and calls
back into the agent task for each tool, reusing the same `execute_call` path,
so risk classification, approval, activity events, and cancellation behave
exactly as in direct mode.

- The script has no filesystem, network, or clock (`Date` is removed and no
  Node.js or QuickJS modules are loaded). Its only effects are the tool calls
  it makes, and each one is approved on its own.
- A nested call blocks the interpreter; an approval prompt therefore pauses the
  script rather than failing it. Time spent waiting is excluded from
  `program_timeout_secs`.
- The context keeps one assistant tool call and one tool result (the script's
  return value); nested calls are not replayed to the model.

## Boundary rules

- The agent core must not depend on terminal rendering.
- CLI and TUI are presentation-only; shared behaviour belongs in `App`/`Agent`.
- Provider adapters must not orchestrate the loop. Provider-specific wire/auth
  details stay in `src/provider/`; credential storage and OAuth refresh flows
  stay in `src/auth/` and are resolved per request by a shared `AuthManager`.
- Tools must not call the model.
- The permission layer is applied before every execution.
- Session persistence must not be coupled to a provider.
- Reasoning is presentation-only; the context builder excludes it.
- Approval policy, session grants, and persistent rules live in Agent Core, never in the TUI.
- Git information used by the status bar is read-only and never executes tools.
- Context assembly is independently testable.
- File tools enforce repository scope, including symlink resolution.

## Error model

`HiloError` covers configuration, provider, auth, tool, session, permission,
timeout, and iteration-limit failures. Tool failures are returned to the model as
tool results (`ToolOutcome { content, is_error }`) so the agent can recover,
unless the run itself fails.

## Persistence

Each session has two files under the sessions directory:

```text
<session-id>.json    # metadata: project, endpoint, model, timestamps
<session-id>.jsonl   # append-only entries: user, assistant, tool_result, note
```

Entries carry `id`, `parent_id`, and `timestamp`. `parent_id` is already stored
so a future tree/branching model does not require rewriting the log. Original
history is never destructively shortened; future compaction will append a note.

## Testing

- Unit tests live beside modules.
- `tests/agent_loop.rs` drives the loop with a mocked provider and a test UI.
- `tests/tools.rs` exercises tools in temporary directories, including scope
  rejection.
- Auth flow and provider tests use local mock HTTP servers and temporary
  `auth.json` files; no live model or OAuth endpoints are called.
